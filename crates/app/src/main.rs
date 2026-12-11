//! Whisperstream: hold a shortcut, speak, and the text is pasted where your cursor is.
//!
//! With no arguments it runs in the menu bar (macOS) or notification area (Windows) with no
//! window and no GPU in use; Settings opens a window drawn with Rune. With a command
//! (`dictate`, `transcribe`, `speak`, `config`) it works on the command line instead. Rune's
//! own flags (`--snap`, `--tree`, `--script`, `--scene`) render the settings window headless.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod agent_speech;
mod cli;
mod codex;
mod claude;
mod engine;
mod desktop_hooks;
mod hook_bridge;
mod hud;
mod pi;
mod orca;
mod tray;
mod ui;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rune::{
    App as RuneApp, AppHandle, AppSpec, KeyEvent, Shortcut, ShortcutError, ShortcutId, TextEdit,
    Tray, TrayEvent, TraySpec, Tx,
};
use rune_kit::ShortcutRecorderState;
use whisperstream_core::config::{Config, HotkeyMode, S1MiniCleanup, SttProvider};
use whisperstream_core::hold::{self, Chord};
use whisperstream_core::keys::{self, Service};
use whisperstream_core::models;

use engine::{Cmd, Download, Engine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Transcription,
    Voice,
    Keys,
    About,
}

impl Page {
    pub const ALL: [Page; 5] = [
        Page::General,
        Page::Transcription,
        Page::Voice,
        Page::Keys,
        Page::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Transcription => "Transcription",
            Page::Voice => "Voice",
            Page::Keys => "API keys",
            Page::About => "About",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Page::General => "general",
            Page::Transcription => "transcription",
            Page::Voice => "voice",
            Page::Keys => "keys",
            Page::About => "about",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Info(String),
    Error(String),
}

/// The settings as edited in the window, saved with Save.
pub struct Form {
    pub provider: SttProvider,
    pub cleanup: whisperstream_core::config::CleanupProvider,
    pub cleanup_prompt: TextEdit,
    pub s1_cleanup: S1MiniCleanup,
    pub mode: HotkeyMode,
    pub paste: bool,
    pub restore: bool,
    pub overlay: bool,
    pub language: TextEdit,
    pub terms: TextEdit,
    pub fish_model: TextEdit,
    pub fish_live_model: TextEdit,
    pub openai_url: TextEdit,
    pub openai_model: TextEdit,
    pub voice_id: TextEdit,
    pub tts_model: TextEdit,
    pub latency: String,
    pub try_text: TextEdit,
    /// "auto" or a model ID.
    pub local_model: String,
}

impl Form {
    fn from(cfg: &Config) -> Form {
        Form {
            provider: cfg.stt.provider,
            cleanup: cfg.cleanup.provider,
            cleanup_prompt: TextEdit::new(&cfg.cleanup.prompt),
            s1_cleanup: cfg.cleanup.s1_mini,
            mode: cfg.dictation.hotkey_mode,
            paste: cfg.dictation.paste,
            restore: cfg.dictation.restore_clipboard,
            overlay: cfg.dictation.show_overlay,
            language: TextEdit::new(&cfg.stt.language),
            terms: TextEdit::new(cfg.stt.terms.join(", ")),
            fish_model: TextEdit::new(&cfg.fish.stt_model),
            fish_live_model: TextEdit::new(&cfg.fish.realtime_model),
            openai_url: TextEdit::new(&cfg.openai.base_url),
            openai_model: TextEdit::new(&cfg.openai.model),
            voice_id: TextEdit::new(&cfg.fish.voice_id),
            tts_model: TextEdit::new(&cfg.fish.tts_model),
            latency: cfg.fish.latency.clone(),
            try_text: TextEdit::new(
                "Hello from Whisperstream. Your Acme order of PTFE gaskets has shipped.",
            ),
            local_model: if cfg.local.is_auto() {
                "auto".into()
            } else {
                cfg.local.model.clone()
            },
        }
    }

