//! The settings window: a sidebar of pages, then each page's settings as rows in a card, each
//! with its title and help on the left and its control on the right. Every control has a key
//! (for `--script` and `--tree`) and an accessible name.

use rune::{Color, Cx, El, ScrollSpec, TextStyle, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Kit, SegmentedControl, ShortcutRecorder, Switch, TextArea, TextInput};
use rune_theme_opencode::icons as oc;
use whisperstream_core::config::{CleanupProvider, HotkeyMode, S1Context, S1Structure, S1Styling, SttProvider};
use whisperstream_core::keys::Service;
use whisperstream_core::models::{self, Model};
use whisperstream_core::stt::LOCAL_AVAILABLE;

use crate::engine::Download;
use crate::{App, Notice, Page};

const SIDEBAR_W: f32 = 210.0;
const NAV_PITCH: f32 = 30.0;
const NAV_H: f32 = 28.0;
const CONTROL_W: f32 = 260.0;
const TITLE: TextStyle = TextStyle::new(15.0, 640.0).lh(22.0);

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = rune_theme_opencode::kit(cx.system_dark());
    let hair = 1.0 / cx.env().scale;
    let base = row()
        .key("window")
        .fill(k.c.bg_base)
        .child(sidebar(s, k))
        .child(
            el().key("sidebar-edge")
                .w(hair)
                .h_full()
                .fill(k.c.border_base),
        )
        .child(content(s, k, hair));
    rune_kit::root(base, Vec::new())
}

fn glyph(page: Page) -> &'static rune::Icon {
    match page {
        Page::General => &oc::KEYBOARD,
        Page::Transcription => &oc::OUTLINE_WAVE_AUDIO,
        Page::Voice => &oc::SPEECH_BUBBLE,
        Page::Keys => &oc::LOCK,
        Page::About => &oc::INFO,
    }
}

fn sidebar(s: &App, k: &Kit) -> El {
    let c = &k.c;
    let w = SIDEBAR_W - 24.0;
    let selected_index = Page::ALL.iter().position(|p| *p == s.page).unwrap_or(0);
    let mut nav = el()
        .key("nav")
        .role("tablist")
        .label("Settings pages")
        .w(w)
        .h(Page::ALL.len() as f32 * NAV_PITCH)
        .child(
            el().key("nav-sel")
                .absolute(0.0, selected_index as f32 * NAV_PITCH)
                .size(w, NAV_H)
                .radius(6.0)
                .fill(c.layer_03)
                .lead(rune::tok::motion::LEAD, rune::tok::motion::DEFAULT),
        );
    for (i, page) in Page::ALL.into_iter().enumerate() {
        let selected = page == s.page;
        nav = nav.child(
            row()
                .key(format!("page-{}", page.id()))
                .role("tab")
                .label(page.title())
                .checked(selected)
                .absolute(0.0, i as f32 * NAV_PITCH)
                .size(w, NAV_H)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(6.0)
                .hover(if selected {
                    Color::TRANSPARENT
                } else {
                    c.hover
                })
                .on_press(move |s: &mut App| s.page = page)
                .child(icon(glyph(page), 16.0).key("icon").color(if selected {
                    c.icon_base
                } else {
                    c.icon_muted
                }))
                .child(
                    text(page.title())
                        .key("label")
                        .font(k.ty.ui)
                        .color(if selected { c.text_base } else { c.text_muted }),
                ),
        );
    }
    col()
        .key("sidebar")
        .w(SIDEBAR_W)
        .h_full()
        .fill(c.page)
        .px(12.0)
        .pt(20.0)
        .pb(16.0)
        .gap(16.0)
        .child(
            text("Whisperstream")
                .key("app-name")
                .role("heading")
                .font(TITLE)
                .color(c.text_base)
                .px(8.0),
        )
        .child(nav)
        .child(spacer())
        .child(
            text(if s.paused {
                "Dictation paused".to_string()
            } else {
                format!(
                    "Dictate with {}",
                    crate::tray::pretty_chord(&s.cfg.dictation.hotkey)
                )
            })
            .key("sidebar-hint")
            .font(k.ty.ui)
            .color(c.text_muted)
            .px(8.0)
            .w(w)
            .wrap(),
        )
}

fn content(s: &App, k: &Kit, hair: f32) -> El {
    let page = match s.page {
        Page::General => general(s, k, hair),
        Page::Transcription => transcription(s, k, hair),
        Page::Voice => voice(s, k, hair),
        Page::Keys => keys(s, k, hair),
        Page::About => about(s, k, hair),
    };
    col()
        .key("content")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .fill(k.c.bg_base)
        .child(
            col()
                .key("scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    page.key(format!("body-{}", s.page.id()))
                        .w_full()
                        .px(36.0)
                        .pt(28.0)
                        .pb(24.0)
                        .gap(18.0),
                ),
        )
        .child(
            el().key("footer-edge")
                .h(hair)
                .w_full()
                .fill(k.c.border_base),
        )
        .child(footer(s, k))
}

fn header(k: &Kit, title: &str, desc: &str) -> El {
    col()
        .key("header")
        .gap(2.0)
        .child(
            text(title)
                .key("title")
                .role("heading")
                .font(TITLE)
                .color(k.c.text_base),
        )
        .child(
            text(desc)
                .key("desc")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        )
}

fn card(k: &Kit, hair: f32, key: &str, rows: Vec<El>) -> El {
    let mut inner = col().key("rows").w_full();
    let n = rows.len();
    for (i, r) in rows.into_iter().enumerate() {
        inner = inner.child(r);
        if i + 1 < n {
            inner = inner.child(
                el().key(format!("sep{i}"))
                    .h(hair)
                    .w_full()
                    .fill(k.c.border_base),
            );
        }
    }
    col()
        .key(key.to_string())
        .w_full()
        .radius(8.0)
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .px(16.0)
        .child(inner)
}

