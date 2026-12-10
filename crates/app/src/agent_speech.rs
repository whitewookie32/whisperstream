//! Speech text selection and hook JSON encoding for agent replies.
//!
//! Dependency-free apart from `serde_json`. Agent responses are transcript data: nothing in this
//! module logs, formats into errors, or otherwise retains the text it is given.
//!
use serde_json::{Value, json};

/// Responses longer than this (in characters) are rejected rather than truncated, so a long
/// answer is never read aloud as a short-looking prefix.
const MAX_RESPONSE_CHARS: usize = 32_000;
/// Reviewed replies larger than this are not encoded.
const MAX_REPLY_BYTES: usize = 8_000;

const SPEAKER: char = '🔊';
const VARIATION_SELECTOR: char = '\u{fe0f}';

/// Marks a hook-delivered reply as the user's own words. Identical to the upstream Claude copy.
const REPLY_PREFIX: &str = "User reply from Whisperstream HUD: ";

/// Spoken-summary convention from upstream Agent Speak.
const PROMPT_CONTEXT: &str = "Always end your final response with one concise, human-readable \
spoken summary on its own final line. Begin that line with `🔊 ` (the speaker emoji followed by \
one space). This line is required on every response, including short confirmations and \
follow-ups. Keep it visible in the response.";

/// Text to read aloud for a complete agent response, or `None` when nothing is speakable.
///
/// A final non-empty line beginning with the speaker marker (optionally followed by U+FE0F) wins,
/// provided that line is outside a Markdown fence and not an indented code block. Otherwise the
/// response is reduced to cleaned prose. Responses over 32,000 characters yield `None`.
pub fn spoken_reply(text: &str) -> Option<String> {
    if text.chars().count() > MAX_RESPONSE_CHARS {
        return None;
    }
    let lines = split_lines(text.trim_end());
    let code = code_mask(&lines);
    let last = lines.iter().rposition(|line| !line.trim().is_empty())?;
    if !code[last] {
        if let Some(summary) = marker_body(lines[last]) {
            return Some(summary);
        }
    }
    readable_prose(&lines, &code, last)
}

/// `UserPromptSubmit` hook output asking for a spoken-summary final line.
pub fn prompt_context() -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "additionalContext": PROMPT_CONTEXT,
        }
    })
}

/// Stop-hook output carrying the user's reviewed reply, or `{}` (fail open) for an unknown
/// provider, a blank draft, or one over 8,000 UTF-8 bytes.
pub fn stop_reply(provider: &str, draft: &str) -> Value {
    let draft = draft.trim();
    if draft.is_empty() || draft.len() > MAX_REPLY_BYTES {
        return json!({});
    }
    let reply = format!("{REPLY_PREFIX}{draft}");
    match provider {
        "codex" => json!({ "decision": "block", "reason": reply }),
        "claude" => json!({
            "hookSpecificOutput": {
                "hookEventName": "Stop",
                "additionalContext": reply,
            }
        }),
        _ => json!({}),
    }
}

/// Splits on the same separators as Python's `str.splitlines`, which upstream relies on.
fn split_lines(text: &str) -> Vec<&str> {
    let is_break = |c: char| {
        matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        )
    };
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if !is_break(c) {
            continue;
        }
        lines.push(&text[start..i]);
        start = i + c.len_utf8();
        if c == '\r' && matches!(chars.peek(), Some((_, '\n'))) {
            chars.next();
            start += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Opening/closing fence run: character and length, e.g. `('`', 3)`.
fn fence_run(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let fence = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = trimmed.chars().take_while(|&c| c == fence).count();
    (len >= 3).then_some((fence, len))
}

/// Marks every line that is fenced code (fence lines included, an unfinished fence running to the
/// end) or an indented code block.
fn code_mask(lines: &[&str]) -> Vec<bool> {
    let mut fence: Option<(char, usize)> = None;
    lines
        .iter()
        .map(|line| {
            if let Some((ch, len)) = fence_run(line) {
                match fence {
                    None => fence = Some((ch, len)),
                    Some((open_ch, open_len)) if ch == open_ch && len >= open_len => fence = None,
                    Some(_) => {}
                }
                return true;
            }
            fence.is_some() || line.starts_with("    ") || line.starts_with('\t')
        })
        .collect()
}

fn starts_with_marker(line: &str) -> bool {
    line.trim().starts_with(SPEAKER)
}

/// The summary after the marker, or `None` if the line has no marker or nothing after it.
fn marker_body(line: &str) -> Option<String> {
    let body = line.trim().strip_prefix(SPEAKER)?;
    let body = body.strip_prefix(VARIATION_SELECTOR).unwrap_or(body).trim();
    (!body.is_empty()).then(|| body.to_owned())
}

fn readable_prose(lines: &[&str], code: &[bool], last: usize) -> Option<String> {
    let cleaned: Vec<String> = lines
        .iter()
        .enumerate()
        // A bare marker line has no summary; do not read the emoji aloud.
        .filter(|&(i, line)| !code[i] && !(i == last && starts_with_marker(line)))
        .map(|(_, line)| clean_line(line))
        .collect();
    let text = cleaned
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    text.chars().any(char::is_alphanumeric).then_some(text)
}

fn clean_line(line: &str) -> String {
    let line = strip_leading_syntax(line);
    let line = remove_inline_code(line);
    let line = replace_links(&line);
    let line = remove_tags(&line);
    let line = remove_urls(&line);
    line.chars()
        .filter(|c| !matches!(c, '*' | '_' | '~' | '|' | '`'))
        .collect()
}

/// Removes heading, bullet, numbered-list and quote markers from the start of a line.
fn strip_leading_syntax(line: &str) -> &str {
    let mut rest = line.trim_start();
    loop {
        let next = strip_one_marker(rest);
        if next.len() == rest.len() {
            return rest;
        }
        rest = next.trim_start();
    }
}

fn strip_one_marker(s: &str) -> &str {
    if let Some(after) = s.strip_prefix('>') {
        return after;
    }
    let hashes = s.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) && s[hashes..].starts_with(char::is_whitespace) {
        return &s[hashes..];
    }
    if s.starts_with(['-', '*', '+']) && s[1..].starts_with(char::is_whitespace) {
        return &s[1..];
    }
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && s[digits..].starts_with(['.', ')'])
        && s[digits + 1..].starts_with(char::is_whitespace)
    {
        return &s[digits + 1..];
    }
    s
}