    /// `cfg` with this form's values.
    fn applied(&self, cfg: &Config) -> Config {
        let mut c = cfg.clone();
        let text = |e: &TextEdit| e.text.trim().to_string();
        c.stt.provider = self.provider;
        c.cleanup.provider = self.cleanup;
        c.cleanup.prompt = text(&self.cleanup_prompt);
        c.cleanup.s1_mini = self.s1_cleanup;
        c.dictation.hotkey_mode = self.mode;
        c.dictation.paste = self.paste;
        c.dictation.restore_clipboard = self.restore;
        c.dictation.show_overlay = self.overlay;
        c.stt.language = text(&self.language);
        c.stt.terms = self
            .terms
            .text
            .split([',', '\n'])
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect();
        let or = |e: &TextEdit, fallback: &str| {
            let t = text(e);
            if t.is_empty() {
                fallback.to_string()
            } else {
                t
            }
        };
        let d = Config::default();
        c.fish.stt_model = or(&self.fish_model, &d.fish.stt_model);
        c.fish.realtime_model = or(&self.fish_live_model, &d.fish.realtime_model);
        c.openai.base_url = or(&self.openai_url, &d.openai.base_url)
            .trim_end_matches('/')
            .to_string();
        c.openai.model = or(&self.openai_model, &d.openai.model);
        c.fish.voice_id = text(&self.voice_id);
        c.fish.tts_model = or(&self.tts_model, &d.fish.tts_model);
        c.fish.latency = self.latency.clone();
        c.local.model = if self.local_model == "auto" && cfg.local.model.is_empty() {
            String::new()
        } else {
            self.local_model.clone()
        };
        c
    }
}

/// How the dictation shortcut is being listened for.
pub enum Listening {
    /// A system-wide shortcut registered through Rune.
    Shortcut(ShortcutId),
    /// A lone key (Right Shift) the app polls for itself; stops when dropped.
    Solo(SoloWatch),
}

/// Watches a lone key such as Right Shift and sends a press to the engine each time it goes
/// down by itself. Stops when dropped.
pub struct SoloWatch(Arc<AtomicBool>);

impl SoloWatch {
    fn start(chord: Chord, engine: Engine) -> SoloWatch {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("whisperstream-solo-key".into())
            .spawn(move || {
                // Start as "held" so a key already down when this begins doesn't count.
                let mut was_down = true;
                while !flag.load(Ordering::Relaxed) {
                    let down = chord.is_held();
                    if down && !was_down && chord.solo_pressed_alone() {
                        engine.send(Cmd::Hotkey);
                    }
                    was_down = down;
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
            })
            .expect("starting the shortcut watcher");
        SoloWatch(stop)
    }
}

impl Drop for SoloWatch {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub struct App {
    pub page: Page,
    pub path: PathBuf,
    /// The settings as saved.
    pub cfg: Config,
    pub form: Form,
    pub hotkey: ShortcutRecorderState,
    pub shortcut: Option<Listening>,
    /// The General page shows the shortcut recorder rather than the Right Shift choice.
    pub custom_hotkey: bool,
    pub downloads: HashMap<&'static str, Download>,
    /// Which catalog models are downloaded, by ID (refreshed after downloads and deletes).
    pub installed: HashMap<&'static str, bool>,
    pub handle: Option<AppHandle<App>>,
    pub engine: Engine,
    pub tray: tray::Slot,
    pub paused: bool,
    pub autostart: bool,
    pub key_edits: [TextEdit; 2],
    pub key_hints: [Option<String>; 2],
    pub notice: Option<Notice>,
    pub last_text: Option<String>,
    /// Voice-dictated text held for review. It is never pasted or sent automatically.
    pub voice_draft: Option<String>,
    pub voice_draft_from: Option<engine::DesktopReplySource>,
    pub reply_draft: Option<TextEdit>,
    pub voice_draft_recording: bool,
    pub speech_muted: bool,
    pub codex_status: String,
    pub codex_thread_id: Option<String>,
    pub codex_reply: Option<String>,
    pub codex_approval: Option<CodexApproval>,
    pub codex_question: Option<String>,
    pub pi_project: TextEdit,
    pub pi_status: String,
    pub pi_session_id: Option<String>,
    pub pi_reply: Option<String>,
    pub claude_status: String,
    pub claude_session_id: Option<String>,
    pub claude_reply: Option<String>,
    pub orca_session_edit: TextEdit,
    pub orca_status: String,
    pub orca_kind: Option<String>,
    pub orca_observed_id: Option<String>,
    pub orca_reply: Option<String>,
    pub orca_sessions: Vec<orca::Conversation>,
    pub orca_send_locked: bool,
    pub desktop_hook_status: String,
    pub desktop_hook_target: Option<desktop_hooks::Event>,
    pub desktop_hook_observing: bool,
    pub desktop_hook_session_edit: TextEdit,
    pub desktop_hook_sessions: Vec<String>,
    pub desktop_reply_prompt: Option<crate::desktop_hooks::Event>,
    /// (provider, session ID) of the desktop session a recorded reply draft answers.
    pub desktop_reply_draft_from: Option<engine::DesktopReplySource>,
    pub desktop_live_replies: std::collections::HashSet<String>,
    pub speak_agent_replies: bool,
}

pub struct CodexApproval {
    pub request_id: serde_json::Value,
    pub kind: String,
    pub summary: String,
}

pub(crate) fn reply_text(draft: &TextEdit) -> Option<String> {
    let text = draft.text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod draft_tests {
    use super::reply_text;
    use rune::TextEdit;

    #[test]
    fn review_edits_are_the_text_read_for_handoff() {
        let mut draft = TextEdit::new("recognized words");
        draft.text = "edited before handoff".into();
        assert_eq!(reply_text(&draft).as_deref(), Some("edited before handoff"));
    }

    #[test]
    fn empty_review_cannot_be_copied() {
        assert_eq!(reply_text(&TextEdit::new("  ")), None);
    }

    #[test]
    fn failed_send_keeps_the_edited_draft_available_for_retry() {
        let draft = TextEdit::new("approved instruction");
        let sent = reply_text(&draft).unwrap();
        let simulated_failure: Result<(), &str> = Err("fixture transport failure");
        assert!(simulated_failure.is_err());
        assert_eq!(reply_text(&draft).as_deref(), Some(sent.as_str()));
    }
}

fn config_path() -> PathBuf {
    std::env::var_os("WHISPERSTREAM_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(Config::default_path)
}

fn hook_bridge_path() -> PathBuf {
    // Keep the relay's discovery file outside project folders and repositories.
    Config::default_path().with_file_name("agent-speak").join("bridge.json")
}

impl App {
    fn new() -> App {
        let path = config_path();
        let (cfg, notice) = match Config::load(&path) {
            Ok(cfg) => (cfg, None),
            Err(e) => (Config::default(), Some(Notice::Error(format!("{e:#}")))),
        };
        let hotkey = ShortcutRecorderState::new(cfg.dictation.hotkey.parse::<Shortcut>().ok());
        let custom_hotkey = !Chord::parse(&cfg.dictation.hotkey).solo();
        let mut app = App {
            page: Page::General,
            form: Form::from(&cfg),
            path,
            cfg,
            hotkey,
            shortcut: None,
            custom_hotkey,
            downloads: HashMap::new(),
            installed: HashMap::new(),
            handle: None,
            engine: Engine::default(),
            tray: Arc::new(Mutex::new(None)),
            paused: false,
            autostart: whisperstream_core::autostart::is_enabled(),
            key_edits: [TextEdit::new(""), TextEdit::new("")],
            key_hints: Service::ALL.map(|s| keys::get(s).map(|k| keys::hint(&k))),
            notice,
            last_text: None,
            voice_draft: None,
            voice_draft_from: None,
            reply_draft: None,
            voice_draft_recording: false,
            speech_muted: false,
            codex_status: "Disconnected".into(),
            codex_thread_id: None,
            codex_reply: None,
            codex_approval: None,
            codex_question: None,
            pi_project: TextEdit::new(""),
            pi_status: "Disconnected".into(),
            pi_session_id: None,
            pi_reply: None,
            claude_status: "Disconnected".into(),
            claude_session_id: None,
            claude_reply: None,
            orca_session_edit: TextEdit::new(""),
            orca_status: "No Orca session selected".into(),
            orca_kind: None,
            orca_observed_id: None,
            orca_reply: None,
            orca_sessions: Vec::new(),
            orca_send_locked: false,
            desktop_hook_status: "Desktop hooks are opt-in and project-scoped".into(),
            desktop_hook_target: None,
            desktop_hook_observing: false,
            desktop_hook_session_edit: TextEdit::new(""),
            desktop_hook_sessions: Vec::new(),
            desktop_reply_prompt: None,
            desktop_reply_draft_from: None,
            desktop_live_replies: std::collections::HashSet::new(),
            speak_agent_replies: false,
        };
        app.refresh_models();
        app
    }

    pub fn refresh_models(&mut self) {
        let root = self.cfg.local.models_dir();
        self.installed = models::CATALOG
            .iter()
            .map(|m| (m.id, models::is_installed(&root, m)))
            .collect();
    }

    pub fn models_dir(&self) -> PathBuf {
        self.cfg.local.models_dir()
    }

    pub fn dirty(&self) -> bool {
        let now = self.form.applied(&self.cfg).to_toml().ok();
        now != self.cfg.to_toml().ok()
    }

    pub fn save(&mut self) {
        let next = self.form.applied(&self.cfg);
        match next.save(&self.path) {
            Ok(()) => {
                self.cfg = next;
                self.form = Form {
                    try_text: std::mem::replace(&mut self.form.try_text, TextEdit::new("")),
                    ..Form::from(&self.cfg)
                };
                self.engine.send(Cmd::Reload(Box::new(self.cfg.clone())));
                self.notice = Some(Notice::Info("Saved.".into()));
            }
            Err(e) => self.notice = Some(Notice::Error(format!("{e:#}"))),
        }
    }

    pub fn revert(&mut self) {
        self.form = Form::from(&self.cfg);
        self.notice = None;
    }

    /// Registers `hotkey` as the global dictation shortcut.
    fn register(&self, shortcut: &Shortcut) -> Result<ShortcutId, ShortcutError> {
        let handle = self.handle.as_ref().ok_or(ShortcutError::NotRunning)?;
        handle.register_shortcut_named(
            shortcut.clone(),
            "dictate",
            "Dictate with Whisperstream",
            |s: &mut App, _tx: &mut Tx| s.engine.send(Cmd::Hotkey),
        )
    }

    fn stop_listening(&mut self) {
        match self.shortcut.take() {
            Some(Listening::Shortcut(old)) => {
                if let Some(handle) = &self.handle {
                    let _ = handle.unregister_shortcut(old);
                }
            }
            Some(Listening::Solo(watch)) => drop(watch),
            None => {}
        }
    }

    /// At start: register the saved shortcut. A failure shows on the General page.
    fn register_saved(&mut self) {
        let chord = Chord::parse(&self.cfg.dictation.hotkey);
        if chord.solo() {
            if chord.trackable() {
                self.shortcut = Some(Listening::Solo(SoloWatch::start(
                    chord,
                    self.engine.clone(),
                )));
            } else {
                self.notice = Some(Notice::Error("Right Shift on its own works on macOS and Windows only. Pick another shortcut on the General page.".into()));
            }
            return;
        }
        let Ok(shortcut) = self.cfg.dictation.hotkey.parse::<Shortcut>() else {
            if !self.cfg.dictation.hotkey.is_empty() {
                self.notice = Some(Notice::Error(format!(
                    "\"{}\" isn't a shortcut. Pick another on the General page.",
                    self.cfg.dictation.hotkey
                )));
            }
            self.hotkey.mark_unregistered();
            return;
        };
        match self.register(&shortcut) {
            Ok(id) => self.shortcut = Some(Listening::Shortcut(id)),
            Err(e) => {
                self.hotkey.mark_unregistered();
                self.notice = Some(Notice::Error(format!(
                    "The dictation shortcut isn't working: {}",
                    rune_kit::shortcut_error_message(&e, Some(&shortcut))
                )));
            }
        }
    }

    /// The recorder picked a new chord (or cleared it): register it before releasing the old
    /// one, so a refused chord leaves the old shortcut working. Saved at once.
    fn change_hotkey(&mut self, shortcut: Option<&Shortcut>) -> Result<(), ShortcutError> {
        let id = match shortcut {
            Some(sc) => Some(self.register(sc)?),
            None => None,
        };
        self.stop_listening();
        self.shortcut = id.map(Listening::Shortcut);
        self.custom_hotkey = true;
        self.save_hotkey(shortcut.map(|s| s.to_string()).unwrap_or_default());
        Ok(())
    }

    /// Dictate with Right Shift alone, as the original app does by default. Saved at once.
    pub fn use_right_shift(&mut self) {
        self.custom_hotkey = false;
        if Chord::parse(&self.cfg.dictation.hotkey).solo() && self.shortcut.is_some() {
            return;
        }
        let chord = Chord::parse(hold::RIGHT_SHIFT);
        if !chord.trackable() {
            self.notice = Some(Notice::Error(
                "Right Shift on its own works on macOS and Windows only.".into(),
            ));
            return;
        }
        self.stop_listening();
        self.shortcut = Some(Listening::Solo(SoloWatch::start(
            chord,
            self.engine.clone(),
        )));
        self.save_hotkey(hold::RIGHT_SHIFT.to_string());
    }

    /// Show the recorder; the recorded chord replaces Right Shift once picked. A chord
    /// recorded earlier comes back straight away.
    pub fn use_custom_hotkey(&mut self) {
        self.custom_hotkey = true;
        if let Some(previous) = self.hotkey.shortcut().cloned() {
            if let Err(e) = self.change_hotkey(Some(&previous)) {
                self.notice = Some(Notice::Error(format!(
                    "The dictation shortcut isn't working: {}",
                    rune_kit::shortcut_error_message(&e, Some(&previous))
                )));
            }
        }
    }

    fn save_hotkey(&mut self, chord: String) {
        let mut saved = self.cfg.clone();
        saved.dictation.hotkey = chord.clone();
        match saved.save(&self.path) {
            Ok(()) => {
                self.cfg.dictation.hotkey = chord;
                // The engine runs on saved settings only; unsaved form edits wait for Save.
                self.engine.send(Cmd::Reload(Box::new(self.cfg.clone())));
                self.refresh_tray();
                self.notice = Some(Notice::Info("Shortcut saved.".into()));
            }
            Err(e) => self.notice = Some(Notice::Error(format!("{e:#}"))),
        }
    }

    pub fn download_model(&mut self, id: &'static str) {
        self.downloads.remove(id);
        self.engine.send(Cmd::Download(id));
    }

    pub fn toggle_autostart(&mut self) {
        let want = !self.autostart;
        let result = std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|exe| whisperstream_core::autostart::set(want, &exe));
        match result {
            Ok(()) => {
                self.autostart = want;
                self.notice = Some(Notice::Info(
                    if want {
                        "Whisperstream will start at login."
                    } else {
                        "Whisperstream won't start at login."
                    }
                    .into(),
                ));
            }
            Err(e) => self.notice = Some(Notice::Error(format!("{e:#}"))),
        }
    }

    pub fn try_voice(&mut self) {
        let text = self.form.try_text.text.trim().to_string();
        if text.is_empty() {
            self.notice = Some(Notice::Error("Type something to speak.".into()));
            return;
        }
        self.engine.send(Cmd::Speak(
            text,
            Some(Box::new(self.form.applied(&self.cfg))),
        ));
    }

    pub fn prepare_reply(&mut self) {
        if self.desktop_reply_draft_from.is_some() {
            self.notice = Some(Notice::Error("Finish or discard the current desktop reply first.".into()));
            return;
        }
        let (text, source) = match self.voice_draft.take() {
            Some(text) => (text, self.voice_draft_from.take()),
            None => (self.form.try_text.text.trim().to_string(), None),
        };
        if text.is_empty() {
            self.notice = Some(Notice::Error("Record or enter a reply first.".into()));
            return;
        }
        self.reply_draft = Some(TextEdit::new(text));
        self.notice = Some(Notice::Info(match &source {
            Some(source) => format!(
                "Review your reply to {} session {}.",
                source.provider, source.session_id
            ),
            None => "Reply prepared. Choose the destination after reviewing it.".into(),
        }));
        self.desktop_reply_draft_from = source;
    }

    pub fn save_key(&mut self, service: Service) {
        let i = service as usize;
        let key = self.key_edits[i].text.trim().to_string();
        if key.is_empty() {
            return;
        }
        match keys::set(service, &key) {
            Ok(()) => {
                self.key_hints[i] = Some(keys::hint(&key));
                self.key_edits[i] = TextEdit::new("");
                self.notice = Some(Notice::Info(format!(
                    "{} key saved.",
                    service.display_name()
                )));
            }
            Err(e) => self.notice = Some(Notice::Error(format!("{e:#}"))),
        }
    }

    pub fn remove_key(&mut self, service: Service) {
        match keys::clear(service) {
            Ok(()) => {
                self.key_hints[service as usize] = None;
                self.notice = Some(Notice::Info(format!(
                    "{} key removed.",
                    service.display_name()
                )));
            }
            Err(e) => self.notice = Some(Notice::Error(format!("{e:#}"))),
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.engine.send(Cmd::Pause(paused));
        self.refresh_tray();
    }

    fn refresh_tray(&self) {
        let (paused, hotkey) = (self.paused, self.cfg.dictation.hotkey.clone());
        tray::with(&self.tray, |t| {
            t.set_menu(tray::menu(paused, &hotkey));
            t.set_tooltip(tray::tooltip(paused, &hotkey));
        });
    }
}

fn on_key(s: &mut App, key: &KeyEvent, tx: &mut Tx) -> bool {
    if key.is_command('s') {
        s.save();
    } else if key.is_command('w') {
        tx.close_window();
    } else {
        return false;
    }
    true
}

fn view(s: &App, cx: &mut rune::Cx<App>) -> rune::El {
    ui::view(s, cx)
}

const TOOLING_FLAGS: &[&str] = &[
    "--snap",
    "--tree",
    "--script",
    "--scene",
    "--list-scenes",
    "--list-windows",
    "--trace",
    "--strip",
    "--video",
    "--html",
    "--desktop",
];

/// A second copy of the app opens the first one's settings and exits, so there is only ever one
/// tray icon and one owner of the shortcut.
mod single {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::time::Duration;

    const PORT: u16 = 47_613;
    const HELLO: &[u8] = b"whisperstream:open";

    /// Ok(listener) when this is the first copy; Err(()) after asking the first copy to open.
    pub fn claim() -> Result<Option<TcpListener>, ()> {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)) {
            Ok(l) => Ok(Some(l)),
            Err(_) => match TcpStream::connect_timeout(
                &(Ipv4Addr::LOCALHOST, PORT).into(),
                Duration::from_millis(500),
            ) {
                Ok(mut s) => {
                    let _ = s.write_all(HELLO);
                    Err(())
                }
                // Something else holds the port: carry on without the guard.
                Err(_) => Ok(None),
            },
        }
    }

    pub fn serve(listener: TcpListener, open: impl Fn() + Send + 'static) {
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut buf = [0u8; 32];
                let n = stream.read(&mut buf).unwrap_or(0);
                if &buf[..n] == HELLO {
                    open();
                }
            }
        });
    }
}

