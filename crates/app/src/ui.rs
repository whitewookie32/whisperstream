//! The settings window: a sidebar of pages, then each page's settings as rows in a card, each
//! with its title and help on the left and its control on the right. Every control has a key
//! (for `--script` and `--tree`) and an accessible name.

use rune::{Color, Cx, El, ScrollSpec, TextStyle, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Kit, SegmentedControl, ShortcutRecorder, Switch, TextInput};
use rune_theme_opencode::icons as oc;
use whisperstream_core::config::{HotkeyMode, SttProvider};
use whisperstream_core::keys::Service;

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
        .child(el().key("sidebar-edge").w(hair).h_full().fill(k.c.border_base))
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
    let mut nav = el().key("nav").role("tablist").label("Settings pages").w(w).h(Page::ALL.len() as f32 * NAV_PITCH).child(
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
                .hover(if selected { Color::TRANSPARENT } else { c.hover })
                .on_press(move |s: &mut App| s.page = page)
                .child(icon(glyph(page), 16.0).key("icon").color(if selected { c.icon_base } else { c.icon_muted }))
                .child(text(page.title()).key("label").font(k.ty.ui).color(if selected { c.text_base } else { c.text_muted })),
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
        .child(text("Whisperstream").key("app-name").role("heading").font(TITLE).color(c.text_base).px(8.0))
        .child(nav)
        .child(spacer())
        .child(
            text(if s.paused { "Dictation paused".to_string() } else { format!("Dictate with {}", crate::tray::pretty_chord(&s.cfg.dictation.hotkey)) })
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
            col().key("scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(
                page.key(format!("body-{}", s.page.id())).w_full().px(36.0).pt(28.0).pb(24.0).gap(18.0),
            ),
        )
        .child(el().key("footer-edge").h(hair).w_full().fill(k.c.border_base))
        .child(footer(s, k))
}

fn header(k: &Kit, title: &str, desc: &str) -> El {
    col()
        .key("header")
        .gap(2.0)
        .child(text(title).key("title").role("heading").font(TITLE).color(k.c.text_base))
        .child(text(desc).key("desc").font(k.ty.ui).color(k.c.text_muted).wrap())
}

fn card(k: &Kit, hair: f32, key: &str, rows: Vec<El>) -> El {
    let mut inner = col().key("rows").w_full();
    let n = rows.len();
    for (i, r) in rows.into_iter().enumerate() {
        inner = inner.child(r);
        if i + 1 < n {
            inner = inner.child(el().key(format!("sep{i}")).h(hair).w_full().fill(k.c.border_base));
        }
    }
    col().key(key.to_string()).w_full().radius(8.0).fill(k.c.layer_01).border(0.5, k.c.border_muted).px(16.0).child(inner)
}

fn setting(k: &Kit, id: &str, title: &str, help: &str, control: El) -> El {
    let mut copy = col().key("copy").grow(1.0).shrink().gap(1.0).child(text(title).key("title").font(k.ty.ui_medium).color(k.c.text_base));
    if !help.is_empty() {
        copy = copy.child(text(help).key("desc").font(k.ty.ui).color(k.c.text_muted).wrap());
    }
    row().key(format!("row-{id}")).w_full().py(12.0).gap(16.0).center_y().child(copy).child(control)
}

fn switch(k: &Kit, id: &'static str, label: &str, on: bool, flip: fn(&mut App)) -> El {
    Switch::new(on).label(label).hide_label().on_toggle(flip).build(k).key(id)
}

fn field(k: &Kit, id: &'static str, label: &str, edit: &rune::TextEdit, placeholder: &str, access: fn(&mut App) -> &mut rune::TextEdit) -> El {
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
        .label("Dictation shortcut")
        .width(CONTROL_W)
        .on_change(|s: &mut App, shortcut, _tx| s.change_hotkey(shortcut))
        .build(k);
    let mode = SegmentedControl::new(&["Hold to talk", "Press to toggle"], Some(if f.mode == HotkeyMode::Hold { 0 } else { 1 }))
        .label("How the shortcut works")
        .width(Some(CONTROL_W))
        .on_pick(|s: &mut App, i: usize, _tx: &mut Tx| s.form.mode = if i == 0 { HotkeyMode::Hold } else { HotkeyMode::Toggle })
        .build(k)
        .key("mode");
    let hold_help = if cfg!(target_os = "macos") {
        "Hold: recording stops when you let go of the modifier keys. Press: press once to start, again to finish."
    } else {
        "Hold: recording stops when you let go. Press: press once to start, again to finish."
    };
    let rows = vec![
        setting(k, "hotkey", "Dictation shortcut", "Works in every app. Click, then press the new keys. Esc cancels, Backspace clears.", recorder),
        setting(k, "mode", "Shortcut style", hold_help, mode),
        setting(k, "paste", "Paste into the active app", "Off: the text is only copied to the clipboard.", switch(k, "paste", "Paste into the active app", f.paste, |s| s.form.paste = !s.form.paste)),
        setting(k, "restore", "Keep my clipboard", "Put back what was on the clipboard after pasting.", switch(k, "restore", "Keep my clipboard", f.restore, |s| s.form.restore = !s.form.restore)),
        setting(k, "overlay", "Recording indicator", "A small pill at the top of the screen while you speak.", switch(k, "overlay", "Recording indicator", f.overlay, |s| s.form.overlay = !s.form.overlay)),
        setting(
            k,
            "autostart",
            "Start at login",
            "Applies right away.",
            Switch::new(s.autostart).label("Start at login").hide_label().on_toggle(|s: &mut App| s.toggle_autostart()).build(k).key("autostart"),
        ),
    ];
    let mut page = col().child(header(k, "General", "Hold the shortcut, speak, let go: the text lands where your cursor is.")).child(card(k, hair, "card", rows));
    if let Some(last) = &s.last_text {
        page = page.child(
            col()
                .key("last")
                .gap(4.0)
                .child(text("Last dictation").key("last-title").font(k.ty.ui_medium).color(k.c.text_base))
                .child(text(last.clone()).key("last-text").font(k.ty.ui).color(k.c.text_muted).wrap().max_lines(4)),
        );
    }
    page
}