fn setting(k: &Kit, id: &str, title: &str, help: &str, control: El) -> El {
    let mut copy = col().key("copy").grow(1.0).shrink().gap(1.0).child(
        text(title)
            .key("title")
            .font(k.ty.ui_medium)
            .color(k.c.text_base),
    );
    if !help.is_empty() {
        copy = copy.child(
            text(help)
                .key("desc")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    row()
        .key(format!("row-{id}"))
        .w_full()
        .py(12.0)
        .gap(16.0)
        .center_y()
        .child(copy)
        .child(control)
}

fn switch(k: &Kit, id: &'static str, label: &str, on: bool, flip: fn(&mut App)) -> El {
    Switch::new(on)
        .label(label)
        .hide_label()
        .on_toggle(flip)
        .build(k)
        .key(id)
}

fn field(
    k: &Kit,
    id: &'static str,
    label: &str,
    edit: &rune::TextEdit,
    placeholder: &str,
    access: fn(&mut App) -> &mut rune::TextEdit,
) -> El {
    TextInput::new(edit)
        .label(label)
        .placeholder(placeholder)
        .width(Some(CONTROL_W))
        .on_edit(access)
        .on_submit(|s: &mut App, _tx: &mut Tx| s.save())
        .build(k)
        .key(id)
}

fn general(s: &App, k: &Kit, hair: f32) -> El {
    let f = &s.form;
    let recorder = ShortcutRecorder::new("hotkey", &s.hotkey, |s: &mut App| &mut s.hotkey)
        .label("Custom shortcut")
        .width(CONTROL_W)
        .on_change(|s: &mut App, shortcut, _tx| s.change_hotkey(shortcut))
        .build(k);
    let which = SegmentedControl::new(
        &["Right Shift", "Custom"],
        Some(if s.custom_hotkey { 1 } else { 0 }),
    )
    .label("Dictation shortcut")
    .width(Some(CONTROL_W))
    .on_pick(|s: &mut App, i: usize, _tx: &mut Tx| {
        if i == 0 {
            s.use_right_shift()
        } else {
            s.use_custom_hotkey()
        }
    })
    .build(k)
    .key("hotkey-kind");
    let mode = SegmentedControl::new(
        &["Hold to talk", "Press to toggle"],
        Some(if f.mode == HotkeyMode::Hold { 0 } else { 1 }),
    )
    .label("How the shortcut works")
    .width(Some(CONTROL_W))
    .on_pick(|s: &mut App, i: usize, _tx: &mut Tx| {
        s.form.mode = if i == 0 {
            HotkeyMode::Hold
        } else {
            HotkeyMode::Toggle
        }
    })
    .build(k)
    .key("mode");
    let hold_help = if cfg!(target_os = "macos") {
        "Hold: recording stops when you let go of the modifier keys (with Right Shift, a short tap is ignored so capitals still work). Press: press once to start, again to finish."
    } else {
        "Hold: recording stops when you let go. Press: press once to start, again to finish."
    };
    let mut rows = vec![setting(
        k,
        "hotkey-kind",
        "Dictation shortcut",
        "Works in every app. Right Shift on its own, as in the original Whisperstream, or a key combination of your choice.",
        which,
    )];
    if s.custom_hotkey {
        rows.push(setting(
            k,
            "hotkey",
            "Custom shortcut",
            "Click, then press the new keys. Esc cancels, Backspace clears.",
            recorder,
        ));
    }
    rows.extend([
        setting(k, "mode", "Shortcut style", hold_help, mode),
        setting(
            k,
            "paste",
            "Paste into the active app",
            "Off: the text is only copied to the clipboard.",
            switch(k, "paste", "Paste into the active app", f.paste, |s| {
                s.form.paste = !s.form.paste
            }),
        ),
        setting(
            k,
            "restore",
            "Keep my clipboard",
            "Put back what was on the clipboard after pasting.",
            switch(k, "restore", "Keep my clipboard", f.restore, |s| {
                s.form.restore = !s.form.restore
            }),
        ),
        setting(
            k,
            "overlay",
            "Recording indicator",
            "A small pill at the top of the screen while you speak.",
            switch(k, "overlay", "Recording indicator", f.overlay, |s| {
                s.form.overlay = !s.form.overlay
            }),
        ),
        setting(
            k,
            "autostart",
            "Start at login",
            "Applies right away.",
            Switch::new(s.autostart)
                .label("Start at login")
                .hide_label()
                .on_toggle(|s: &mut App| s.toggle_autostart())
                .build(k)
                .key("autostart"),
        ),
    ]);
    let mut page = col()
        .child(header(
            k,
            "General",
            "Hold the shortcut, speak, let go: the text lands where your cursor is.",
        ))
        .child(card(k, hair, "card", rows));
    if let Some(last) = &s.last_text {
        page = page.child(
            col()
                .key("last")
                .gap(4.0)
                .child(
                    text("Last dictation")
                        .key("last-title")
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base),
                )
                .child(
                    text(last.clone())
                        .key("last-text")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .wrap()
                        .max_lines(4),
                ),
        );
    }
    page
}

const PROVIDERS: [(SttProvider, &str); 5] = [
    (SttProvider::Local, "Local"),
    (SttProvider::FishRealtime, "Fish live"),
    (SttProvider::Fish, "Fish"),
    (SttProvider::Openai, "OpenAI-style"),
    (SttProvider::Codex, "Codex"),
];

fn providers() -> &'static [(SttProvider, &'static str)] {
    if LOCAL_AVAILABLE {
        &PROVIDERS
    } else {
        &PROVIDERS[1..]
    }
}