/// Drops `code` spans delimited by equal-length backtick runs; an unmatched run is left for the
/// final character filter.
fn remove_inline_code(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('`') {
        out.push_str(&rest[..open]);
        let run = rest[open..].chars().take_while(|&c| c == '`').count();
        let after = &rest[open + run..];
        match after.find(&"`".repeat(run)) {
            Some(close) => rest = &after[close + run..],
            None => {
                out.push_str(&rest[open..open + run]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Keeps the text of `[text](target)` and `![alt](target)`, dropping the target.
fn replace_links(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let before = &rest[..open];
        let inner = &rest[open + 1..];
        if let Some(close) = inner.find(']') {
            if let Some(target) = inner[close + 1..].strip_prefix('(') {
                if let Some(end) = target.find(')') {
                    out.push_str(before.strip_suffix('!').unwrap_or(before));
                    out.push_str(&inner[..close]);
                    rest = &target[end + 1..];
                    continue;
                }
            }
        }
        out.push_str(before);
        out.push('[');
        rest = inner;
    }
    out.push_str(rest);
    out
}

/// Removes HTML-like tags. Requires a letter, `/`, `!` or `?` after `<` so that prose such as
/// `a < b and c > d` survives.
fn remove_tags(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let inner = &rest[open + 1..];
        let tag_like =
            inner.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        match inner.find('>') {
            Some(close) if tag_like => rest = &inner[close + 1..],
            _ => {
                out.push('<');
                rest = inner;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Removes `http://`, `https://` and `www.` tokens through the next whitespace.
fn remove_urls(line: &str) -> String {
    const STARTS: [&str; 3] = ["https://", "http://", "www."];
    let mut out = String::with_capacity(line.len());
    let mut skipping = false;
    for (i, c) in line.char_indices() {
        if skipping {
            if !c.is_whitespace() {
                continue;
            }
            skipping = false;
        }
        let is_url = STARTS.iter().any(|start| {
            line.get(i..i + start.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(start))
        });
        if is_url {
            skipping = true;
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_marker_line_is_the_summary() {
        let text = "Refactored the parser and added tests.\n\n🔊 I refactored the parser and added tests.\n";
        assert_eq!(
            spoken_reply(text).as_deref(),
            Some("I refactored the parser and added tests.")
        );
    }

    #[test]
    fn marker_accepts_variation_selector_and_no_space() {
        assert_eq!(
            spoken_reply("Long detail.\n🔊\u{fe0f} Done.").as_deref(),
            Some("Done.")
        );
        assert_eq!(
            spoken_reply("Long detail.\n  🔊Done.  ").as_deref(),
            Some("Done.")
        );
    }

    #[test]
    fn marker_must_be_the_final_line() {
        let text = "🔊 Early summary.\nMore prose follows here.";
        assert_eq!(
            spoken_reply(text).as_deref(),
            Some("🔊 Early summary. More prose follows here.")
        );
    }

    #[test]
    fn marker_inside_fence_is_not_a_summary() {
        let text = "Here is the sample output.\n```\n🔊 not a summary\n```";
        assert_eq!(
            spoken_reply(text).as_deref(),
            Some("Here is the sample output.")
        );
        // An unfinished fence swallows the marker line too.
        let open = "Intro text.\n```text\n🔊 still inside";
        assert_eq!(spoken_reply(open).as_deref(), Some("Intro text."));
        let tilde = "Intro text.\n~~~\n🔊 inside\n~~~";
        assert_eq!(spoken_reply(tilde).as_deref(), Some("Intro text."));
    }

    #[test]
    fn indented_marker_is_code_not_summary() {
        assert_eq!(
            spoken_reply("Intro.\n\n    🔊 code sample").as_deref(),
            Some("Intro.")
        );
    }

    #[test]
    fn marker_after_closed_fence_still_wins() {
        let text = "Patch:\n```rust\nfn main() {}\n```\n🔊 Patched main.";
        assert_eq!(spoken_reply(text).as_deref(), Some("Patched main."));
    }

    #[test]
    fn bare_marker_falls_back_without_reading_the_emoji() {
        assert_eq!(
            spoken_reply("All finished.\n🔊").as_deref(),
            Some("All finished.")
        );
        assert_eq!(spoken_reply("🔊\u{fe0f}"), None);
    }

    #[test]
    fn fallback_skips_code_and_strips_markdown() {
        let text = "# Result\n\n- Fixed `parse()` in **core**\n1. Added a test\n> noted\n\n```rust\nlet x = 1;\n```\n\n    indented code\n\nDone_now.";
        assert_eq!(
            spoken_reply(text).as_deref(),
            Some("Result Fixed in core Added a test noted Donenow.")
        );
    }

    #[test]
    fn fallback_removes_links_and_raw_urls() {
        let text = "See [the guide](https://example.com/guide) and ![diagram](img.png) or https://example.com/x?y=1 now, www.example.org too <b>bold</b> and <https://auto.link>.";
        assert_eq!(
            spoken_reply(text).as_deref(),
            Some("See the guide and diagram or now, too bold and .")
        );
    }

    #[test]
    fn fallback_keeps_comparisons() {
        assert_eq!(
            spoken_reply("Use it when a < b and c > d.").as_deref(),
            Some("Use it when a < b and c > d.")
        );
    }

    #[test]
    fn fallback_rejects_all_code_empty_and_symbol_only_text() {
        assert_eq!(spoken_reply(""), None);
        assert_eq!(spoken_reply("  \n\t\n"), None);
        assert_eq!(spoken_reply("```\nlet x = 1;\n```"), None);
        assert_eq!(spoken_reply("```\nunterminated"), None);
        assert_eq!(spoken_reply("    only indented"), None);
        assert_eq!(spoken_reply("`code` https://example.com"), None);
        assert_eq!(spoken_reply("---\n|---|"), None);
    }

    #[test]
    fn oversized_input_is_rejected_even_with_a_marker() {
        let at_limit = format!(
            "{}\n🔊 ok",
            "a".repeat(MAX_RESPONSE_CHARS - "\n🔊 ok".chars().count())
        );
        assert_eq!(at_limit.chars().count(), MAX_RESPONSE_CHARS);
        assert_eq!(spoken_reply(&at_limit).as_deref(), Some("ok"));
        let over = format!("{at_limit}!");
        assert_eq!(spoken_reply(&over), None);
        assert_eq!(spoken_reply(&"x".repeat(MAX_RESPONSE_CHARS + 1)), None);
    }

    #[test]
    fn crlf_and_unicode_line_breaks_are_handled() {
        assert_eq!(
            spoken_reply("Detail.\r\n🔊 Summary.\r\n").as_deref(),
            Some("Summary.")
        );
        assert_eq!(
            spoken_reply("Detail.\u{2028}🔊 Summary.").as_deref(),
            Some("Summary.")
        );
    }

    #[test]
    fn prompt_context_json() {
        let value = prompt_context();
        assert_eq!(
            value["hookSpecificOutput"]["hookEventName"],
            "UserPromptSubmit"
        );
        let context = value["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(context.contains("`🔊 `"));
        assert!(context.contains("final line"));
        assert_eq!(value.as_object().unwrap().len(), 1);
    }

    #[test]
    fn stop_reply_codex_blocks_with_prefixed_reason() {
        assert_eq!(
            stop_reply("codex", " Ship it. \n"),
            json!({ "decision": "block", "reason": "User reply from Whisperstream HUD: Ship it." })
        );
    }

    #[test]
    fn stop_reply_claude_uses_hook_specific_output() {
        assert_eq!(
            stop_reply("claude", "Ship it."),
            json!({
                "hookSpecificOutput": {
                    "hookEventName": "Stop",
                    "additionalContext": "User reply from Whisperstream HUD: Ship it."
                }
            })
        );
    }

    #[test]
    fn stop_reply_escapes_through_json_encoding() {
        let draft = "say \"hi\"\nline two \\ 🔊";
        let encoded = stop_reply("codex", draft).to_string();
        let decoded: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded["reason"], format!("{REPLY_PREFIX}{draft}"));
    }

    #[test]
    fn stop_reply_fails_open() {
        assert_eq!(stop_reply("gemini", "hello"), json!({}));
        assert_eq!(stop_reply("", "hello"), json!({}));
        assert_eq!(stop_reply("Codex", "hello"), json!({}));
        assert_eq!(stop_reply("codex", ""), json!({}));
        assert_eq!(stop_reply("claude", " \n\t"), json!({}));
        let big = "a".repeat(MAX_REPLY_BYTES + 1);
        assert_eq!(stop_reply("codex", &big), json!({}));
        assert_eq!(stop_reply("claude", &big), json!({}));
        assert_ne!(stop_reply("codex", &"a".repeat(MAX_REPLY_BYTES)), json!({}));
    }
}
