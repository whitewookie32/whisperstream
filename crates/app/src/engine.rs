//! The engine runs on its own thread with a small Tokio runtime: it records, streams audio to
//! the speech service, pastes the result and speaks text. The window and the shortcut send it
//! commands; it reports back through the indicator, the tray icon and the app state. The UI
//! thread never waits on it.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use rune::{AppHandle, OverlayHandle};
use tokio::sync::{mpsc, oneshot};
use whisperstream_core::audio::{Player, Recorder};
use whisperstream_core::config::{Config, HotkeyMode};
use whisperstream_core::dictation::{self, Event};
use whisperstream_core::hold::Chord;
use whisperstream_core::{paste, tts};

use crate::App;
use crate::hud::{Hud, Phase};
use crate::tray;

pub enum Cmd {
    /// The dictation shortcut was pressed.
    Hotkey,
    /// The held shortcut was released (hold-to-talk).
    Release,
    /// A dictation finished delivering its text.
    Finished,
    Reload(Box<Config>),
    Pause(bool),
    /// Speak text, with these settings when given (the voice page tries unsaved ones).
    Speak(String, Option<Box<Config>>),
    SpeakClipboard,
}

/// The sending side, kept in the app state. Sends never block; with no engine (headless runs)
/// they do nothing.
#[derive(Clone, Default)]
pub struct Engine {
    tx: Option<mpsc::UnboundedSender<Cmd>>,
}

impl Engine {
    pub fn send(&self, cmd: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    pub fn start(cfg: Config, ui: Ui) -> Engine {
        let (tx, rx) = mpsc::unbounded_channel();
        let me = tx.clone();
        std::thread::Builder::new()
            .name("whisperstream-engine".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("whisperstream-io")
                    .enable_all()
                    .build()
                    .expect("starting the engine runtime");
                rt.block_on(run(cfg, rx, me, ui));
            })
            .expect("starting the engine thread");
        Engine { tx: Some(tx) }
    }
}

/// Where the engine shows what it's doing.
#[derive(Clone)]
pub struct Ui {
    pub app: AppHandle<App>,
    pub hud: OverlayHandle<Hud>,
    pub tray: tray::Slot,
    /// Bumped on every new indicator state, so a delayed hide doesn't hide a newer one.
    generation: Arc<AtomicU64>,
    shown: Arc<AtomicBool>,
}

impl Ui {
    pub fn new(app: AppHandle<App>, hud: OverlayHandle<Hud>, tray: tray::Slot) -> Ui {
        Ui { app, hud, tray, generation: Arc::default(), shown: Arc::default() }
    }

    fn set(&self, phase: Phase, show: bool) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let fresh = matches!(phase, Phase::Recording { .. });
        self.hud.update(move |h, _| {
            if fresh {
                h.seconds = 0;
                h.committed.clear();
                h.draft.clear();
            }
            h.phase = phase;
        });
        if show && !self.shown.swap(true, Ordering::SeqCst) {
            self.hud.show();
        }
        generation
    }

    /// Hide the indicator after `after`, unless something newer is showing by then.
    fn hide_later(&self, generation: u64, after: Duration) {
        let ui = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            if ui.generation.load(Ordering::SeqCst) == generation {
                ui.hide();
            }
        });
    }

    fn hide(&self) {
        if self.shown.swap(false, Ordering::SeqCst) {
            self.hud.hide();
        }
        self.hud.update(|h, _| h.phase = Phase::Idle);
    }

    fn recording_icon(&self, on: bool) {
        tray::with(&self.tray, |t| {
            let _ = t.set_icon(tray::icon(on));
        });
    }

    /// An error: on the indicator for a few seconds, and in the settings window's status line.
    fn error(&self, message: String, overlay: bool) {
        let short = message.lines().next().unwrap_or_default().to_string();
        if overlay {
            let generation = self.set(Phase::Error(short.clone()), true);
            self.hide_later(generation, Duration::from_secs(5));
        }
        self.app.update(move |s, _| s.notice = Some(crate::Notice::Error(short)));
    }
}

enum Mode {
    Idle,
    Recording { stop: oneshot::Sender<()>, watching: Arc<AtomicBool>, ticker: tokio::task::JoinHandle<()> },
    /// Transcribing or pasting; another press waits until this one is done.
    Busy,
}

async fn run(mut cfg: Config, mut rx: mpsc::UnboundedReceiver<Cmd>, me: mpsc::UnboundedSender<Cmd>, ui: Ui) {
    let mut mode = Mode::Idle;
    let mut paused = false;
    while let Some(cmd) = rx.recv().await {
        match cmd {
            Cmd::Hotkey => {
                mode = match mode {
                    Mode::Idle if paused => Mode::Idle,
                    Mode::Idle => start(&cfg, &me, &ui),
                    recording @ Mode::Recording { .. } => stop(recording, &ui),
                    Mode::Busy => Mode::Busy,
                }
            }
            Cmd::Release => {
                if matches!(mode, Mode::Recording { .. }) {
                    mode = stop(mode, &ui);
                }
            }
            Cmd::Finished => {
                if matches!(mode, Mode::Busy) {
                    mode = Mode::Idle;
                }
            }
            Cmd::Reload(next) => cfg = *next,
            Cmd::Pause(on) => paused = on,
            Cmd::Speak(text, with) => speak(with.as_deref().unwrap_or(&cfg), text, &ui),
            Cmd::SpeakClipboard => {
                let text = tokio::task::spawn_blocking(|| arboard::Clipboard::new().and_then(|mut c| c.get_text())).await;
                match text {
                    Ok(Ok(text)) if !text.trim().is_empty() => speak(&cfg, text, &ui),
                    _ => ui.error("There's no text on the clipboard to speak.".into(), true),
                }
            }
        }
    }
}