fn cleanup_settings(f: &crate::Form, k: &Kit) -> Vec<El> {
    match f.cleanup {
        CleanupProvider::Codex => vec![setting(
            k,
            "cleanup-prompt",
            "Codex cleanup prompt",
            "Describe how to edit your transcript. Leave blank for standard cleanup.",
            TextArea::new(&f.cleanup_prompt)
                .label("Codex cleanup prompt")
                .placeholder("For example, use bullets for action items.")
                .width(Some(CONTROL_W))
                .on_edit(|s: &mut App| &mut s.form.cleanup_prompt)
                .build(k)
                .key("cleanup-prompt"),
        )],
        CleanupProvider::S1Mini => {
            let styling = [
                S1Styling::Casual,
                S1Styling::SemiCasual,
                S1Styling::SemiFormal,
                S1Styling::Formal,
            ];
            let structure = [S1Structure::Prose, S1Structure::Lists];
            let context = [S1Context::General, S1Context::Email];
            vec![
                setting(
                    k,
                    "s1-style",
                    "Writing style",
                    "",
                    SegmentedControl::new(
                        &["Casual", "Semi-casual", "Semi-formal", "Formal"],
                        styling
                            .iter()
                            .position(|style| *style == f.s1_cleanup.styling),
                    )
                    .label("Writing style")
                    .width(Some(CONTROL_W + 32.0))
                    .on_pick(move |s: &mut App, i: usize, _: &mut Tx| {
                        s.form.s1_cleanup.styling = styling[i]
                    })
                    .build(k)
                    .key("s1-style"),
                ),
                setting(
                    k,
                    "s1-structure",
                    "Layout",
                    "",
                    SegmentedControl::new(
                        &["Prose", "Allow lists"],
                        structure
                            .iter()
                            .position(|value| *value == f.s1_cleanup.structure),
                    )
                    .label("Layout")
                    .width(Some(CONTROL_W))
                    .on_pick(move |s: &mut App, i: usize, _: &mut Tx| {
                        s.form.s1_cleanup.structure = structure[i]
                    })
                    .build(k)
                    .key("s1-structure"),
                ),
                setting(
                    k,
                    "s1-context",
                    "Format",
                    "",
                    SegmentedControl::new(
                        &["General", "Email"],
                        context
                            .iter()
                            .position(|value| *value == f.s1_cleanup.context),
                    )
                    .label("Format")
                    .width(Some(CONTROL_W))
                    .on_pick(move |s: &mut App, i: usize, _: &mut Tx| {
                        s.form.s1_cleanup.context = context[i]
                    })
                    .build(k)
                    .key("s1-context"),
                ),
            ]
        }
        CleanupProvider::Off => Vec::new(),
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    use whisperstream_core::config::Config;

    #[test]
    fn cleanup_options_render_and_survive_provider_switches() {
        let cfg = Config::default();
        let mut form = crate::Form::from(&cfg);
        let kit = rune_theme_opencode::kit(false);
        assert!(cleanup_settings(&form, kit).is_empty());

        form.cleanup = CleanupProvider::Codex;
        form.cleanup_prompt = rune::TextEdit::new("Use bullets.\nKeep names.");
        assert_eq!(cleanup_settings(&form, kit).len(), 1);

        form.cleanup = CleanupProvider::S1Mini;
        form.s1_cleanup.context = S1Context::Email;
        assert_eq!(cleanup_settings(&form, kit).len(), 3);

        form.provider = SttProvider::Codex;
        let saved = form.applied(&cfg);
        let reopened = crate::Form::from(&saved);
        assert_eq!(reopened.cleanup_prompt.text, "Use bullets.\nKeep names.");
        assert_eq!(reopened.s1_cleanup.context, S1Context::Email);
        assert_eq!(reopened.provider, SttProvider::Codex);
    }
}

fn transcription(s: &App, k: &Kit, hair: f32) -> El {
    let f = &s.form;
    let current = providers().iter().position(|(p, _)| *p == f.provider);
    let labels: Vec<&str> = providers().iter().map(|(_, l)| *l).collect();
    let provider = SegmentedControl::new(&labels, current)
        .label("Speech-to-text service")
        .width(Some(CONTROL_W + 80.0))
        .on_pick(|s: &mut App, i: usize, _tx: &mut Tx| s.form.provider = providers()[i].0)
        .build(k)
        .key("provider");
    let choices = [
        CleanupProvider::Off,
        CleanupProvider::Codex,
        CleanupProvider::S1Mini,
    ];
    let cleanup = SegmentedControl::new(
        &["Off", "Codex", "S1-mini"],
        choices.iter().position(|p| *p == f.cleanup),
    )
    .label("Transcript cleanup")
    .width(Some(CONTROL_W))
    .on_pick(move |s: &mut App, i: usize, _tx: &mut Tx| s.form.cleanup = choices[i])
    .build(k)
    .key("cleanup");
    let provider_help = match f.provider {
        SttProvider::FishRealtime => {
            "Fish Audio, streamed while you speak: words show up live and text is ready the moment you stop."
        }
        SttProvider::Fish => "Fish Audio, sent in one piece after you stop.",
        SttProvider::Openai => {
            "Any service with an OpenAI-style /audio/transcriptions endpoint: OpenAI, Groq, Fish Audio's compatible API or a local server."
        }
        SttProvider::Codex => {
            "Sends the recording to OpenAI after you stop. Requires Codex CLI, ChatGPT sign-in, and an audio-capable model."
        }
        SttProvider::Local if LOCAL_AVAILABLE => {
            "On this computer with a downloaded model. Nothing leaves your machine."
        }
        SttProvider::Local => "This build can't transcribe on this computer. Pick another service.",
    };
    let mut rows = vec![
        setting(k, "provider", "Service", provider_help, provider),
        setting(
            k,
            "cleanup",
            "Transcript cleanup",
            "Codex sends the transcript through your ChatGPT sign-in. S1-mini cleans English locally and requires a running llama-server.",
            cleanup,
        ),
    ];
    rows.extend(cleanup_settings(f, k));
    rows.push(setting(
        k,
        "language",
        "Language",
        if f.provider == SttProvider::Local {
            "A code such as en, es or de. Picks the recommended model; empty means English."
        } else {
            "A code such as en, es or de. Empty detects it."
        },
        field(
            k,
            "language",
            "Language",
            &f.language,
            if f.provider == SttProvider::Local { "English" } else { "Automatic" },
            |s| &mut s.form.language,
        ),
    ));
    if f.provider != SttProvider::Local {
        rows.push(setting(
            k,
            "terms",
            "Words to recognise",
            "Names and jargon, separated by commas.",
            field(
                k,
                "terms",
                "Words to recognise",
                &f.terms,
                "Acme, PTFE, …",
                |s| &mut s.form.terms,
            ),
        ));
    }
    match f.provider {
        SttProvider::FishRealtime => rows.push(setting(
            k,
            "fish-live-model",
            "Live model",
            "",
            field(
                k,
                "fish-live-model",
                "Live model",
                &f.fish_live_model,
                "transcribe-stream-1",
                |s| &mut s.form.fish_live_model,
            ),
        )),
        SttProvider::Fish => rows.push(setting(
            k,
            "fish-model",
            "Model",
            "transcribe-1-pro or transcribe-1.",
            field(
                k,
                "fish-model",
                "Model",
                &f.fish_model,
                "transcribe-1-pro",
                |s| &mut s.form.fish_model,
            ),
        )),
        SttProvider::Openai => {
            rows.push(setting(
                k,
                "openai-url",
                "Server address",
                "The base URL, ending in /v1.",
                field(
                    k,
                    "openai-url",
                    "Server address",
                    &f.openai_url,
                    "https://api.openai.com/v1",
                    |s| &mut s.form.openai_url,
                ),
            ));
            rows.push(setting(
                k,
                "openai-model",
                "Model",
                "For example gpt-transcribe on OpenAI or whisper-large-v3 on a compatible service.",
                field(
                    k,
                    "openai-model",
                    "Model",
                    &f.openai_model,
                    "gpt-4o-transcribe",
                    |s| &mut s.form.openai_model,
                ),
            ));
        }
        SttProvider::Codex => {}
        SttProvider::Local => {
            let auto = f.local_model == "auto";
            rows.push(setting(
                k,
                "local-auto",
                "Choose the model for my language",
                "Parakeet v2 for English, Parakeet v3 for its 25 languages, Qwen3 ASR for the rest. Off: pick one below.",
                switch(k, "local-auto", "Choose the model for my language", auto, |s| {
                    s.form.local_model = if s.form.local_model == "auto" {
                        models::resolve("auto", &s.form.language.text).id.to_string()
                    } else {
                        "auto".into()
                    }
                }),
            ));
        }
    }
    let mut page = col()
        .child(header(
            k,
            "Transcription",
            "Which service turns your speech into text.",
        ))
        .child(card(k, hair, "card", rows));
    if f.provider == SttProvider::Local && LOCAL_AVAILABLE {
        page = page.child(local_models(s, k, hair));
    }
    page
}

fn languages(m: &Model) -> &'static str {
    match m.id {
        models::PARAKEET_V2 => "English",
        models::PARAKEET_V3 => "25 European languages",
        models::QWEN3 => "30 languages, including Chinese, Japanese and Korean",
        models::COHERE => "14 languages; needs more memory",
        _ => "",
    }
}

