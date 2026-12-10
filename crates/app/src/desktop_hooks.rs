//! Opt-in, project-local event intake. It records only lifecycle, session/turn IDs and the final
//! message field supplied by documented Stop hooks; it never reads transcript files.

use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub record_id: String,
    pub provider: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub state: String,
    pub reply: Option<String>,
}

/// Tracks prompts observed since desktop reply playback began.
#[derive(Default)]
pub struct ConversationTurns {
    sessions: HashMap<(String, String), SessionTurns>,
}

#[derive(Default)]
struct SessionTurns {
    pending: HashMap<String, Option<u128>>,
    closed: HashSet<String>,
    anonymous: Option<PendingPrompt>,
    anonymous_records: HashSet<String>,
}

struct PendingPrompt {
    started: Option<u128>,
}

impl ConversationTurns {
    pub fn accept(&mut self, event: &Event) -> bool {
        if !matches!(event.provider.as_str(), "codex" | "claude")
            || event.session_id.trim().is_empty()
        {
            return false;
        }

        let turn_id = event.turn_id.as_deref().filter(|id| !id.trim().is_empty());
        let session = self
            .sessions
            .entry((event.provider.clone(), event.session_id.clone()))
            .or_default();
        if turn_id.is_none()
            && !event.record_id.is_empty()
            && !session.anonymous_records.insert(event.record_id.clone())
        {
            return false;
        }

        let timestamp = event
            .record_id
            .split_once('-')
            .and_then(|(timestamp, _)| timestamp.parse::<u128>().ok());
        match event.state.as_str() {
            "working" => {
                if let Some(id) = turn_id {
                    if !session.closed.contains(id) {
                        session.pending.entry(id.into()).or_insert(timestamp);
                    }
                } else if !session
                    .anonymous
                    .as_ref()
                    .is_some_and(|prompt| occurred_after(prompt.started, timestamp))
                {
                    session.anonymous = Some(PendingPrompt { started: timestamp });
                }
                false
            }
            "done" | "error" | "interrupted" => {
                let matched = session.finish(turn_id, timestamp);
                matched
                    && event.state == "done"
                    && event
                        .reply
                        .as_deref()
                        .is_some_and(|reply| !reply.trim().is_empty())
            }
            _ => false,
        }
    }
}

fn occurred_after(first: Option<u128>, second: Option<u128>) -> bool {
    first
        .zip(second)
        .is_some_and(|(first, second)| first > second)
}

impl SessionTurns {
    fn finish(&mut self, turn_id: Option<&str>, timestamp: Option<u128>) -> bool {
        if let Some(id) = turn_id {
            if !self.closed.insert(id.into()) {
                return false;
            }
            if self.pending.remove(id).is_some() {
                return true;
            }
        }

        // An event missing an ID can consume a prompt only when there is a single candidate.
        // File timestamps help when an older terminal record becomes visible after a newer prompt.
        let anonymous_matches = self
            .anonymous
            .as_ref()
            .is_some_and(|prompt| !occurred_after(prompt.started, timestamp));
        let mut pending = self
            .pending
            .iter()
            .filter(|(_, started)| !occurred_after(**started, timestamp));
        let first = pending.next();
        if anonymous_matches && first.is_none() {
            self.anonymous = None;
            return true;
        }
        if turn_id.is_none()
            && !anonymous_matches
            && let Some((id, _)) = first
            && pending.next().is_none()
        {
            let id = id.clone();
            self.pending.remove(&id);
            self.closed.insert(id);
            return true;
        }
        false
    }
}

pub fn receive(provider: &str, mut input: impl Read) -> Result<(), String> {
    if provider != "codex" && provider != "claude" {
        return Err("Expected provider codex or claude.".into());
    }
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Hook payload is larger than 2 MiB.".into());
    }
    let payload: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid hook JSON: {e}"))?;
    let event = parse(provider, &payload)?;
    let cwd = payload["cwd"].as_str().ok_or("Hook payload omitted cwd.")?;
    let project = Path::new(cwd)
        .canonicalize()
        .map_err(|e| format!("Cannot resolve hook project folder: {e}"))?;
    if !project.is_dir() {
        return Err("Hook cwd is not a project folder.".into());
    }
    let dir = project.join(".whisperstream");
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create project event folder: {e}"))?;
    let spool = dir.join("desktop-agent-events");
    fs::create_dir_all(&spool).map_err(|e| e.to_string())?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let name = format!("{}-{}-{}.json", id, std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let temp = spool.join(format!(".{name}.tmp"));
    let final_path = spool.join(name);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file,&json!({"provider":event.provider,"session_id":event.session_id,"turn_id":event.turn_id,"state":event.state,"reply":event.reply})).map_err(|e|e.to_string())?;
    file.sync_all().map_err(|e|e.to_string())?;
    fs::rename(temp, final_path).map_err(|e|e.to_string())?;
    Ok(())
}