const PROVIDERS: [(SttProvider, &str); 3] =
    [(SttProvider::FishRealtime, "Fish live"), (SttProvider::Fish, "Fish"), (SttProvider::Openai, "OpenAI-style")];

fn transcription(s: &App, k: &Kit, hair: f32) -> El {
    let f = &s.form;
    let current = PROVIDERS.iter().position(|(p, _)| *p == f.provider);
    let labels: Vec<&str> = PROVIDERS.iter().map(|(_, l)| *l).collect();
    let provider = SegmentedControl::new(&labels, current)
        .label("Speech-to-text service")
        .width(Some(CONTROL_W + 60.0))
        .on_pick(|s: &mut App, i: usize, _tx: &mut Tx| s.form.provider = PROVIDERS[i].0)
        .build(k)
        .key("provider");
    let provider_help = match f.provider {
        SttProvider::FishRealtime => "Fish Audio, streamed while you speak: words show up live and text is ready the moment you stop.",
        SttProvider::Fish => "Fish Audio, sent in one piece after you stop.",
        SttProvider::Openai => "Any service with an OpenAI-style /audio/transcriptions endpoint: OpenAI, Groq, Fish Audio's compatible API or a local server.",
    };
    let mut rows = vec![
        setting(k, "provider", "Service", provider_help, provider),
        setting(k, "language", "Language", "A code such as en, es or de. Empty detects it.", field(k, "language", "Language", &f.language, "Automatic", |s| &mut s.form.language)),
        setting(
            k,
            "terms",
            "Words to recognise",
            "Names and jargon, separated by commas.",
            field(k, "terms", "Words to recognise", &f.terms, "Acme, PTFE, …", |s| &mut s.form.terms),
        ),
    ];
    match f.provider {
        SttProvider::FishRealtime => rows.push(setting(
            k,
            "fish-live-model",
            "Live model",
            "",
            field(k, "fish-live-model", "Live model", &f.fish_live_model, "transcribe-stream-1", |s| &mut s.form.fish_live_model),
        )),
        SttProvider::Fish => rows.push(setting(
            k,
            "fish-model",
            "Model",
            "transcribe-1-pro or transcribe-1.",
            field(k, "fish-model", "Model", &f.fish_model, "transcribe-1-pro", |s| &mut s.form.fish_model),
        )),
        SttProvider::Openai => {
            rows.push(setting(
                k,
                "openai-url",
                "Server address",
                "The base URL, ending in /v1.",
                field(k, "openai-url", "Server address", &f.openai_url, "https://api.openai.com/v1", |s| &mut s.form.openai_url),
            ));
            rows.push(setting(
                k,
                "openai-model",
                "Model",
                "For example gpt-4o-transcribe or whisper-large-v3.",
                field(k, "openai-model", "Model", &f.openai_model, "gpt-4o-transcribe", |s| &mut s.form.openai_model),
            ));
        }
    }
    col().child(header(k, "Transcription", "Which service turns your speech into text.")).child(card(k, hair, "card", rows))
}

const LATENCIES: [(&str, &str); 3] = [("low", "Low"), ("normal", "Normal"), ("balanced", "Balanced")];