fn local_models(s: &App, k: &Kit, hair: f32) -> El {
    let f = &s.form;
    let in_use = models::resolve(&f.local_model, &f.language.text).id;
    let rows = models::CATALOG
        .iter()
        .map(|m| {
            let id = m.id;
            let installed = s.installed.get(id).copied().unwrap_or(false);
            let using = id == in_use;
            let state = s.downloads.get(id);
            let mut status = match (state, installed) {
                (Some(Download::Running(pct)), _) => format!("Downloading, {pct}%"),
                (Some(Download::Failed(e)), _) => {
                    format!("Download failed: {}", e.lines().next().unwrap_or_default())
                }
                (None, true) => "Downloaded".into(),
                (None, false) => "Not downloaded".into(),
            };
            if using {
                status.push_str(if installed {
                    " · In use"
                } else {
                    " · Selected: download it to dictate"
                });
            }
            let help = format!(
                "{} · {} · {status}",
                languages(m),
                models::human_size(m.size())
            );
            let mut controls = row()
                .key(format!("model-{id}-controls"))
                .gap(6.0)
                .center_y();
            match state {
                Some(Download::Running(_)) => {
                    controls = controls.child(
                        Button::new("Stop")
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |s: &mut App| {
                                s.engine.send(crate::engine::Cmd::CancelDownload(id))
                            })
                            .build(k)
                            .key(format!("model-{id}-stop")),
                    );
                }
                _ if !installed => {
                    let label = if matches!(state, Some(Download::Failed(_))) {
                        "Retry"
                    } else {
                        "Download"
                    };
                    controls = controls.child(
                        Button::new(label)
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |s: &mut App| s.download_model(id))
                            .build(k)
                            .key(format!("model-{id}-download")),
                    );
                }
                _ => {}
            }
            if !using && f.local_model != "auto" && !matches!(state, Some(Download::Running(_))) {
                controls = controls.child(
                    Button::new("Use")
                        .variant(ButtonVariant::Neutral)
                        .on_press(move |s: &mut App| s.form.local_model = id.to_string())
                        .build(k)
                        .key(format!("model-{id}-use")),
                );
            }
            if installed && !matches!(state, Some(Download::Running(_))) {
                controls = controls.child(
                    Button::new("Delete")
                        .variant(ButtonVariant::Ghost)
                        .disabled(using)
                        .on_press(move |s: &mut App| {
                            s.engine.send(crate::engine::Cmd::DeleteModel(id))
                        })
                        .build(k)
                        .key(format!("model-{id}-delete")),
                );
            }
            setting(k, &format!("model-{id}"), m.name, &help, controls)
        })
        .collect::<Vec<_>>();
    let folder = s.models_dir();
    col()
        .key("local-models")
        .gap(8.0)
        .child(
            text("Models")
                .key("models-title")
                .role("heading")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(card(k, hair, "models-card", rows))
        .child(
            row()
                .key("models-folder")
                .gap(8.0)
                .center_y()
                .child(
                    text(format!("Kept in {}", folder.display()))
                        .key("models-folder-text")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                )
                .child(
                    Button::new("Show")
                        .variant(ButtonVariant::Ghost)
                        .on_press_tx(|s: &mut App, tx: &mut Tx| {
                            let dir = s.models_dir();
                            let _ = std::fs::create_dir_all(&dir);
                            if let Err(e) = tx.open_path(&dir) {
                                s.notice = Some(Notice::Error(format!(
                                    "Cannot open {}: {e:?}",
                                    dir.display()
                                )));
                            }
                        })
                        .build(k)
                        .key("show-models-folder"),
                ),
        )
}

const LATENCIES: [(&str, &str); 3] = [
    ("low", "Low"),
    ("normal", "Normal"),
    ("balanced", "Balanced"),
];