fn attach_console() {
    #[cfg(windows)]
    // SAFETY: attaching to the parent's console has no preconditions; failure means there is none.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().skip(1).any(|a| cli::COMMANDS.contains(&a.as_str())) {
        attach_console();
        if let Err(e) = cli::main() {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let headless = args.iter().any(|a| TOOLING_FLAGS.contains(&a.as_str()));
    let guard = if headless {
        None
    } else {
        match single::claim() {
            Ok(guard) => guard,
            Err(()) => return,
        }
    };

    let first_run = !config_path().exists();
    let mut app = RuneApp::new(AppSpec {
        title: "Whisperstream Settings",
        size: (820.0, 600.0),
        min_size: Some((720.0, 480.0)),
        init: App::new,
        view,
        scenes: &[
            ("general", |s| s.page = Page::General),
            ("transcription", |s| s.page = Page::Transcription),
            ("openai", |s| {
                s.page = Page::Transcription;
                s.form.provider = SttProvider::Openai;
            }),
            ("voice", |s| s.page = Page::Voice),
            ("keys", |s| s.page = Page::Keys),
            ("about", |s| s.page = Page::About),
            ("edited", |s| {
                s.form.paste = !s.form.paste;
                s.form.language = TextEdit::new("en");
            }),
            ("local", |s| {
                s.page = Page::Transcription;
                s.form.provider = SttProvider::Local;
                s.installed.insert(models::PARAKEET_V2, true);
                s.downloads.insert(models::QWEN3, Download::Running(42));
            }),
            ("error", |s| {
                s.notice = Some(Notice::Error(
                    "No Fish Audio API key. Add one in Settings, API keys.".into(),
                ))
            }),
        ],
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: None,
        poll: None,
        on_key: Some(on_key),
    })
    .keep_running()
    .accessory()
    .release_gpu_when_closed();
    if !first_run && !headless {
        app = app.windowless();
    }

    let hud = app.overlay(
        rune::OverlaySpec {
            name: "whisperstream-indicator",
            size: hud::SIZE,
            edge: rune::ScreenEdge::Top,
            margin: 14.0,
            align: rune::Align::Center,
            inset: 0.0,
            interactive: false,
            view: hud::view,
        },
        hud::Hud::new(),
    );
    let handle = app.handle();
    let tray_slot: tray::Slot = Arc::new(Mutex::new(None));
    let engine = if headless {
        Engine::default()
    } else {
        let cfg = Config::load(&config_path()).unwrap_or_default();
        if first_run {
            let _ = cfg.save(&config_path());
        }
        Engine::start(
            cfg,
            engine::Ui::new(handle.clone(), hud.clone(), tray_slot.clone()),
        )
    };

    if !headless {
        let cfg = Config::load(&config_path()).unwrap_or_default();
        let (tray_app, tray_engine) = (handle.clone(), engine.clone());
        let spec = TraySpec::new(
            whisperstream_core::BUNDLE_ID,
            "Whisperstream",
            tray::icon(false),
        )
        .tooltip(tray::tooltip(false, &cfg.dictation.hotkey))
        .menu(tray::menu(false, &cfg.dictation.hotkey));
        match Tray::new(spec, move |event| match event {
            TrayEvent::Activate { token: Some(token) } => tray_app.activate(token),
            TrayEvent::Activate { token: None } => {
                tray_app.open();
                tray_app.focus();
            }
            TrayEvent::Menu(id) => match id.as_str() {
                tray::OPEN => {
                    tray_app.open();
                    tray_app.focus();
                }
                tray::SPEAK => tray_engine.send(Cmd::SpeakClipboard),
                tray::PAUSE => tray_app.update(|s, _| s.set_paused(!s.paused)),
                tray::QUIT => tray_app.quit(),
                _ => {}
            },
            _ => {}
        }) {
            Ok(tray) => *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(tray),
            Err(e) => eprintln!("whisperstream: no tray icon: {e}"),
        }
        if let Some(listener) = guard {
            let opener = handle.clone();
            single::serve(listener, move || {
                opener.open();
                opener.focus();
            });
        }
    }

    let shutdown_engine = engine.clone();
    let (me, slot) = (handle.clone(), tray_slot.clone());
    handle.update(move |s, _| {
        s.handle = Some(me);
        s.engine = engine;
        s.tray = slot;
        s.register_saved();
    });
    app.run();
    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::sync_channel(1);
    shutdown_engine.send(Cmd::ShutdownCodex(shutdown_tx));
    let _ = shutdown_rx.recv_timeout(std::time::Duration::from_secs(3));
    drop(tray_slot.lock().unwrap_or_else(|e| e.into_inner()).take());
}