fn voice(s: &App, k: &Kit, hair: f32) -> El {
    let f = &s.form;
    let latency = SegmentedControl::new(&LATENCIES.map(|l| l.1), LATENCIES.iter().position(|l| l.0 == f.latency))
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
            field(k, "voice-id", "Voice ID", &f.voice_id, "Default voice", |s| &mut s.form.voice_id),
        ),
        setting(k, "tts-model", "Model", "For example s2.1-pro.", field(k, "tts-model", "Speech model", &f.tts_model, "s2.1-pro", |s| &mut s.form.tts_model)),
        setting(k, "latency", "Latency", "Low starts speaking soonest.", latency),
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
                .child(Button::new("Speak").variant(ButtonVariant::Neutral).on_press(|s: &mut App| s.try_voice()).build(k).key("try-speak")),
        ),
    ];
    col()
        .child(header(k, "Voice", "Fish Audio reads text aloud: \"Speak Clipboard\" in the menu, or the button below."))
        .child(card(k, hair, "card", rows))
}

fn key_row(s: &App, k: &Kit, service: Service) -> El {
    let (i, id, title) = match service {
        Service::Fish => (0, "fish-key", "Fish Audio"),
        Service::OpenAi => (1, "openai-key", "OpenAI-compatible service"),
    };
    let saved = &s.key_hints[i];
    let help = match (saved, service) {
        (Some(hint), _) => format!("Saved ({hint}). Paste a new key to replace it."),
        (None, Service::Fish) => "Needed for Fish transcription and the voice. Get one at fish.audio.".to_string(),
        (None, Service::OpenAi) => "Leave empty for local servers that need no key.".to_string(),
    };
    let input = TextInput::new(&s.key_edits[i])
        .label(format!("{title} API key"))
        .placeholder(if saved.is_some() { "New key" } else { "Paste key" })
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
            Button::new("Remove").variant(ButtonVariant::Ghost).on_press(move |s: &mut App| s.remove_key(service)).build(k).key(format!("{id}-remove")),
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
    let mut page = col()
        .child(header(k, "API keys", store))
        .child(card(k, hair, "card", vec![key_row(s, k, Service::Fish), key_row(s, k, Service::OpenAi)]));
    let overrides: Vec<String> = [&s.cfg.fish.api_key_env, &s.cfg.openai.api_key_env]
        .into_iter()
        .filter(|name| !name.is_empty() && std::env::var(name.as_str()).is_ok_and(|v| !v.trim().is_empty()))
        .map(|name| name.to_string())
        .collect();
    if !overrides.is_empty() {
        page = page.child(
            text(format!("{} is set in the environment and takes priority over the saved key.", overrides.join(" and ")))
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
        setting(k, "version", "Version", &format!("Whisperstream {} (Rust edition)", env!("CARGO_PKG_VERSION")), el()),
        setting(
            k,
            "settings-file",
            "Settings file",
            &s.path.display().to_string(),
            Button::new("Show")
                .variant(ButtonVariant::Neutral)
                .on_press_tx(|s: &mut App, tx: &mut Tx| {
                    let target = s.path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| s.path.clone());
                    if let Err(e) = tx.open_path(&target) {
                        s.notice = Some(Notice::Error(format!("Cannot open {}: {e:?}", target.display())));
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
        Button::new("Quit Whisperstream").variant(ButtonVariant::Neutral).on_press_tx(|_s: &mut App, tx: &mut Tx| tx.quit()).build(k).key("quit"),
    ));
    col().child(header(k, "About", "")).child(card(k, hair, "card", rows))
}

fn footer(s: &App, k: &Kit) -> El {
    let dirty = s.dirty();
    let (message, color) = match &s.notice {
        Some(Notice::Error(error)) => (error.lines().next().unwrap_or_default().to_string(), k.c.text_base),
        Some(Notice::Info(message)) => (message.clone(), k.c.text_muted),
        None if dirty => (format!("Unsaved changes. {} saves.", if cfg!(target_os = "macos") { "⌘S" } else { "Ctrl+S" }), k.c.text_muted),
        None => (String::new(), k.c.text_muted),
    };
    let mut status = row().key("status").role("status").label(message.clone()).live_region(rune::LiveRegion::Polite).grow(1.0).shrink().gap(6.0).center_y();
    match &s.notice {
        Some(Notice::Error(_)) => status = status.child(icon(&oc::WARNING, 16.0).key("status-icon").color(k.c.icon_base)),
        Some(Notice::Info(_)) => status = status.child(icon(&oc::CIRCLE_CHECK, 16.0).key("status-icon").color(k.c.icon_muted)),
        None => {}
    }
    row()
        .key("footer")
        .w_full()
        .px(36.0)
        .py(12.0)
        .gap(8.0)
        .center_y()
        .child(status.child(text(message).key("status-text").font(k.ty.ui).color(color).truncate()))
        .child(Button::new("Revert").variant(ButtonVariant::Neutral).disabled(!dirty).on_press(|s: &mut App| s.revert()).build(k).key("revert"))
        .child(Button::new("Save").variant(ButtonVariant::Contrast).disabled(!dirty).on_press(|s: &mut App| s.save()).build(k).key("save"))
}