fn voice(s: &App, k: &Kit, hair: f32) -> El {
    let f = &s.form;
    let latency = SegmentedControl::new(
        &LATENCIES.map(|l| l.1),
        LATENCIES.iter().position(|l| l.0 == f.latency),
    )
    .label("Latency")
    .width(Some(CONTROL_W))
    .on_pick(|s: &mut App, i: usize, _tx: &mut Tx| s.form.latency = LATENCIES[i].0.to_string())
    .build(k)
    .key("latency");
    let rows = vec![
        setting(
            k,
            "voice-id",
            "Voice",
            "A Fish Audio voice model ID. Empty uses Fish Audio's default voice.",
            field(
                k,
                "voice-id",
                "Voice ID",
                &f.voice_id,
                "Default voice",
                |s| &mut s.form.voice_id,
            ),
        ),
        setting(
            k,
            "tts-model",
            "Model",
            "For example s2.1-pro.",
            field(
                k,
                "tts-model",
                "Speech model",
                &f.tts_model,
                "s2.1-pro",
                |s| &mut s.form.tts_model,
            ),
        ),
        setting(
            k,
            "latency",
            "Latency",
            "Low starts speaking soonest.",
            latency,
        ),
        setting(
            k,
            "try",
            "Try it",
            "Speaks with the settings above, saved or not.",
            row()
                .key("try-row")
                .gap(8.0)
                .center_y()
                .child(
                    TextInput::new(&f.try_text)
                        .label("Text to speak")
                        .width(Some(CONTROL_W - 84.0))
                        .on_edit(|s: &mut App| &mut s.form.try_text)
                        .on_submit(|s: &mut App, _tx: &mut Tx| s.try_voice())
                        .build(k)
                        .key("try-text"),
                )
                .child(
                    Button::new("Speak")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut App| s.try_voice())
                        .build(k)
                        .key("try-speak"),
                ),
        ),
    ];
    let mut reply = col()
        .key("reply-draft")
        .gap(8.0)
        .child(
            text("Coding reply")
                .key("reply-title")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            TextInput::new(&s.pi_project)
                .label("Project folder for a new managed Codex or Pi session")
                .placeholder("Enter an existing absolute folder path")
                .width(Some(CONTROL_W))
                .on_edit(|s: &mut App| &mut s.pi_project)
                .build(k)
                .key("agent-project-folder"),
        )
        .child(
            text(format!(
                "Codex App Server · app-owned local process · {}",
                s.codex_status
            ))
            .key("codex-status")
            .font(k.ty.ui)
            .color(k.c.text_muted),
        );
    if let Some(thread_id) = &s.codex_thread_id {
        reply = reply.child(
            text(format!("Thread: {thread_id}"))
                .key("codex-thread-id")
                .font(k.ty.ui)
                .color(k.c.text_muted),
        );
    }
    if let Some(answer) = &s.codex_reply {
        reply = reply.child(
            text(format!("Codex reply: {answer}"))
                .key("codex-reply")
                .font(k.ty.ui)
                .color(k.c.text_base),
        );
    }
    if let Some(question) = &s.codex_question {
        reply = reply
            .child(
                text(format!(
                    "Codex needs an answer in its managed session:\n{question}"
                ))
                .key("codex-question")
                .font(k.ty.ui)
                .color(k.c.text_base),
            )
            .child(
                Button::new("Cancel this Codex turn")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::CancelCodexTurn))
                    .build(k)
                    .key("cancel-codex-question"),
            );
    }
    if let Some(approval) = &s.codex_approval {
        reply = reply.child(
            text(if approval.summary.is_empty() {
                format!(
                    "{}: no safe preview is available. Whisperstream will not approve it.",
                    approval.kind
                )
            } else {
                format!("{}: {}", approval.kind, approval.summary)
            })
            .key("codex-approval")
            .font(k.ty.ui)
            .color(k.c.text_base),
        );
        if approval.summary.is_empty() {
            reply = reply.child(
                Button::new("Cancel this Codex turn")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::CancelCodexTurn))
                    .build(k)
                    .key("cancel-codex-turn"),
            );
        } else {
            reply = reply.child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("Approve this request")
                            .variant(ButtonVariant::Neutral)
                            .on_press(|s: &mut App| {
                                if let Some(request_id) = s
                                    .codex_approval
                                    .as_ref()
                                    .map(|approval| approval.request_id.clone())
                                {
                                    s.engine.send(crate::engine::Cmd::ResolveCodexApproval {
                                        request_id,
                                        decision: "accept",
                                    });
                                }
                            })
                            .build(k)
                            .key("approve-codex-request"),
                    )
                    .child(
                        Button::new("Decline this request")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut App| {
                                if let Some(request_id) = s
                                    .codex_approval
                                    .as_ref()
                                    .map(|approval| approval.request_id.clone())
                                {
                                    s.engine.send(crate::engine::Cmd::ResolveCodexApproval {
                                        request_id,
                                        decision: "decline",
                                    });
                                }
                            })
                            .build(k)
                            .key("decline-codex-request"),
                    ),
            );
        }
    }
    if s.codex_thread_id.is_some() {
        reply = reply.child(
            Button::new("Disconnect Codex")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::DisconnectCodex))
                .build(k)
                .key("disconnect-codex"),
        );
    } else if !s.codex_status.starts_with("Starting") {
        reply = reply.child(
            Button::new("Connect Codex (start a new thread)")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut App| {
                    s.engine.send(crate::engine::Cmd::ConnectCodex(
                        s.pi_project.text.trim().to_string(),
                    ))
                })
                .build(k)
                .key("connect-codex"),
        );
    }
    let desktop_origin = s.desktop_reply_draft_from.clone();
    if let Some(draft) = &s.reply_draft {
        if let Some(source) = &desktop_origin {
            let available = s.desktop_live_replies.contains(&source.record_id);
            let next = if available {
                "Review your draft before sending."
            } else {
                "Copy and paste your draft into that session."
            };
            reply = reply.child(
                text(format!("Reply to {} session {} · {next}", source.provider, source.session_id))
                    .key("desktop-reply-source")
                    .font(k.ty.ui)
                    .color(k.c.text_base),
            );
        }
        reply = reply
            .child(
                TextInput::new(draft)
                    .label("Reply draft")
                    .width(Some(CONTROL_W))
                    .on_edit(|s: &mut App| s.reply_draft.as_mut().expect("reply draft exists"))
                    .build(k)
                    .key("reply-text"),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("Copy reply")
                            .variant(ButtonVariant::Neutral)
                            .on_press(|s: &mut App| {
                                let text = s.reply_draft.as_ref().and_then(crate::reply_text);
                                if let Some(text) = text {
                                    match arboard::Clipboard::new()
                                        .and_then(|mut clipboard| clipboard.set_text(text))
                                    {
                                        Ok(()) => s.notice = Some(crate::Notice::Info(
                                            "Reply copied. Paste it into the chosen agent session."
                                                .into(),
                                        )),
                                        Err(e) => {
                                            s.notice = Some(crate::Notice::Error(format!(
                                                "Cannot copy reply: {e}"
                                            )))
                                        }
                                    }
                                }
                            })
                            .build(k)
                            .key("copy-reply"),
                    )
                    .child(
                        Button::new("Discard")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut App| {
                                s.reply_draft = None;
                                if let Some(source) = s.desktop_reply_draft_from.take() {
                                    s.engine.send(crate::engine::Cmd::ReleaseDesktopReply(source.record_id));
                                }
                            })
                            .build(k)
                            .key("discard-reply"),
                    ),
            );
        if let Some(source) = &desktop_origin
            && s.desktop_live_replies.contains(&source.record_id)
        {
            let record_id = source.record_id.clone();
            reply = reply.child(
                Button::new("Send reply to source session")
                    .variant(ButtonVariant::Neutral)
                    .on_press(move |s: &mut App| {
                        let current = s.desktop_reply_draft_from.as_ref()
                            .is_some_and(|source| source.record_id == record_id);
                        if current && let Some(text) = s.reply_draft.as_ref().and_then(crate::reply_text) {
                            s.engine.send(crate::engine::Cmd::SendDesktopReply {
                                record_id: record_id.clone(),
                                text,
                            });
                        }
                    })
                    .build(k)
                    .key("send-desktop-reply"),
            );
        }
        if s.codex_thread_id.is_some() && desktop_origin.is_none() {
            reply = reply.child(
                Button::new("Send draft to this Codex thread")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut App| {
                        if let Some(text) = s.reply_draft.as_ref().filter(|_| s.desktop_reply_draft_from.is_none()).and_then(crate::reply_text) {
                            s.engine.send(crate::engine::Cmd::SendCodex(text));
                        } else {
                            s.notice = Some(crate::Notice::Error(
                                "Edit or record a non-empty reply first.".into(),
                            ));
                        }
                    })
                    .build(k)
                    .key("send-codex"),
            );
        }
    }
    reply = reply.child(
        text(format!(
            "Pi RPC · app-owned local process · {}",
            s.pi_status
        ))
        .key("pi-status")
        .font(k.ty.ui)
        .color(k.c.text_muted),
    );
    if let Some(session_id) = &s.pi_session_id {
        reply = reply.child(
            text(format!("Pi session: {session_id}"))
                .key("pi-session-id")
                .font(k.ty.ui)
                .color(k.c.text_muted),
        );
        if let Some(answer) = &s.pi_reply {
            reply = reply.child(
                text(format!("Pi reply: {answer}"))
                    .key("pi-reply")
                    .font(k.ty.ui)
                    .color(k.c.text_base),
            );
        }
        reply = reply.child(
            Button::new("Disconnect Pi")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::DisconnectPi))
                .build(k)
                .key("disconnect-pi"),
        );
        if s.reply_draft.is_some() && desktop_origin.is_none() {
            reply = reply.child(
                Button::new("Send draft to this Pi session")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut App| {
                        if let Some(text) = s.reply_draft.as_ref().filter(|_| s.desktop_reply_draft_from.is_none()).and_then(crate::reply_text) {
                            s.engine.send(crate::engine::Cmd::SendPi(text));
                        } else {
                            s.notice = Some(crate::Notice::Error(
                                "Edit or record a non-empty reply first.".into(),
                            ));
                        }
                    })
                    .build(k)
                    .key("send-pi"),
            );
        }
    } else if !s.pi_status.starts_with("Starting") {
        reply = reply.child(
            Button::new("Connect Pi in this folder")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut App| {
                    s.engine.send(crate::engine::Cmd::ConnectPi(
                        s.pi_project.text.trim().to_string(),
                    ))
                })
                .build(k)
                .key("connect-pi"),
        );
    }
    reply = reply.child(text(format!("Claude Code · app-owned local process · {} · permission prompts are denied when no host approval UI is available", s.claude_status)).key("claude-status").font(k.ty.ui).color(k.c.text_muted));
    if let Some(id)=&s.claude_session_id {
        reply=reply.child(text(format!("Claude session: {id}")).key("claude-session-id").font(k.ty.ui).color(k.c.text_muted));
        if let Some(answer)=&s.claude_reply { reply=reply.child(text(format!("Claude reply: {answer}")).key("claude-reply").font(k.ty.ui).color(k.c.text_base)); }
        reply=reply.child(Button::new("Disconnect Claude Code").variant(ButtonVariant::Ghost).on_press(|s:&mut App|s.engine.send(crate::engine::Cmd::DisconnectClaude)).build(k).key("disconnect-claude"));
        if s.reply_draft.is_some() && desktop_origin.is_none() { reply=reply.child(Button::new("Send draft to this Claude session").variant(ButtonVariant::Neutral).on_press(|s:&mut App|{if let Some(text)=s.reply_draft.as_ref().filter(|_| s.desktop_reply_draft_from.is_none()).and_then(crate::reply_text){s.engine.send(crate::engine::Cmd::SendClaude(text));}else{s.notice=Some(crate::Notice::Error("Edit or record a non-empty reply first.".into()));}}).build(k).key("send-claude")); }
    } else if !s.claude_status.starts_with("Starting") { reply=reply.child(Button::new("Connect Claude Code in this folder").variant(ButtonVariant::Neutral).on_press(|s:&mut App|s.engine.send(crate::engine::Cmd::ConnectClaude(s.pi_project.text.trim().to_string()))).build(k).key("connect-claude")); }
    reply=reply.child(Button::new("List Orca sessions").variant(ButtonVariant::Neutral).on_press(|s:&mut App|s.engine.send(crate::engine::Cmd::ListOrca)).build(k).key("list-orca"));
    for session in &s.orca_sessions { reply=reply.child(text(format!("{} · {} · {} · {}",session.id,session.kind,session.title,session.state)).key(format!("orca-row-{}",session.id)).font(k.ty.ui).color(k.c.text_muted)); }
    reply=reply.child(TextInput::new(&s.orca_session_edit).label("Orca session ID (copy from list)").placeholder("Paste an Orca session ID").width(Some(CONTROL_W)).on_edit(|s:&mut App|&mut s.orca_session_edit).build(k).key("orca-session-id"))
        .child(Button::new("Inspect this Orca session").variant(ButtonVariant::Neutral).on_press(|s:&mut App|s.engine.send(crate::engine::Cmd::InspectOrca(s.orca_session_edit.text.trim().to_string()))).build(k).key("inspect-orca"))
        .child(Button::new("Start Orca history monitor").variant(ButtonVariant::Neutral).on_press(|s:&mut App|s.engine.send(crate::engine::Cmd::StartOrcaMonitor(s.orca_session_edit.text.trim().to_string()))).build(k).key("start-orca-monitor"))
        .child(Button::new("Stop Orca history monitor").variant(ButtonVariant::Ghost).on_press(|s:&mut App|s.engine.send(crate::engine::Cmd::StopOrcaMonitor)).build(k).key("stop-orca-monitor"))
        .child(text(format!("Orca · {}",s.orca_status)).key("orca-status").font(k.ty.ui).color(k.c.text_muted));
    if let Some(kind)=&s.orca_kind {
        let observed_id=s.orca_observed_id.as_deref().unwrap_or("unknown");
        reply=reply.child(text(format!("Observed target: {} Orca session · {}",kind,observed_id)).key("orca-target").font(k.ty.ui).color(k.c.text_base));
        if let Some(answer)=&s.orca_reply { let visible_answer=answer.clone();reply=reply.child(text(format!("Orca session history · latest assistant message (not correlated to a sent draft): {answer}")).key("orca-reply").font(k.ty.ui).color(k.c.text_base));if s.speak_agent_replies {reply=reply.child(Button::new("Play selected Orca session history").variant(ButtonVariant::Neutral).on_press(move|s:&mut App|{if let Some(id)=s.orca_observed_id.clone().filter(|id|id==s.orca_session_edit.text.trim()){s.engine.send(crate::engine::Cmd::PlayOrcaHistory(id,visible_answer.clone()));}}).build(k).key("play-orca-history"));}else{reply=reply.child(text("Enable agent reply playback to play this history message.").key("orca-playback-disabled").font(k.ty.ui).color(k.c.text_muted));} }
        if kind=="chat" && s.orca_observed_id.as_deref()==Some(s.orca_session_edit.text.trim()) && s.reply_draft.is_some() && desktop_origin.is_none() && !s.orca_send_locked { reply=reply.child(Button::new("Send draft to this Orca chat").variant(ButtonVariant::Neutral).on_press(|s:&mut App|{if let Some(text)=s.reply_draft.as_ref().filter(|_| s.desktop_reply_draft_from.is_none()).and_then(crate::reply_text){if let Some(id)=s.orca_observed_id.clone().filter(|id|id==s.orca_session_edit.text.trim()){s.engine.send(crate::engine::Cmd::SendOrca(id,text));}}else{s.notice=Some(crate::Notice::Error("Edit or record a non-empty reply first.".into()));}}).build(k).key("send-orca")); }
        if kind=="chat" && s.orca_send_locked { reply=reply.child(text("Inspect this session before another send. The previous delivery may still be queued or running.").key("orca-send-locked").font(k.ty.ui).color(k.c.text_muted)); }
        if kind=="terminal" && s.reply_draft.is_some() { reply=reply.child(text("Terminal conversations are read-only here. Copy the reviewed draft and paste it in the selected Orca terminal yourself.").key("orca-terminal-manual").font(k.ty.ui).color(k.c.text_muted)); }
    }
    reply=reply.child(TextInput::new(&s.desktop_hook_session_edit).label("Desktop session ID filter (optional; blank = all sessions)").placeholder("Blank observes all sessions").width(Some(CONTROL_W)).on_edit(|s:&mut App|&mut s.desktop_hook_session_edit).build(k).key("desktop-hook-session"))
        .child(Button::new(if s.desktop_hook_observing {"Stop desktop observer"} else {"Start desktop observer for this project"}).variant(ButtonVariant::Neutral).on_press(|s:&mut App|s.engine.send(if s.desktop_hook_observing {crate::engine::Cmd::StopDesktopHooks} else {crate::engine::Cmd::StartDesktopHooks(s.pi_project.text.trim().to_string(),s.desktop_hook_session_edit.text.trim().to_string())})).build(k).key("desktop-hook-toggle"))
        .child(text(format!("Desktop observer · {} · project-local and opt-in",s.desktop_hook_status)).key("desktop-hook-status").font(k.ty.ui).color(k.c.text_muted));
    if !s.desktop_hook_sessions.is_empty() { reply=reply.child(text(format!("Sessions seen in this project: {}. Enter one above and restart observation to follow it.",s.desktop_hook_sessions.join(", "))).key("desktop-hook-sessions").font(k.ty.ui).color(k.c.text_muted)); }
    if let Some(event)=&s.desktop_hook_target {
        reply=reply.child(text(format!("Observed target: {} session {} · {}{}",event.provider,event.session_id,event.state,event.turn_id.as_deref().map(|id|format!(" · turn {id}")).unwrap_or_default())).key("desktop-hook-target").font(k.ty.ui).color(k.c.text_base));
        if let Some(answer)=&event.reply {
            reply=reply.child(text(format!("Observed final message: {answer}")).key("desktop-hook-reply").font(k.ty.ui).color(k.c.text_base));
        }
    }
    if let Some(prompt) = &s.desktop_reply_prompt {
        let record_id = prompt.record_id.clone();
        let skip_id = prompt.record_id.clone();
        reply = reply
            .child(
                text(format!(
                    "Desktop {} session {} · Would you like to respond?",
                    prompt.provider, prompt.session_id
                ))
                .key("desktop-reply-prompt")
                .font(k.ty.ui)
                .color(k.c.text_base),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("Record reply")
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |s: &mut App| {
                                if s.reply_draft.is_some()
                                    || s.voice_draft.is_some()
                                    || s.voice_draft_recording
                                {
                                    s.notice = Some(crate::Notice::Error(
                                        "Finish or discard the current draft or recording first."
                                            .into(),
                                    ));
                                } else {
                                    s.engine.send(crate::engine::Cmd::AnswerDesktopReply {
                                        record_id: record_id.clone(),
                                        record: true,
                                    });
                                }
                            })
                            .build(k)
                            .key("desktop-reply-record"),
                    )
                    .child(
                        Button::new("Skip")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut App| {
                                s.engine.send(crate::engine::Cmd::AnswerDesktopReply {
                                    record_id: skip_id.clone(),
                                    record: false,
                                })
                            })
                            .build(k)
                            .key("desktop-reply-skip"),
                    ),
            );
    }
    if s.voice_draft_recording {
        reply = reply.child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Stop voice draft")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::FinishVoiceDraft))
                        .build(k)
                        .key("stop-voice-draft"),
                )
                .child(
                    Button::new("Cancel recording")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::CancelVoiceDraft))
                        .build(k)
                        .key("cancel-voice-draft"),
                ),
        );
    } else {
        reply = reply.child(
            Button::new("Record voice reply")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::VoiceDraft))
                .build(k)
                .key("record-voice-reply"),
        );
    }
    reply = reply
        .child(
            Button::new("Use recognized draft for reply")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut App| s.prepare_reply())
                .build(k)
                .key("prepare-reply"),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Switch::new(s.speak_agent_replies)
                        .label("Speak agent replies aloud")
                        .hide_label()
                        .on_toggle(|s: &mut App| {
                            s.speak_agent_replies = !s.speak_agent_replies;
                            s.engine
                                .send(crate::engine::Cmd::SpeakAgentReplies(s.speak_agent_replies));
                        })
                        .build(k)
                        .key("speak-agent-replies"),
                )
                .child(
                    Button::new(if s.speech_muted {
                        "Unmute speech"
                    } else {
                        "Mute speech"
                    })
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut App| {
                        s.speech_muted = !s.speech_muted;
                        s.engine
                            .send(crate::engine::Cmd::MuteSpeech(s.speech_muted));
                    })
                    .build(k)
                    .key("mute-speech"),
                )
                .child(
                    Button::new("Stop playback")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut App| s.engine.send(crate::engine::Cmd::StopSpeech))
                        .build(k)
                        .key("stop-playback"),
                ),
        );
    col()
        .child(header(
            k,
            "Voice",
            "Fish Audio reads text aloud: \"Speak Clipboard\" in the menu, or the button below.",
        ))
        .child(card(k, hair, "card", rows))
        .child(reply)
}