fn start(cfg: &Config, me: &mpsc::UnboundedSender<Cmd>, ui: &Ui) -> Mode {
    let (mut recorder, audio) = match Recorder::start() {
        Ok(r) => r,
        Err(e) => {
            ui.error(format!("{e:#}"), true);
            return Mode::Idle;
        }
    };
    let chord = Chord::parse(&cfg.dictation.hotkey);
    let hold = cfg.dictation.hotkey_mode == HotkeyMode::Hold && chord.trackable();
    let hint = match (cfg.dictation.hotkey_mode, hold) {
        (HotkeyMode::Hold, true) => Some("Release to finish".to_string()),
        _ => Some(format!("Press {} again to finish", tray::pretty_chord(&cfg.dictation.hotkey))),
    };
    ui.set(Phase::Recording { hint }, cfg.dictation.show_overlay);
    ui.recording_icon(true);

    // Hold-to-talk: shortcuts report presses only, so watch for the release.
    let watching = Arc::new(AtomicBool::new(hold));
    if hold {
        let watching = watching.clone();
        let me = me.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            while watching.load(Ordering::Relaxed) && chord.is_held() {
                std::thread::sleep(Duration::from_millis(25));
            }
            if watching.load(Ordering::Relaxed) {
                let _ = me.send(Cmd::Release);
            }
        });
    }

    let hud = ui.hud.clone();
    let ticker = tokio::spawn(async move {
        let began = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        loop {
            tick.tick().await;
            let seconds = began.elapsed().as_secs();
            hud.update_if(move |h, _| {
                let changed = h.seconds != seconds;
                h.seconds = seconds;
                changed
            });
        }
    });

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let rate = recorder.sample_rate;
    let cfg = cfg.clone();
    let me = me.clone();
    let ui = ui.clone();
    tokio::spawn(async move {
        let hud = ui.hud.clone();
        let on_event = move |event: Event| {
            hud.update(move |h, _| match event {
                Event::Draft(text) => h.draft = text,
                Event::Committed(text) => {
                    if !h.committed.is_empty() && !text.is_empty() {
                        h.committed.push(' ');
                    }
                    h.committed.push_str(&text);
                    h.draft.clear();
                }
            })
        };
        let stopped = async move {
            let _ = stop_rx.await;
            recorder.stop();
        };
        let result = dictation::run(&cfg, rate, audio, stopped, on_event).await;
        deliver(&cfg, result, &ui).await;
        let _ = me.send(Cmd::Finished);
    });
    Mode::Recording { stop: stop_tx, watching, ticker }
}

fn stop(mode: Mode, ui: &Ui) -> Mode {
    if let Mode::Recording { stop, watching, ticker } = mode {
        watching.store(false, Ordering::Relaxed);
        ticker.abort();
        let _ = stop.send(());
        ui.recording_icon(false);
        ui.hud.update(|h, _| {
            if matches!(h.phase, Phase::Recording { .. }) {
                h.phase = Phase::Transcribing;
            }
        });
    }
    Mode::Busy
}

async fn deliver(cfg: &Config, result: anyhow::Result<String>, ui: &Ui) {
    let show = cfg.dictation.show_overlay;
    let text = match result {
        Ok(text) => text.trim().to_string(),
        Err(e) => return ui.error(format!("Dictation failed: {e:#}"), true),
    };
    if text.is_empty() {
        let generation = ui.set(Phase::Done("No speech heard".into()), show);
        ui.hide_later(generation, Duration::from_millis(1500));
        return;
    }
    let (do_paste, restore) = (cfg.dictation.paste, cfg.dictation.restore_clipboard);
    let delivered = {
        let text = text.clone();
        tokio::task::spawn_blocking(move || if do_paste { paste::paste(&text, restore) } else { paste::copy(&text) }).await
    };
    match delivered {
        Ok(Ok(())) => {
            let generation = ui.set(Phase::Done(if do_paste { "Pasted".into() } else { "Copied".into() }), show);
            ui.hide_later(generation, Duration::from_millis(1200));
            ui.app.update(move |s, _| s.last_text = Some(text));
        }
        Ok(Err(e)) => ui.error(format!("{e:#}"), true),
        Err(e) => ui.error(format!("{e}"), true),
    }
}

/// Speak on a thread of its own: audio output isn't `Send` on every platform.
fn speak(cfg: &Config, text: String, ui: &Ui) {
    let cfg = cfg.clone();
    let ui = ui.clone();
    let generation = ui.set(Phase::Speaking, cfg.dictation.show_overlay);
    let handle = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let result = (|| -> anyhow::Result<()> {
            let player = Player::new(cfg.fish.tts_sample_rate)?;
            let http = reqwest::Client::new();
            handle.block_on(tts::fish::synthesize(&http, &cfg.fish, text.trim(), |s| player.push(s)))?;
            player.wait();
            Ok(())
        })();
        let _enter = handle.enter();
        match result {
            Ok(()) => ui.hide_later(generation, Duration::from_millis(0)),
            Err(e) => ui.error(format!("Speaking failed: {e:#}"), true),
        }
    });
}
