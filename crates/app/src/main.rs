//! Whisperstream: hold a shortcut, speak, and the text is pasted where your cursor is.
//!
//! With no arguments it runs in the menu bar (macOS) or notification area (Windows) with no
//! window and no GPU in use; Settings opens a window drawn with Rune. With a command
//! (`dictate`, `transcribe`, `speak`, `config`) it works on the command line instead. Rune's
//! own flags (`--snap`, `--tree`, `--script`, `--scene`) render the settings window headless.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod cli;
mod engine;
mod hud;
mod tray;
mod ui;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::{App as RuneApp, AppHandle, AppSpec, KeyEvent, Shortcut, ShortcutError, ShortcutId, TextEdit, Tray, TrayEvent, TraySpec, Tx};
use rune_kit::ShortcutRecorderState;
use whisperstream_core::config::{Config, HotkeyMode, SttProvider};
use whisperstream_core::keys::{self, Service};

use engine::{Cmd, Engine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Transcription,
    Voice,
    Keys,
    About,
}

impl Page {
    pub const ALL: [Page; 5] = [Page::General, Page::Transcription, Page::Voice, Page::Keys, Page::About];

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
}

impl Form {
    fn from(cfg: &Config) -> Form {
        Form {
            provider: cfg.stt.provider,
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
            try_text: TextEdit::new("Hello from Whisperstream. Your Acme order of PTFE gaskets has shipped."),
        }
    }

    /// `cfg` with this form's values.
    fn applied(&self, cfg: &Config) -> Config {
        let mut c = cfg.clone();
        let text = |e: &TextEdit| e.text.trim().to_string();
        c.stt.provider = self.provider;
        c.dictation.hotkey_mode = self.mode;
        c.dictation.paste = self.paste;
        c.dictation.restore_clipboard = self.restore;
        c.dictation.show_overlay = self.overlay;
        c.stt.language = text(&self.language);
        c.stt.terms = self.terms.text.split([',', '\n']).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect();
        let or = |e: &TextEdit, fallback: &str| {
            let t = text(e);
            if t.is_empty() { fallback.to_string() } else { t }
        };
        let d = Config::default();
        c.fish.stt_model = or(&self.fish_model, &d.fish.stt_model);
        c.fish.realtime_model = or(&self.fish_live_model, &d.fish.realtime_model);
        c.openai.base_url = or(&self.openai_url, &d.openai.base_url).trim_end_matches('/').to_string();
        c.openai.model = or(&self.openai_model, &d.openai.model);
        c.fish.voice_id = text(&self.voice_id);
        c.fish.tts_model = or(&self.tts_model, &d.fish.tts_model);
        c.fish.latency = self.latency.clone();
        c
    }
}

pub struct App {
    pub page: Page,
    pub path: PathBuf,
    /// The settings as saved.
    pub cfg: Config,
    pub form: Form,
    pub hotkey: ShortcutRecorderState,
    pub shortcut: Option<ShortcutId>,
    pub handle: Option<AppHandle<App>>,
    pub engine: Engine,
    pub tray: tray::Slot,
    pub paused: bool,
    pub autostart: bool,
    pub key_edits: [TextEdit; 2],
    pub key_hints: [Option<String>; 2],
    pub notice: Option<Notice>,
    pub last_text: Option<String>,
}

fn config_path() -> PathBuf {
    std::env::var_os("WHISPERSTREAM_CONFIG").map(PathBuf::from).unwrap_or_else(Config::default_path)
}