fn key_row(s: &App, k: &Kit, service: Service) -> El {
    let (i, id, title) = match service {
        Service::Fish => (0, "fish-key", "Fish Audio"),
        Service::OpenAi => (1, "openai-key", "OpenAI-compatible service"),
    };
    let saved = &s.key_hints[i];
    let help = match (saved, service) {
        (Some(hint), _) => format!("Saved ({hint}). Paste a new key to replace it."),
        (None, Service::Fish) => {
            "Needed for Fish transcription and the voice. Get one at fish.audio.".to_string()
        }
        (None, Service::OpenAi) => "Leave empty for local servers that need no key.".to_string(),
    };
    let input = TextInput::new(&s.key_edits[i])
        .label(format!("{title} API key"))
        .placeholder(if saved.is_some() {
            "New key"
        } else {
            "Paste key"
        })
        .secure()
        .width(Some(CONTROL_W - 70.0))
        .on_edit(move |s: &mut App| &mut s.key_edits[i])
        .on_submit(move |s: &mut App, _tx: &mut Tx| s.save_key(service))
        .build(k)
        .key(format!("{id}-input"));
    let controls = row()
        .key(format!("{id}-controls"))
        .gap(6.0)
        .center_y()
        .child(input)
        .child(
            Button::new("Save")
                .variant(ButtonVariant::Neutral)
                .disabled(s.key_edits[i].text.trim().is_empty())
                .on_press(move |s: &mut App| s.save_key(service))
                .build(k)
                .key(format!("{id}-save")),
        );
    let controls = if saved.is_some() {
        controls.child(
            Button::new("Remove")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut App| s.remove_key(service))
                .build(k)
                .key(format!("{id}-remove")),
        )
    } else {
        controls
    };
    setting(k, id, title, &help, controls)
}