pub fn parse(provider: &str, payload: &Value) -> Result<Event, String> {
    let name = payload["hook_event_name"]
        .as_str()
        .ok_or("Hook event name is missing.")?;
    let state = match (provider, name) {
        ("codex", "UserPromptSubmit") | ("claude", "UserPromptSubmit") => "working",
        ("codex", "Stop") | ("claude", "Stop") => "done",
        ("codex", "Interrupt") | ("claude", "Interrupt") => "interrupted",
        ("claude", "StopFailure") => "error",
        _ => return Err("This hook event is outside the supported lifecycle sample.".into()),
    };
    let session_id = payload["session_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or("Hook event has no stable session ID.")?
        .to_string();
    let turn_id = payload[if provider == "codex" {
        "turn_id"
    } else {
        "prompt_id"
    }]
    .as_str()
    .filter(|id| !id.trim().is_empty())
    .map(str::to_owned);
    let reply = if state == "done" {
        payload["last_assistant_message"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    } else {
        None
    };
    Ok(Event {
        record_id: String::new(),
        provider: provider.into(),
        session_id,
        turn_id,
        state: state.into(),
        reply,
    })
}

pub fn event_path(project: &Path) -> PathBuf {
    project
        .join(".whisperstream")
        .join("desktop-agent-events")
}

pub fn baseline_offset(path: &Path) -> u64 {
    fs::read_dir(path).ok().into_iter().flatten().filter_map(Result::ok).filter_map(|e|e.file_name().to_string_lossy().split('-').next()?.parse::<u64>().ok()).max().unwrap_or(0)
}

/// Event files are atomically renamed into place, so readers never observe partial records.
pub fn read_new(path: &Path, offset: u64) -> Result<(u64, Vec<Event>), String> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((offset, Vec::new())),
        Err(e) => return Err(e.to_string()),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e|e.to_string())?.is_file() { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.split('-').next().and_then(|s|s.parse::<u64>().ok()) else { continue; };
        if id > offset { files.push((id, name, entry.path())); }
    }
    files.sort_by_key(|(id, _, _)| *id);
    let mut new_offset = offset;
    let mut events = Vec::new();
    for (id, record_id, file) in files {
        let value: Value = serde_json::from_slice(&fs::read(file).map_err(|e|e.to_string())?).map_err(|e| format!("Invalid local hook event: {e}"))?;
        new_offset = new_offset.max(id);
        let provider = value["provider"].as_str().unwrap_or_default();
        events.push(Event {
            record_id,
            provider: provider.into(),
            session_id: value["session_id"].as_str().unwrap_or_default().into(),
            turn_id: value["turn_id"].as_str().map(str::to_owned),
            state: value["state"].as_str().unwrap_or_default().into(),
            reply: value["reply"].as_str().map(str::to_owned),
        });
    }
    Ok((new_offset, events))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(
        timestamp: u64,
        provider: &str,
        session: &str,
        turn: Option<&str>,
        state: &str,
        reply: Option<&str>,
    ) -> Event {
        Event {
            record_id: format!("{timestamp}-1-0.json"),
            provider: provider.into(),
            session_id: session.into(),
            turn_id: turn.map(str::to_owned),
            state: state.into(),
            reply: reply.map(str::to_owned),
        }
    }

    #[test]
    fn tracks_interleaved_turns_by_provider_and_session() {
        let mut turns = ConversationTurns::default();
        let keys = [
            ("codex", "shared", "first"),
            ("codex", "shared", "second"),
            ("codex", "other", "first"),
            ("claude", "shared", "first"),
        ];
        for (index, (provider, session, turn)) in keys.into_iter().enumerate() {
            assert!(!turns.accept(&event(
                index as u64 + 1,
                provider,
                session,
                Some(turn),
                "working",
                None
            )));
        }
        for (index, (provider, session, turn)) in keys.into_iter().rev().enumerate() {
            assert!(turns.accept(&event(
                index as u64 + 5,
                provider,
                session,
                Some(turn),
                "done",
                Some("reply")
            )));
        }
    }

    #[test]
    fn historical_mismatched_and_replayed_stops_do_not_arm_playback() {
        let mut turns = ConversationTurns::default();
        let codex = |time, session, turn, state| {
            event(time, "codex", session, Some(turn), state, Some("reply"))
        };
        assert!(!turns.accept(&codex(1, "s", "old", "done")));
        assert!(!turns.accept(&codex(2, "s", "current", "working")));
        assert!(!turns.accept(&codex(3, "other", "current", "done")));
        assert!(!turns.accept(&codex(4, "s", "old", "working")));
        assert!(!turns.accept(&codex(5, "s", "old", "done")));
        assert!(turns.accept(&codex(6, "s", "current", "done")));
        assert!(!turns.accept(&codex(7, "s", "current", "working")));
        assert!(!turns.accept(&codex(8, "s", "current", "done")));
    }

    #[test]
    fn failure_interruption_and_blank_stops_close_their_turn() {
        let mut turns = ConversationTurns::default();
        for (index, (state, reply)) in [
            ("error", "API error"),
            ("interrupted", "partial"),
            ("done", " \n "),
        ]
        .into_iter()
        .enumerate()
        {
            let turn = format!("turn-{index}");
            let time = (index as u64) * 3;
            assert!(!turns.accept(&event(time, "claude", "s", Some(&turn), "working", None)));
            assert!(!turns.accept(&event(
                time + 1,
                "claude",
                "s",
                Some(&turn),
                state,
                Some(reply)
            )));
            assert!(!turns.accept(&event(
                time + 2,
                "claude",
                "s",
                Some(&turn),
                "done",
                Some("late reply")
            )));
        }
    }

    #[test]
    fn missing_turn_ids_fall_back_to_a_single_pending_prompt_in_the_same_session() {
        let mut turns = ConversationTurns::default();
        let claude =
            |time, session, turn, state| event(time, "claude", session, turn, state, Some("reply"));
        assert!(!turns.accept(&claude(1, "s", None, "done")));
        assert!(!turns.accept(&claude(2, "s", None, "working")));
        assert!(!turns.accept(&claude(3, "other", None, "done")));
        assert!(!turns.accept(&claude(1, "s", None, "done")));
        assert!(turns.accept(&claude(4, "s", Some("identified-stop"), "done")));
        assert!(!turns.accept(&claude(5, "s", Some("identified-prompt"), "working")));
        assert!(turns.accept(&claude(6, "s", None, "done")));
        assert!(!turns.accept(&claude(7, "s", None, "working")));
        assert!(!turns.accept(&claude(6, "s", None, "done")));
        assert!(turns.accept(&claude(8, "s", None, "done")));
    }

    #[test]
    fn unidentified_terminal_events_preserve_concurrent_identified_turns() {
        let mut turns = ConversationTurns::default();
        let claude = |time, turn, state| event(time, "claude", "s", turn, state, Some("reply"));
        assert!(!turns.accept(&claude(1, Some("first"), "working")));
        assert!(!turns.accept(&claude(3, Some("second"), "working")));
        assert!(!turns.accept(&claude(4, None, "done")));
        assert!(!turns.accept(&claude(2, None, "interrupted")));
        assert!(!turns.accept(&claude(5, Some("first"), "done")));
        assert!(turns.accept(&claude(6, Some("second"), "done")));
    }

    #[test]
    fn provider_session_and_turn_are_preserved_without_transcript_access() {
        let codex = json!({"hook_event_name":"Stop","cwd":"/tmp","session_id":"codex-1","turn_id":"turn-9","last_assistant_message":"final"});
        let ev = parse("codex", &codex).unwrap();
        assert_eq!(
            ev,
            Event {
                record_id: String::new(),
                provider: "codex".into(),
                session_id: "codex-1".into(),
                turn_id: Some("turn-9".into()),
                state: "done".into(),
                reply: Some("final".into())
            }
        );
        let claude = json!({"hook_event_name":"StopFailure","cwd":"/tmp","session_id":"claude-2","prompt_id":"prompt-4","last_assistant_message":"API error"});
        let failure = parse("claude", &claude).unwrap();
        assert_eq!(failure.state, "error");
        assert_eq!(failure.reply, None);
        let interruption = parse(
            "claude",
            &json!({"hook_event_name":"Interrupt","session_id":"claude-2","source":"user","reason":"stop"}),
        )
        .unwrap();
        assert_eq!(interruption.state, "interrupted");
        assert_eq!(interruption.turn_id, None);
        let prompt = parse(
            "codex",
            &json!({"hook_event_name":"UserPromptSubmit","session_id":"codex-1","turn_id":"turn-9","prompt":"private text","last_assistant_message":"ignored"}),
        )
        .unwrap();
        assert_eq!(prompt.state, "working");
        assert_eq!(prompt.turn_id.as_deref(), Some("turn-9"));
        assert_eq!(prompt.reply, None);
        assert!(
            parse(
                "claude",
                &json!({"hook_event_name":"Stop","last_assistant_message":"unidentified"})
            )
            .is_err()
        );
    }
    #[test]
    fn initial_tail_does_not_replay_old_reply_and_atomic_events_survive_concurrent_writes() {
        let root = std::env::temp_dir().join(format!("ws-hooks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("events");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("1-1-1.json"), br#"{"provider":"codex","session_id":"old","state":"done"}"#).unwrap();
        let offset = baseline_offset(&path);
        assert!(read_new(&path, offset).unwrap().1.is_empty());
        let project = root.canonicalize().unwrap();
        std::thread::scope(|scope| {
            for i in 0..24 {
                let project=project.clone();
                scope.spawn(move|| {
                    let payload=json!({"hook_event_name":"Stop","cwd":project,"session_id":format!("s{i}"),"turn_id":format!("t{i}"),"last_assistant_message":format!("reply-{i}")});
                    receive("codex",payload.to_string().as_bytes()).unwrap();
                });
            }
        });
        let (new_offset,new)=read_new(&event_path(&project),offset).unwrap();
        assert_eq!(new.len(),24);
        assert!(new_offset>offset);
        assert_eq!(new.iter().map(|e|e.session_id.as_str()).collect::<std::collections::HashSet<_>>().len(),24);
        let _=fs::remove_dir_all(root);
    }
    #[test]
    fn absent_spool_is_empty_and_out_of_order_commits_remain_readable() {
        let root=std::env::temp_dir().join(format!("ws-hook-order-{}",std::process::id()));let _=fs::remove_dir_all(&root);
        let spool=root.join("not-created-yet");assert!(read_new(&spool,0).unwrap().1.is_empty());
        fs::create_dir_all(&spool).unwrap();
        fs::write(spool.join("1-0-0.json"),br#"{"provider":"codex","session_id":"older-committed-late","state":"done"}"#).unwrap();
        fs::write(spool.join("3-0-0.json"),br#"{"provider":"codex","session_id":"newer","state":"done"}"#).unwrap();
        let first=read_new(&spool,0).unwrap().1;assert_eq!(first.len(),2);
        fs::write(spool.join("2-0-0.json"),br#"{"provider":"codex","session_id":"older","state":"done"}"#).unwrap();
        let second=read_new(&spool,0).unwrap().1;assert_eq!(second.len(),3);assert!(second.iter().any(|e|e.session_id=="older"));
        let _=fs::remove_dir_all(root);
    }
    #[test]
    fn receiver_writes_only_whitelisted_fields_to_the_project_spool() {
        let root = std::env::temp_dir().join(format!("ws-hook-receive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let cwd = root.canonicalize().unwrap();
        let payload = json!({"hook_event_name":"Stop","cwd":cwd,"session_id":"claude-1","prompt_id":"prompt-2","transcript_path":"private/transcript","last_assistant_message":"synthetic final"});
        receive("claude", payload.to_string().as_bytes()).unwrap();
        let path = event_path(&root).canonicalize().unwrap();
        let event_file=fs::read_dir(&path).unwrap().next().unwrap().unwrap().path();
        let record: Value = serde_json::from_slice(&fs::read(event_file).unwrap()).unwrap();
        assert_eq!(record["session_id"], "claude-1");
        assert_eq!(record["reply"], "synthetic final");
        assert!(record.get("transcript_path").is_none());
        let _ = fs::remove_dir_all(root);
    }
}