impl App {
    fn new() -> App {
        let path = config_path();
        let (cfg, notice) = match Config::load(&path) {
            Ok(cfg) => (cfg, None),
            Err(e) => (Config::default(), Some(Notice::Error(format!("{e:#}")))),
        };
        let hotkey = ShortcutRecorderState::new(cfg.dictation.hotkey.parse::<Shortcut>().ok());
        App {
            page: Page::General,
            form: Form::from(&cfg),
            path,
            cfg,
            hotkey,
            shortcut: None,
            handle: None,
            engine: Engine::default(),
            tray: Arc::new(Mutex::new(None)),
            paused: false,
            autostart: whisperstream_core::autostart::is_enabled(),
            key_edits: [TextEdit::new(""), TextEdit::new("")],
            key_hints: Service::ALL.map(|s| keys::get(s).map(|k| keys::hint(&k))),
            notice,
            last_text: None,
        }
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
                self.form = Form { try_text: std::mem::replace(&mut self.form.try_text, TextEdit::new("")), ..Form::from(&self.cfg) };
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
        handle.register_shortcut_named(shortcut.clone(), "dictate", "Dictate with Whisperstream", |s: &mut App, _tx: &mut Tx| {
            s.engine.send(Cmd::Hotkey)
        })
    }

    /// At start: register the saved shortcut. A failure shows on the General page.
    fn register_saved(&mut self) {
        let Ok(shortcut) = self.cfg.dictation.hotkey.parse::<Shortcut>() else {
            if !self.cfg.dictation.hotkey.is_empty() {
                self.notice = Some(Notice::Error(format!("\"{}\" isn't a shortcut. Pick another on the General page.", self.cfg.dictation.hotkey)));
            }
            self.hotkey.mark_unregistered();
            return;
        };
        match self.register(&shortcut) {
            Ok(id) => self.shortcut = Some(id),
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
        if let (Some(old), Some(handle)) = (self.shortcut.take(), &self.handle) {
            let _ = handle.unregister_shortcut(old);
        }
        self.shortcut = id;
        let chord = shortcut.map(|s| s.to_string()).unwrap_or_default();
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
        Ok(())
    }

    pub fn toggle_autostart(&mut self) {
        let want = !self.autostart;
        let result = std::env::current_exe().map_err(anyhow::Error::from).and_then(|exe| whisperstream_core::autostart::set(want, &exe));
        match result {
            Ok(()) => {
                self.autostart = want;
                self.notice = Some(Notice::Info(if want { "Whisperstream will start at login." } else { "Whisperstream won't start at login." }.into()));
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
        self.engine.send(Cmd::Speak(text, Some(Box::new(self.form.applied(&self.cfg)))));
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
                self.notice = Some(Notice::Info(format!("{} key saved.", service.display_name())));
            }
            Err(e) => self.notice = Some(Notice::Error(format!("{e:#}"))),
        }
    }

    pub fn remove_key(&mut self, service: Service) {
        match keys::clear(service) {
            Ok(()) => {
                self.key_hints[service as usize] = None;
                self.notice = Some(Notice::Info(format!("{} key removed.", service.display_name())));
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

const TOOLING_FLAGS: &[&str] =
    &["--snap", "--tree", "--script", "--scene", "--list-scenes", "--list-windows", "--trace", "--strip", "--video", "--html", "--desktop"];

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
            Err(_) => match TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, PORT).into(), Duration::from_millis(500)) {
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
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| cli::COMMANDS.contains(&a.as_str())) {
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
            ("error", |s| s.notice = Some(Notice::Error("No Fish Audio API key. Add one in Settings, API keys.".into()))),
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
        Engine::start(cfg, engine::Ui::new(handle.clone(), hud.clone(), tray_slot.clone()))
    };

    if !headless {
        let cfg = Config::load(&config_path()).unwrap_or_default();
        let (tray_app, tray_engine) = (handle.clone(), engine.clone());
        let spec = TraySpec::new(whisperstream_core::BUNDLE_ID, "Whisperstream", tray::icon(false))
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

    let (me, slot) = (handle.clone(), tray_slot.clone());
    handle.update(move |s, _| {
        s.handle = Some(me);
        s.engine = engine;
        s.tray = slot;
        s.register_saved();
    });
    app.run();
    drop(tray_slot.lock().unwrap_or_else(|e| e.into_inner()).take());
}