fn keys(s: &App, k: &Kit, hair: f32) -> El {
    let store = if cfg!(target_os = "macos") {
        "Keys are kept in your login Keychain, never in the settings file."
    } else if cfg!(windows) {
        "Keys are kept in Windows Credential Manager, never in the settings file."
    } else {
        "Keys are kept in the system keyring, never in the settings file."
    };
    let mut page = col().child(header(k, "API keys", store)).child(card(
        k,
        hair,
        "card",
        vec![key_row(s, k, Service::Fish), key_row(s, k, Service::OpenAi)],
    ));
    let overrides: Vec<String> = [&s.cfg.fish.api_key_env, &s.cfg.openai.api_key_env]
        .into_iter()
        .filter(|name| {
            !name.is_empty() && std::env::var(name.as_str()).is_ok_and(|v| !v.trim().is_empty())
        })
        .map(|name| name.to_string())
        .collect();
    if !overrides.is_empty() {
        page = page.child(
            text(format!(
                "{} is set in the environment and takes priority over the saved key.",
                overrides.join(" and ")
            ))
            .key("env-note")
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap(),
        );
    }
    page
}

fn about(s: &App, k: &Kit, hair: f32) -> El {
    let mut rows = vec![
        setting(
            k,
            "version",
            "Version",
            &format!("Whisperstream {} (Rust edition)", env!("CARGO_PKG_VERSION")),
            el(),
        ),
        setting(
            k,
            "settings-file",
            "Settings file",
            &s.path.display().to_string(),
            Button::new("Show")
                .variant(ButtonVariant::Neutral)
                .on_press_tx(|s: &mut App, tx: &mut Tx| {
                    let target = s
                        .path
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| s.path.clone());
                    if let Err(e) = tx.open_path(&target) {
                        s.notice = Some(Notice::Error(format!(
                            "Cannot open {}: {e:?}",
                            target.display()
                        )));
                    }
                })
                .build(k)
                .key("show-settings-file"),
        ),
    ];
    if cfg!(target_os = "macos") {
        rows.push(setting(
            k,
            "permissions",
            "Permissions",
            "macOS asks for the microphone the first time you dictate. Pasting needs Accessibility: add Whisperstream in Privacy & Security, Accessibility.",
            Button::new("Open")
                .variant(ButtonVariant::Neutral)
                .on_press_tx(|s: &mut App, tx: &mut Tx| {
                    if let Err(e) = tx.open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") {
                        s.notice = Some(Notice::Error(format!("Cannot open System Settings: {e:?}")));
                    }
                })
                .build(k)
                .key("open-privacy"),
        ));
    }
    rows.push(setting(
        k,
        "credits",
        "Credits",
        "A Rust rebuild of Whisperstream by Lanreal Technologies, which builds on Will Hampson's Chirp. Interface drawn with Rune. Licensed GPL-3.0-only.",
        el(),
    ));
    rows.push(setting(
        k,
        "quit",
        "Quit",
        "Stops listening for the shortcut until you open Whisperstream again.",
        Button::new("Quit Whisperstream")
            .variant(ButtonVariant::Neutral)
            .on_press_tx(|_s: &mut App, tx: &mut Tx| tx.quit())
            .build(k)
            .key("quit"),
    ));
    col()
        .child(header(k, "About", ""))
        .child(card(k, hair, "card", rows))
}

fn footer(s: &App, k: &Kit) -> El {
    let dirty = s.dirty();
    let (message, color) = match &s.notice {
        Some(Notice::Error(error)) => (
            error.lines().next().unwrap_or_default().to_string(),
            k.c.text_base,
        ),
        Some(Notice::Info(message)) => (message.clone(), k.c.text_muted),
        None if dirty => (
            format!(
                "Unsaved changes. {} saves.",
                if cfg!(target_os = "macos") {
                    "⌘S"
                } else {
                    "Ctrl+S"
                }
            ),
            k.c.text_muted,
        ),
        None => (String::new(), k.c.text_muted),
    };
    let mut status = row()
        .key("status")
        .role("status")
        .label(message.clone())
        .live_region(rune::LiveRegion::Polite)
        .grow(1.0)
        .shrink()
        .gap(6.0)
        .center_y();
    match &s.notice {
        Some(Notice::Error(_)) => {
            status = status.child(
                icon(&oc::WARNING, 16.0)
                    .key("status-icon")
                    .color(k.c.icon_base),
            )
        }
        Some(Notice::Info(_)) => {
            status = status.child(
                icon(&oc::CIRCLE_CHECK, 16.0)
                    .key("status-icon")
                    .color(k.c.icon_muted),
            )
        }
        None => {}
    }
    row()
        .key("footer")
        .w_full()
        .px(36.0)
        .py(12.0)
        .gap(8.0)
        .center_y()
        .child(
            status.child(
                text(message)
                    .key("status-text")
                    .font(k.ty.ui)
                    .color(color)
                    .truncate(),
            ),
        )
        .child(
            Button::new("Revert")
                .variant(ButtonVariant::Neutral)
                .disabled(!dirty)
                .on_press(|s: &mut App| s.revert())
                .build(k)
                .key("revert"),
        )
        .child(
            Button::new("Save")
                .variant(ButtonVariant::Contrast)
                .disabled(!dirty)
                .on_press(|s: &mut App| s.save())
                .build(k)
                .key("save"),
        )
}
