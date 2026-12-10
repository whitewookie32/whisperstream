//! The engine runs on its own thread with a small Tokio runtime: it records, streams audio to
//! the speech service, pastes the result and speaks text. The window and the shortcut send it
//! commands; it reports back through the indicator, the tray icon and the app state. The UI
//! thread never waits on it.

use std::collections::{HashMap, HashSet, VecDeque};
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
use whisperstream_core::{models, paste, stt, tts};

use crate::App;
use crate::desktop_hooks::{ConversationTurns, Event as DesktopEvent};
use crate::hook_bridge::{Bridge, Request as HookRequest};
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
    StopSpeech,
    MuteSpeech(bool),
    SpeakAgentReplies(bool),
    ConnectCodex(String),
    DisconnectCodex,
    ShutdownCodex(std::sync::mpsc::SyncSender<()>),
    SendCodex(String),
    ResolveCodexApproval {
        request_id: serde_json::Value,
        decision: &'static str,
    },
    CancelCodexTurn,
    CodexEvent(u64, crate::codex::Event),
    ConnectPi(String),
    DisconnectPi,
    SendPi(String),
    PiEvent(u64, crate::pi::Event),
    ConnectClaude(String),
    DisconnectClaude,
    SendClaude(String),
    ClaudeEvent(u64, crate::claude::Event),
    InspectOrca(String),
    StartOrcaMonitor(String),
    StopOrcaMonitor,
    PollOrca(String,u64),
    PlayOrcaHistory(String,String),
    ListOrca,
    OrcaListEvent(Result<Vec<crate::orca::Conversation>, String>),
    SendOrca(String, String),
    OrcaEvent(u64, String, Result<(crate::orca::Conversation, Option<String>), String>),
    OrcaSendEvent(String, Result<(String, Option<String>), String>),
    ReadDesktopHooks(String, u64),
    StartDesktopHooks(String, String),
    StopDesktopHooks,
    LiveDesktopHook(u64, HookRequest),
    SendDesktopReply { record_id: String, text: String },
    ReleaseDesktopReply(String),
    DesktopHooksRead(String,u64,Result<(u64,Vec<crate::desktop_hooks::Event>),String>),
    /// Record a voice instruction and return a preview without pasting or sending it.
    VoiceDraft,
    DesktopVoiceFinished(u64, String, bool),
    AnswerDesktopReply { record_id: String, record: bool },
    VoiceDraftFinished,
    FinishVoiceDraft,
    CancelVoiceDraft,
    PrepareReply(String),
    /// Download an on-device model (by catalog ID) into the saved models folder.
    Download(&'static str),
    CancelDownload(&'static str),
    DeleteModel(&'static str),
    /// A download ended (finished, failed or cancelled).
    DownloadEnded(&'static str),
}

/// What the settings window shows for a model download.
#[derive(Clone, Debug, PartialEq)]
pub enum Download {
    Running(u32),
    Failed(String),
}

/// A press shorter than this on a lone key (Right Shift) is typing, not dictation: the
/// recording is dropped and the indicator never appears.
const SOLO_MIN_HOLD: Duration = Duration::from_millis(300);

#[derive(Debug, PartialEq)]
enum HotkeyAction {
    FinishVoiceDraft,
    Dictation,
}

fn hotkey_action(voice_draft_active: bool) -> HotkeyAction {
    if voice_draft_active {
        HotkeyAction::FinishVoiceDraft
    } else {
        HotkeyAction::Dictation
    }
}

fn agent_reply_for_playback(reply: Option<String>, enabled: bool, muted: bool) -> Option<String> {
    (enabled && !muted)
        .then_some(reply)
        .flatten()
        .filter(|text| !text.trim().is_empty())
}

#[derive(Clone)]
pub struct DesktopReplySource {
    pub provider: String,
    pub session_id: String,
    pub record_id: String,
}

impl From<&DesktopEvent> for DesktopReplySource {
    fn from(event: &DesktopEvent) -> Self {
        Self {
            provider: event.provider.clone(),
            session_id: event.session_id.clone(),
            record_id: event.record_id.clone(),
        }
    }
}

struct LiveDesktopReply {
    source: DesktopReplySource,
    response: oneshot::Sender<serde_json::Value>,
}

#[derive(Default)]
struct LiveDesktopReplies(HashMap<String, LiveDesktopReply>);

impl LiveDesktopReplies {
    fn hold(&mut self, event: &DesktopEvent, response: oneshot::Sender<serde_json::Value>) {
        self.0.insert(event.record_id.clone(), LiveDesktopReply {
            source: event.into(),
            response,
        });
    }

    fn release_session(&mut self, event: &DesktopEvent) {
        self.0.retain(|_, reply| {
            (reply.source.provider.as_str(), reply.source.session_id.as_str())
                != (event.provider.as_str(), event.session_id.as_str())
        });
    }

    fn active(&mut self) -> HashSet<String> {
        self.0.retain(|_, reply| !reply.response.is_closed());
        self.0.keys().cloned().collect()
    }

    fn submit(&mut self, record_id: &str, text: &str) -> Option<bool> {
        let reply = self.0.get(record_id)?;
        let output = crate::agent_speech::stop_reply(&reply.source.provider, text);
        if output.as_object().is_none_or(|fields| fields.is_empty()) {
            return None;
        }
        self.0.remove(record_id).map(|reply| reply.response.send(output).is_ok())
    }
}

fn live_desktop_event(
    request: &HookRequest,
    project: Option<&str>,
    filter: Option<&str>,
) -> Option<DesktopEvent> {
    let expected = std::path::Path::new(project?);
    let event = crate::desktop_hooks::parse(&request.provider, &request.payload).ok()?;
    if !desktop_session_matches(filter, &event)
        || request.response.is_closed()
        || request.payload["stop_hook_active"].as_bool() == Some(true) && event.state == "done"
    {
        return None;
    }
    let cwd = std::path::Path::new(request.payload["cwd"].as_str()?).canonicalize().ok()?;
    (cwd == expected).then_some(event)
}

enum DesktopPlayback {
    Speaking(DesktopEvent, Arc<AtomicBool>),
    Asking(DesktopEvent),
}

#[derive(Default)]
struct DesktopReplies {
    turns: ConversationTurns,
    queued: VecDeque<DesktopEvent>,
    current: Option<DesktopPlayback>,
}

impl DesktopReplies {
    fn clear(&mut self) {
        self.cancel_speech();
        self.current = None;
        self.queued.clear();
    }

    fn cancel_speech(&self) {
        if let Some(DesktopPlayback::Speaking(_, cancel)) = &self.current {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn question(&self, record_id: &str) -> Option<&DesktopEvent> {
        match &self.current {
            Some(DesktopPlayback::Asking(event)) if event.record_id == record_id => Some(event),
            _ => None,
        }
    }

    fn speech_finished(&mut self, record_id: &str, played: bool) -> Option<DesktopEvent> {
        if !matches!(&self.current, Some(DesktopPlayback::Speaking(event, _)) if event.record_id == record_id) {
            return None;
        }
        if let Some(DesktopPlayback::Speaking(event, cancel)) = self.current.take()
            && played && !cancel.load(Ordering::Relaxed)
        {
            self.current = Some(DesktopPlayback::Asking(event.clone()));
            return Some(event);
        }
        None
    }

    fn next(&mut self, ready: bool) -> Option<DesktopEvent> {
        if ready && self.current.is_none() {
            self.queued.pop_front()
        } else {
            None
        }
    }
}

fn desktop_session_matches(filter: Option<&str>, event: &DesktopEvent) -> bool {
    filter.is_none_or(|id| id == event.session_id)
}

fn orca_snapshot_is_current(current:Option<&(String,String)>, id:&str, visible_text:&str)->bool {
    current.is_some_and(|(current_id,current_text)|current_id==id && current_text==visible_text)
}

#[cfg(test)]
mod agent_playback_tests {
    use super::{DesktopEvent, DesktopPlayback, DesktopReplies, agent_reply_for_playback,
        desktop_session_matches, orca_snapshot_is_current};

    #[test]
    fn final_replies_are_dispatched_only_after_explicit_voice_opt_in() {
        let reply = Some("synthetic agent reply".to_string());
        assert_eq!(agent_reply_for_playback(reply.clone(), false, false), None);
        assert_eq!(agent_reply_for_playback(reply.clone(), true, true), None);
        assert_eq!(
            agent_reply_for_playback(reply.clone(), true, false).as_deref(),
            Some("synthetic agent reply")
        );
    }
    #[test]
    fn desktop_replies_queue_across_sessions_and_only_the_current_reply_can_be_answered() {
        let first = DesktopEvent { record_id: "e1".into(), provider: "codex".into(),
            session_id: "s1".into(), turn_id: Some("t1".into()), state: "done".into(),
            reply: Some("first".into()) };
        let second = DesktopEvent { record_id: "e2".into(), session_id: "s2".into(), ..first.clone() };
        assert!(desktop_session_matches(None, &first));
        assert!(desktop_session_matches(None, &second));
        assert!(!desktop_session_matches(Some("s1"), &second));
        let mut replies = DesktopReplies::default();
        replies.queued.extend([first.clone(), second.clone()]);
        assert!(replies.next(false).is_none());
        assert_eq!(replies.next(true), Some(first.clone()));
        replies.current = Some(DesktopPlayback::Speaking(first.clone(), Default::default()));
        assert!(replies.question("e1").is_none());
        assert!(replies.speech_finished("e2", true).is_none());
        assert_eq!(replies.speech_finished("e1", true), Some(first));
        assert!(replies.question("e1").is_some());
        assert!(replies.question("e2").is_none());
        assert!(replies.next(true).is_none());
        replies.current = None;
        assert_eq!(replies.next(true), Some(second.clone()));
        replies.current = Some(DesktopPlayback::Speaking(second, Default::default()));
        replies.cancel_speech();
        assert!(replies.speech_finished("e2", true).is_none());
        assert!(replies.question("e2").is_none());
    }

    #[test]
    fn live_hook_targets_are_single_use_and_expire_independently() {
        use super::LiveDesktopReplies;
        use tokio::sync::oneshot;

        let codex = DesktopEvent {
            record_id: "open-codex".into(),
            provider: "codex".into(),
            session_id: "session".into(),
            turn_id: None,
            state: "done".into(),
            reply: Some("Codex reply".into()),
        };
        let claude = DesktopEvent {
            record_id: "open-claude".into(),
            provider: "claude".into(),
            ..codex.clone()
        };
        let mut routes = LiveDesktopReplies::default();
        let (first, first_response) = oneshot::channel();
        let (second, second_response) = oneshot::channel();
        routes.hold(&codex, first);
        routes.hold(&claude, second);
        assert_eq!(routes.submit("stale", "hello"), None);
        assert_eq!(routes.submit(&codex.record_id, "  "), None);
        assert_eq!(routes.active().len(), 2);
        assert_eq!(routes.submit(&codex.record_id, "Review passed"), Some(true));
        assert_eq!(first_response.blocking_recv().unwrap()["decision"], "block");
        assert_eq!(routes.submit(&codex.record_id, "duplicate"), None);
        routes.release_session(&codex);
        assert!(routes.active().contains(&claude.record_id));
        drop(second_response);
        assert!(routes.active().is_empty());
        assert_eq!(routes.submit(&claude.record_id, "late"), None);
    }

    #[test]
    fn live_hook_observes_only_the_chosen_project_and_rejects_stop_reentry() {
        use super::{HookRequest, live_desktop_event};
        use serde_json::json;
        use tokio::sync::oneshot;

        let folder = std::env::temp_dir().canonicalize().unwrap();
        let project = folder.to_str().unwrap();
        let (response, _receiver) = oneshot::channel();
        let mut request = HookRequest {
            provider: "codex".into(),
            payload: json!({
                "cwd": project,
                "session_id": "current",
                "turn_id": "turn",
                "hook_event_name": "Stop",
                "last_assistant_message": "Done",
                "stop_hook_active": false
            }),
            response,
        };
        assert!(live_desktop_event(&request, Some(project), None).is_some());
        assert!(live_desktop_event(&request, Some(project), Some("another")).is_none());
        assert!(live_desktop_event(&request, None, None).is_none());
        assert!(live_desktop_event(&request, Some("another-project"), None).is_none());
        request.payload["stop_hook_active"] = json!(true);
        assert!(live_desktop_event(&request, Some(project), None).is_none());
    }

    #[test]
    fn orca_playback_rejects_a_newer_snapshot_or_different_session() {
        let current=("session-1".to_owned(),"new reply".to_owned());
        assert!(orca_snapshot_is_current(Some(&current),"session-1","new reply"));
        assert!(!orca_snapshot_is_current(Some(&current),"session-1","painted old reply"));
        assert!(!orca_snapshot_is_current(Some(&current),"session-2","new reply"));
    }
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
        Ui {
            app,
            hud,
            tray,
            generation: Arc::default(),
            shown: Arc::default(),
        }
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

    /// Show the indicator after `after`, if `generation` is still the newest state.
    fn show_later(&self, generation: u64, after: Duration, hud: bool) {
        let ui = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            if ui.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            ui.recording_icon(true);
            if hud && !ui.shown.swap(true, Ordering::SeqCst) {
                ui.hud.show();
            }
        });
    }

    /// Hide now, and cancel any pending show.
    fn hide_now(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.hide();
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
        self.app
            .update(move |s, _| s.notice = Some(crate::Notice::Error(short)));
    }
}

enum Mode {
    Idle,
    Recording {
        /// `true` drops the recording instead of transcribing it.
        stop: oneshot::Sender<bool>,
        watching: Arc<AtomicBool>,
        ticker: tokio::task::JoinHandle<()>,
        began: Instant,
        solo: bool,
    },
    /// Transcribing or pasting; another press waits until this one is done.
    Busy,
}

async fn run(
    mut cfg: Config,
    mut rx: mpsc::UnboundedReceiver<Cmd>,
    me: mpsc::UnboundedSender<Cmd>,
    ui: Ui,
) {
    let mut mode = Mode::Idle;
    let mut paused = false;
    let mut speech_muted = false;
    let mut speak_agent_replies = false;
    let mut speech_cancel = Arc::new(AtomicBool::new(false));
    let mut codex_tx: Option<std::sync::mpsc::Sender<crate::codex::Command>> = None;
    let mut codex_connecting = false;
    let mut codex_generation = None;
    let mut codex_thread_id: Option<String> = None;
    let mut next_codex_generation = 1_u64;
    let mut pi_tx: Option<std::sync::mpsc::Sender<crate::pi::Command>> = None;
    let mut pi_generation = None;
    let mut pi_session_id = None;
    let mut next_pi_generation = 1_u64;
    let mut claude_tx: Option<std::sync::mpsc::Sender<crate::claude::Command>> = None;
    let mut claude_generation = None;
    let mut claude_session_id = None;
    let mut next_claude_generation = 1_u64;
    let mut hook_offsets=HashMap::<String,u64>::new();
    let mut seen_hook_events=std::collections::HashSet::<String>::new();
    let mut desktop_replies = DesktopReplies::default();
    let mut live_replies = LiveDesktopReplies::default();
    let mut shown_live_replies = HashSet::new();
    let mut hook_bridge: Option<Bridge> = None;
    let mut next_live_record = 0_u64;
    let mut hook_reading: Option<u64>=None;
    let mut hook_observer_generation=0_u64;
    let mut hook_project: Option<String>=None;
    let mut hook_session: Option<String>=None;
    let mut hook_poll: Option<Arc<AtomicBool>>=None;
    let mut orca_send_inflight=false;
    let mut orca_epoch=0_u64;
    let mut orca_reading: Option<u64>=None;
    let mut orca_monitor: Option<Arc<AtomicBool>>=None;
    let mut orca_current_reply: Option<(String,String)>=None;
    let mut voice_draft: Option<(Recorder, tokio::task::JoinHandle<Vec<i16>>, u32)> = None;
    let mut voice_draft_source = None;
    let mut voice_draft_transcribing = false;
    let mut speech_busy = Arc::new(AtomicBool::new(false));
    let mut downloads: HashMap<&'static str, Arc<AtomicBool>> = HashMap::new();
    stt::preload(&cfg);
    while let Some(cmd) = rx.recv().await {
        match cmd {
            Cmd::Hotkey => {
                match hotkey_action(voice_draft.is_some()) {
                    HotkeyAction::FinishVoiceDraft => {
                        if let Some((recorder, capture, sample_rate)) = voice_draft.take() {
                            ui.app.update(|s, _| s.voice_draft_recording = false);
                            voice_draft_transcribing = true;
                            finish_voice_draft(
                                recorder,
                                capture,
                                sample_rate,
                                cfg.clone(),
                                me.clone(),
                                ui.clone(),
                                voice_draft_source.take(),
                            );
                        }
                        continue;
                    }
                    HotkeyAction::Dictation => {}
                }
                mode = match mode {
                    Mode::Idle if paused => Mode::Idle,
                    Mode::Idle if voice_draft_transcribing => Mode::Idle,
                    Mode::Idle => {
                        speech_cancel.store(true, Ordering::Relaxed);
                        start(&cfg, &me, &ui)
                    }
                    recording @ Mode::Recording { .. } => stop(recording, &ui),
                    Mode::Busy => Mode::Busy,
                }
            }
            Cmd::Release => {
                mode = match mode {
                    Mode::Recording {
                        solo: true, began, ..
                    } if began.elapsed() < SOLO_MIN_HOLD => cancel(mode, &ui),
                    recording @ Mode::Recording { .. } => stop(recording, &ui),
                    other => other,
                }
            }
            Cmd::Finished => {
                if matches!(mode, Mode::Busy) {
                    mode = Mode::Idle;
                }
            }
            Cmd::VoiceDraftFinished => voice_draft_transcribing = false,
            Cmd::FinishVoiceDraft => {
                if let Some((recorder, capture, sample_rate)) = voice_draft.take() {
                    ui.app.update(|s, _| s.voice_draft_recording = false);
                    voice_draft_transcribing = true;
                    finish_voice_draft(
                        recorder,
                        capture,
                        sample_rate,
                        cfg.clone(),
                        me.clone(),
                        ui.clone(),
                        voice_draft_source.take(),
                    );
                }
            }
            Cmd::CancelVoiceDraft => {
                if let Some((mut recorder, capture, _)) = voice_draft.take() {
                    if let Some(source) = voice_draft_source.take() {
                        live_replies.0.remove(&source.record_id);
                    }
                    recorder.stop();
                    capture.abort();
                    ui.app.update(|s, _| {
                        s.voice_draft_recording = false;
                        s.notice = Some(crate::Notice::Info("Voice draft cancelled.".into()));
                    });
                    ui.hide_now();
                }
            }
            Cmd::Reload(next) => {
                cfg = *next;
                stt::preload(&cfg);
            }
            Cmd::Download(id) => {
                if let (Some(m), false) = (models::get(id), downloads.contains_key(id)) {
                    let flag = Arc::new(AtomicBool::new(false));
                    downloads.insert(id, flag.clone());
                    download(m, cfg.local.models_dir(), flag, me.clone(), ui.clone());
                }
            }
            Cmd::CancelDownload(id) => {
                if let Some(flag) = downloads.get(id) {
                    flag.store(true, Ordering::Relaxed);
                }
            }
            Cmd::DownloadEnded(id) => {
                downloads.remove(id);
            }
            Cmd::DeleteModel(id) => {
                if let Some(m) = models::get(id) {
                    if let Some(flag) = downloads.remove(id) {
                        flag.store(true, Ordering::Relaxed);
                    }
                    stt::unload();
                    let root = cfg.local.models_dir();
                    let result =
                        tokio::task::spawn_blocking(move || models::delete(&root, m)).await;
                    let message = match result {
                        Ok(Ok(())) => crate::Notice::Info(format!("{} deleted.", m.name)),
                        Ok(Err(e)) => crate::Notice::Error(format!("{e:#}")),
                        Err(e) => crate::Notice::Error(format!("{e}")),
                    };
                    ui.app.update(move |s, _| {
                        s.downloads.remove(id);
                        s.notice = Some(message);
                        s.refresh_models();
                    });
                    stt::preload(&cfg);
                }
            }
            Cmd::Pause(on) => {
                paused = on;
                if on {
                    live_replies.0.clear();
                    desktop_replies.clear();
                    ui.app.update(|s, _| s.desktop_reply_prompt = None);
                }
            }
            Cmd::Speak(text, with) => {
                if !speech_muted {
                    speech_cancel.store(true, Ordering::Relaxed);
                    speech_cancel = Arc::new(AtomicBool::new(false));
                    speak(
                        with.as_deref().unwrap_or(&cfg),
                        text,
                        &ui,
                        speech_cancel.clone(),
                        &mut speech_busy,
                    );
                }
            }
            Cmd::StopSpeech => {
                speech_cancel.store(true, Ordering::Relaxed);
                if let Some(DesktopPlayback::Speaking(event, _)) = &desktop_replies.current {
                    live_replies.0.remove(&event.record_id);
                }
            }
            Cmd::MuteSpeech(on) => {
                speech_muted = on;
                if on {
                    speech_cancel.store(true, Ordering::Relaxed);
                    live_replies.0.clear();
                    desktop_replies.clear();
                    ui.app.update(|s, _| s.desktop_reply_prompt = None);
                }
            }
            Cmd::SpeakAgentReplies(on) => {
                speak_agent_replies = on;
                if !on {
                    live_replies.0.clear();
                    desktop_replies.clear();
                    ui.app.update(|s, _| s.desktop_reply_prompt = None);
                }
            }
            Cmd::ConnectCodex(project) => {
                if codex_tx.is_some() || codex_connecting || project.trim().is_empty() {
                    continue;
                }
                speech_cancel.store(true, Ordering::Relaxed);
                codex_connecting = true;
                let generation = next_codex_generation;
                next_codex_generation += 1;
                codex_generation = Some(generation);
                let (events_tx, events_rx) = std::sync::mpsc::channel();
                let event_me = me.clone();
                std::thread::spawn(move || {
                    while let Ok(event) = events_rx.recv() {
                        if event_me.send(Cmd::CodexEvent(generation, event)).is_err() {
                            break;
                        }
                    }
                });
                let path = std::path::PathBuf::from(project.trim());
                match crate::codex::connect(&path, events_tx) {
                    Ok(tx) => {
                        codex_tx = Some(tx);
                        ui.app.update(move |s, _| {
                            s.codex_thread_id = None;
                            s.codex_status =
                                format!("Starting Codex App Server in {}…", path.display());
                            s.codex_reply = None;
                            s.codex_approval = None;
                            s.codex_question = None;
                        });
                    }
                    Err(error) => {
                        codex_connecting = false;
                        codex_generation = None;
                        ui.app
                            .update(move |s, _| s.codex_status = format!("Error · {error}"));
                    }
                }
            }
            Cmd::ConnectPi(project) => {
                if pi_tx.is_some() || project.trim().is_empty() {
                    continue;
                }
                speech_cancel.store(true, Ordering::Relaxed);
                let (events_tx, events_rx) = std::sync::mpsc::channel();
                let event_me = me.clone();
                let generation = next_pi_generation;
                next_pi_generation += 1;
                pi_generation = Some(generation);
                std::thread::spawn(move || {
                    while let Ok(event) = events_rx.recv() {
                        if event_me.send(Cmd::PiEvent(generation, event)).is_err() {
                            break;
                        }
                    }
                });
                let path = std::path::PathBuf::from(project.trim());
                match crate::pi::connect(&path, events_tx) {
                    Ok(tx) => {
                        pi_tx = Some(tx);
                        ui.app.update(move |s, _| {
                            s.pi_status = format!("Starting managed Pi in {}…", path.display());
                            s.pi_session_id = None;
                            s.pi_reply = None;
                        });
                    }
                    Err(error) => {
                        pi_generation = None;
                        ui.app
                            .update(move |s, _| s.pi_status = format!("Error · {error}"));
                    }
                }
            }
            Cmd::DisconnectPi => {
                speech_cancel.store(true, Ordering::Relaxed);
                if let Some(tx) = pi_tx.take() {
                    let (ack_tx, ack_rx) = std::sync::mpsc::channel();
                    if tx.send(crate::pi::Command::Disconnect(ack_tx)).is_ok() {
                        let _ = ack_rx.recv_timeout(Duration::from_secs(2));
                    }
                }
                pi_generation = None;
                pi_session_id = None;
                ui.app.update(|s, _| {
                    s.pi_session_id = None;
                    s.pi_status = "Disconnected".into();
                });
            }
            Cmd::ConnectClaude(project) => {
                if claude_tx.is_some() || project.trim().is_empty() { continue; }
                let (events_tx, events_rx)=std::sync::mpsc::channel();
                let generation=next_claude_generation; next_claude_generation+=1; claude_generation=Some(generation);
                let event_me=me.clone(); std::thread::spawn(move||{while let Ok(event)=events_rx.recv(){if event_me.send(Cmd::ClaudeEvent(generation,event)).is_err(){break;}}});
                let path=std::path::PathBuf::from(project.trim());
                match crate::claude::connect(&path,events_tx){
                    Ok(tx)=>{claude_tx=Some(tx);ui.app.update(move|s,_|{s.claude_status=format!("Starting managed Claude Code in {}…",path.display());s.claude_session_id=None;s.claude_reply=None;});}
                    Err(error)=>{claude_generation=None;ui.app.update(move|s,_|s.claude_status=format!("Error · {error}"));}
                }
            }
            Cmd::DisconnectClaude=>{
                if let Some(tx)=claude_tx.take(){let(a,b)=std::sync::mpsc::channel();if tx.send(crate::claude::Command::Disconnect(a)).is_ok(){let _=b.recv_timeout(Duration::from_secs(2));}}
                claude_generation=None;claude_session_id=None;ui.app.update(|s,_|{s.claude_session_id=None;s.claude_status="Disconnected".into();});
            }
            Cmd::SendClaude(text)=>{if let Some(tx)=&claude_tx{if let Err(e)=tx.send(crate::claude::Command::Send(text)){ui.app.update(move|s,_|s.claude_status=format!("Error · {e}"));}}}
            Cmd::InspectOrca(id)=>{if orca_send_inflight {continue;}if let Some(p)=orca_monitor.take(){p.store(false,Ordering::Relaxed);}orca_epoch+=1;let epoch=orca_epoch;orca_reading=Some(epoch);let me=me.clone();std::thread::spawn(move||{let result=crate::orca::read(&id);let _=me.send(Cmd::OrcaEvent(epoch,id,result));});ui.app.update(|s,_|s.orca_status="Reading the selected Orca session…".into());}
            Cmd::StartOrcaMonitor(id)=>{if orca_send_inflight || id.trim().is_empty(){continue;}if let Some(p)=orca_monitor.take(){p.store(false,Ordering::Relaxed);}orca_epoch+=1;let epoch=orca_epoch;orca_reading=Some(epoch);let on=Arc::new(AtomicBool::new(true));orca_monitor=Some(on.clone());let tx=me.clone();let target=id.clone();std::thread::spawn(move||while on.load(Ordering::Relaxed){std::thread::sleep(Duration::from_secs(5));if on.load(Ordering::Relaxed){let _=tx.send(Cmd::PollOrca(target.clone(),epoch));}});let tx=me.clone();std::thread::spawn(move||{let result=crate::orca::read(&id);let _=tx.send(Cmd::OrcaEvent(epoch,id,result));});ui.app.update(|s,_|s.orca_status="Monitoring selected Orca session history · 5-second reads".into());}
            Cmd::StopOrcaMonitor=>{if let Some(p)=orca_monitor.take(){p.store(false,Ordering::Relaxed);}orca_epoch+=1;orca_reading=None;ui.app.update(|s,_|s.orca_status="Orca monitoring stopped".into());}
            Cmd::PollOrca(id,epoch)=>{if epoch!=orca_epoch || orca_send_inflight || orca_reading.is_some(){continue;}orca_reading=Some(epoch);let tx=me.clone();std::thread::spawn(move||{let result=crate::orca::read(&id);let _=tx.send(Cmd::OrcaEvent(epoch,id,result));});}
            Cmd::PlayOrcaHistory(id,visible_text)=>{if orca_snapshot_is_current(orca_current_reply.as_ref(),&id,&visible_text){if let Some(text)=agent_reply_for_playback(Some(visible_text),speak_agent_replies,speech_muted){speech_cancel.store(true,Ordering::Relaxed);speech_cancel=Arc::new(AtomicBool::new(false));speak(&cfg,text,&ui,speech_cancel.clone(), &mut speech_busy);}}}
            Cmd::ListOrca=>{let me=me.clone();std::thread::spawn(move||{let _=me.send(Cmd::OrcaListEvent(crate::orca::list()));});ui.app.update(|s,_|s.orca_status="Listing Orca sessions…".into());}
            Cmd::SendOrca(id,text)=>{if orca_send_inflight {continue;} if let Some(p)=orca_monitor.take(){p.store(false,Ordering::Relaxed);} orca_epoch+=1;orca_send_inflight=true;let me=me.clone();std::thread::spawn(move||{let result=crate::orca::send(&id,&text);let _=me.send(Cmd::OrcaSendEvent(id,result));});ui.app.update(|s,_|{s.orca_send_locked=true;s.orca_status="Sending to the selected Orca chat; inspect the conversation before any later send.".into()});}
            Cmd::StartDesktopHooks(project, session) => {
                let root=std::path::PathBuf::from(project.trim());
                let root=match root.canonicalize(){Ok(p) if p.is_dir()=>p,_=>{ui.app.update(|s,_|s.desktop_hook_status="Choose an existing project folder first.".into());continue;}};
                if let Some(poll)=hook_poll.take(){poll.store(false,Ordering::Relaxed);}
                hook_reading=None;
                seen_hook_events.clear();
                desktop_replies.clear();
                desktop_replies = DesktopReplies::default();
                let path=crate::desktop_hooks::event_path(&root);let key=path.to_string_lossy().into_owned();
                hook_observer_generation+=1;let generation=hook_observer_generation;
                hook_offsets.insert(key.clone(),crate::desktop_hooks::baseline_offset(&path));hook_project=Some(root.to_string_lossy().into_owned());
                hook_session=(!session.trim().is_empty()).then_some(session);
                live_replies.0.clear();
                drop(hook_bridge.take());
                let relay_engine = me.clone();
                let relay_status = match Bridge::start(&crate::hook_bridge_path(), move |request| {
                    let _ = relay_engine.send(Cmd::LiveDesktopHook(generation, request));
                }) {
                    Ok(bridge) => {
                        hook_bridge = Some(bridge);
                        "Waiting for new prompts in this project".into()
                    }
                    Err(error) => format!("Live hooks unavailable · {error}"),
                };
                let running=Arc::new(AtomicBool::new(true));hook_poll=Some(running.clone());let tick=me.clone();let poll_root=root.to_string_lossy().into_owned();
                std::thread::spawn(move||while running.load(Ordering::Relaxed){std::thread::sleep(Duration::from_secs(2));if !running.load(Ordering::Relaxed){break;}let _=tick.send(Cmd::ReadDesktopHooks(poll_root.clone(),generation));});
                ui.app.update(move |s,_|{s.desktop_hook_observing=true;s.desktop_hook_target=None;s.desktop_reply_prompt=None;s.desktop_hook_sessions.clear();s.desktop_hook_status=relay_status;});
            }
            Cmd::StopDesktopHooks => {
                if let Some(poll) = hook_poll.take() {
                    poll.store(false, Ordering::Relaxed);
                }
                hook_observer_generation += 1;
                hook_reading = None;
                hook_project = None;
                hook_session = None;
                live_replies.0.clear();
                drop(hook_bridge.take());
                desktop_replies.clear();
                desktop_replies = DesktopReplies::default();
                ui.app.update(|s, _| {
                    s.desktop_hook_observing = false;
                    s.desktop_reply_prompt = None;
                    s.desktop_hook_status = "Stopped".into();
                });
            }
            Cmd::ReadDesktopHooks(project,generation) => {
                if hook_reading.is_some() || generation!=hook_observer_generation {continue;}
                let root=std::path::PathBuf::from(project.trim());let root=match root.canonicalize(){Ok(p) if p.is_dir()=>p,_=>continue};
                let path=crate::desktop_hooks::event_path(&root);let key=root.to_string_lossy().into_owned();if hook_project.as_deref()!=Some(&key){continue;}
                let spool_key=path.to_string_lossy().into_owned();let offset=*hook_offsets.entry(spool_key.clone()).or_insert_with(||crate::desktop_hooks::baseline_offset(&path));hook_reading=Some(generation);
                let me=me.clone();std::thread::spawn(move||{let result=crate::desktop_hooks::read_new(&path,offset);let _=me.send(Cmd::DesktopHooksRead(key,generation,result));});
            }
            Cmd::SendPi(text) => {
                if let Some(tx) = &pi_tx {
                    if let Err(error) = tx.send(crate::pi::Command::Send(text)) {
                        ui.app
                            .update(move |s, _| s.pi_status = format!("Error · {error}"));
                    }
                }
            }
            Cmd::DisconnectCodex => {
                speech_cancel.store(true, Ordering::Relaxed);
                if let Some(tx) = codex_tx.take() {
                    let (ack_tx, ack_rx) = std::sync::mpsc::channel();
                    if tx.send(crate::codex::Command::Disconnect(ack_tx)).is_ok() {
                        let _ = ack_rx.recv_timeout(Duration::from_secs(2));
                    }
                }
                codex_connecting = false;
                codex_generation = None;
                codex_thread_id = None;
                ui.app.update(|s, _| {
                    s.codex_thread_id = None;
                    s.codex_status = "Disconnected".into();
                    s.codex_approval = None;
                });
            }
            Cmd::ShutdownCodex(done) => {
                if let Some(p)=hook_poll.take(){p.store(false,Ordering::Relaxed);}
                if let Some(p)=orca_monitor.take(){p.store(false,Ordering::Relaxed);}
                if let Some(tx)=claude_tx.take(){let(a,b)=std::sync::mpsc::channel();if tx.send(crate::claude::Command::Disconnect(a)).is_ok(){let _=b.recv_timeout(Duration::from_secs(2));}}
                if let Some(tx) = pi_tx.take() {
                    let (ack_tx, ack_rx) = std::sync::mpsc::channel();
                    if tx.send(crate::pi::Command::Disconnect(ack_tx)).is_ok() {
                        let _ = ack_rx.recv_timeout(Duration::from_secs(2));
                    }
                }
                if let Some(tx) = codex_tx.take() {
                    let (ack_tx, ack_rx) = std::sync::mpsc::channel();
                    if tx.send(crate::codex::Command::Disconnect(ack_tx)).is_ok() {
                        let _ = ack_rx.recv_timeout(Duration::from_secs(2));
                    }
                }
                let _ = done.send(());
                break;
            }
            Cmd::SendCodex(text) => {
                if let Some(tx) = &codex_tx {
                    if let Err(error) = tx.send(crate::codex::Command::Send(text)) {
                        ui.app
                            .update(move |s, _| s.codex_status = format!("Error: {error}"));
                    }
                }
            }
            Cmd::ResolveCodexApproval {
                request_id,
                decision,
            } => {
                if let Some(tx) = &codex_tx {
                    if let Err(error) = tx.send(crate::codex::Command::ResolveApproval {
                        request_id,
                        decision,
                    }) {
                        ui.app
                            .update(move |s, _| s.codex_status = format!("Error: {error}"));
                    } else {
                        ui.app.update(|s, _| {
                            s.codex_approval = None;
                            s.codex_question = None;
                            s.codex_status = "Decision sent to Codex".into();
                        });
                    }
                }
            }
            Cmd::CancelCodexTurn => {
                if let Some(tx) = &codex_tx {
                    if let Err(error) = tx.send(crate::codex::Command::CancelTurn) {
                        ui.app
                            .update(move |s, _| s.codex_status = format!("Error: {error}"));
                    }
                }
            }
            Cmd::CodexEvent(generation, event) => {
                if codex_generation != Some(generation) {
                    continue;
                }
                match event {
                    crate::codex::Event::Connected { thread_id } => {
                        codex_connecting = false;
                        codex_thread_id = Some(thread_id.clone());
                        ui.app.update(move |s, _| {
                            s.codex_thread_id = Some(thread_id);
                            s.codex_status = "Connected · waiting for input".into();
                        });
                    }
                    crate::codex::Event::Working { thread_id }
                        if codex_thread_id.as_deref() == Some(&thread_id) =>
                    {
                        speech_cancel.store(true, Ordering::Relaxed);
                        ui.app.update(|s, _| {
                            s.codex_status = "Working".into();
                            s.codex_reply = None;
                            s.codex_approval = None;
                        });
                    }
                    crate::codex::Event::Done { thread_id, reply }
                        if codex_thread_id.as_deref() == Some(&thread_id) =>
                    {
                        let playback_reply = reply.clone();
                        ui.app.update(move |s, _| {
                            s.codex_status = "Done · waiting for input".into();
                            s.codex_reply = reply;
                        });
                        if let Some(reply) = agent_reply_for_playback(
                            playback_reply,
                            speak_agent_replies,
                            speech_muted,
                        ) {
                            speech_cancel.store(true, Ordering::Relaxed);
                            speech_cancel = Arc::new(AtomicBool::new(false));
                            speak(&cfg, reply, &ui, speech_cancel.clone(), &mut speech_busy);
                        }
                    }
                    crate::codex::Event::ApprovalRequired {
                        thread_id,
                        request_id,
                        kind,
                        summary,
                    } if codex_thread_id.as_deref() == Some(&thread_id) => {
                        ui.app.update(move |s, _| {
                            s.codex_status = "Approval required".into();
                            s.codex_approval = Some(crate::CodexApproval {
                                request_id,
                                kind,
                                summary,
                            });
                        });
                    }
                    crate::codex::Event::UserInputRequired { thread_id, summary }
                        if codex_thread_id.as_deref() == Some(&thread_id) =>
                    {
                        ui.app.update(move |s, _| {
                            s.codex_status = "Codex needs an answer".into();
                            s.codex_question = Some(summary);
                            s.codex_approval = None;
                        });
                    }
                    crate::codex::Event::Error { thread_id, message } => {
                        if thread_id
                            .as_ref()
                            .is_none_or(|id| codex_thread_id.as_ref() == Some(id))
                        {
                            let disconnected = thread_id.is_none();
                            ui.app.update(move |s, _| {
                                s.codex_status = format!("Error · {message}");
                                s.codex_approval = None;
                                if disconnected {
                                    s.codex_thread_id = None;
                                }
                            });
                            if disconnected {
                                codex_connecting = false;
                                codex_tx = None;
                                codex_generation = None;
                                codex_thread_id = None;
                            }
                        }
                    }
                    crate::codex::Event::Disconnected => {
                        speech_cancel.store(true, Ordering::Relaxed);
                        codex_connecting = false;
                        codex_tx = None;
                        codex_generation = None;
                        codex_thread_id = None;
                        ui.app.update(|s, _| {
                            s.codex_thread_id = None;
                            s.codex_status = "Disconnected".into();
                            s.codex_approval = None;
                        });
                    }
                    _ => {}
                }
            }
            Cmd::PiEvent(generation, event) => {
                if pi_generation != Some(generation) {
                    continue;
                }
                match event {
                    crate::pi::Event::Connected { session_id } => {
                        pi_session_id = Some(session_id.clone());
                        ui.app.update(move |s, _| {
                            s.pi_session_id = Some(session_id);
                            s.pi_status = "Connected · waiting for input".into();
                        });
                    }
                    crate::pi::Event::Working { session_id }
                        if pi_session_id.as_deref() == Some(&session_id) =>
                    {
                        speech_cancel.store(true, Ordering::Relaxed);
                        ui.app.update(|s, _| {
                            s.pi_status = "Working".into();
                            s.pi_reply = None;
                        });
                    }
                    crate::pi::Event::Done { session_id, reply }
                        if pi_session_id.as_deref() == Some(&session_id) =>
                    {
                        let playback = reply.clone();
                        ui.app.update(move |s, _| {
                            s.pi_status = "Done · waiting for input".into();
                            s.pi_reply = reply;
                        });
                        if let Some(reply) =
                            agent_reply_for_playback(playback, speak_agent_replies, speech_muted)
                        {
                            speech_cancel.store(true, Ordering::Relaxed);
                            speech_cancel = Arc::new(AtomicBool::new(false));
                            speak(&cfg, reply, &ui, speech_cancel.clone(), &mut speech_busy);
                        }
                    }
                    crate::pi::Event::Error {
                        session_id,
                        message,
                    } => {
                        if session_id
                            .as_ref()
                            .is_none_or(|id| pi_session_id.as_ref() == Some(id))
                        {
                            ui.app
                                .update(move |s, _| s.pi_status = format!("Error · {message}"));
                            if session_id.is_none() {
                                pi_tx = None;
                                pi_generation = None;
                                pi_session_id = None;
                            }
                        }
                    }
                    crate::pi::Event::Disconnected => {
                        pi_session_id = None;
                        pi_generation = None;
                        pi_tx = None;
                        ui.app.update(|s, _| {
                            s.pi_session_id = None;
                            s.pi_status = "Disconnected".into();
                        });
                    }
                    _ => {}
                }
            }
            Cmd::ClaudeEvent(generation,event)=>{
                if claude_generation!=Some(generation){continue;}
                match event{
                    crate::claude::Event::Connected{session_id}=>{claude_session_id=Some(session_id.clone());ui.app.update(move|s,_|{s.claude_session_id=Some(session_id);s.claude_status="Connected · managed local session".into();});}
                    crate::claude::Event::Working{session_id} if claude_session_id.as_deref()==Some(&session_id)=>{speech_cancel.store(true,Ordering::Relaxed);ui.app.update(|s,_|{s.claude_status="Working".into();s.claude_reply=None;});}
                    crate::claude::Event::Done{session_id,reply} if claude_session_id.as_deref()==Some(&session_id)=>{let playback=reply.clone();ui.app.update(move|s,_|{s.claude_status="Done · waiting for input".into();s.claude_reply=reply;});if let Some(text)=agent_reply_for_playback(playback,speak_agent_replies,speech_muted){speech_cancel.store(true,Ordering::Relaxed);speech_cancel=Arc::new(AtomicBool::new(false));speak(&cfg,text,&ui,speech_cancel.clone(), &mut speech_busy);}}
                    crate::claude::Event::PermissionDenied{session_id,summary} if claude_session_id.as_deref()==Some(&session_id)=>{ui.app.update(move|s,_|s.claude_status=format!("Permission denied; no host approval UI is available: {summary}"));}
                    crate::claude::Event::Error{session_id,message} if session_id.as_ref().is_none_or(|id|claude_session_id.as_ref()==Some(id))=>{ui.app.update(move|s,_|s.claude_status=format!("Error · {message}"));if session_id.is_none(){claude_tx=None;claude_generation=None;claude_session_id=None;}}
                    crate::claude::Event::Disconnected=>{claude_tx=None;claude_generation=None;claude_session_id=None;ui.app.update(|s,_|{s.claude_session_id=None;s.claude_status="Disconnected".into();});}
                    _=>{}
                }
            }
            Cmd::OrcaEvent(epoch,id,result)=>{if orca_reading==Some(epoch){orca_reading=None;}if epoch!=orca_epoch || orca_send_inflight {continue;} match result {Ok((conversation,reply)) if conversation.id==id=>{orca_current_reply=reply.clone().map(|text|(id.clone(),text));ui.app.update(move|s,_|{s.orca_kind=Some(conversation.kind.clone());s.orca_observed_id=Some(conversation.id.clone());s.orca_reply=reply;s.orca_send_locked=false;s.orca_status=format!("{} · {} · {}",conversation.title,conversation.kind,conversation.state);});},Ok(_)=>{orca_current_reply=None;ui.app.update(|s,_|{s.orca_status="Orca returned a different session ID.".into();s.orca_kind=None;s.orca_observed_id=None;s.orca_reply=None;});},Err(error)=>ui.app.update(move|s,_|{s.orca_status=format!("Orca read failed · {error}");s.orca_kind=None;s.orca_observed_id=None;s.orca_reply=None;})}}
            Cmd::OrcaListEvent(result)=>{ui.app.update(move|s,_|match result{Ok(sessions)=>{s.orca_status=format!("{} Orca sessions listed. Choose an ID below.",sessions.len());s.orca_sessions=sessions;},Err(error)=>s.orca_status=format!("Orca list failed · {error}")});}
            Cmd::OrcaSendEvent(id,result)=>{orca_send_inflight=false;ui.app.update(move|s,_|{if s.orca_session_edit.text.trim()==id{match result{Ok((status,reply))=>{s.orca_status=status;s.orca_reply=reply;},Err(error)=>s.orca_status=format!("Orca send status · {error}")}}});}
            Cmd::LiveDesktopHook(generation, request) => {
                if generation != hook_observer_generation {
                    continue;
                }
                let Some(mut event) = live_desktop_event(
                    &request, hook_project.as_deref(), hook_session.as_deref()
                ) else {
                    continue;
                };
                let timestamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                next_live_record += 1;
                event.record_id = format!("{timestamp}-live-{next_live_record}");
                let managed_session = match event.provider.as_str() {
                    "codex" => codex_thread_id.as_deref(),
                    "claude" => claude_session_id.as_deref(),
                    _ => None,
                };
                let voice_enabled = speak_agent_replies && !speech_muted && !paused
                    && managed_session != Some(event.session_id.as_str());
                let is_completion = desktop_replies.turns.accept(&event);
                if matches!(event.state.as_str(), "working" | "error" | "interrupted") {
                    live_replies.release_session(&event);
                }
                if is_completion && voice_enabled
                    && event.reply.as_deref().and_then(crate::agent_speech::spoken_reply).is_some()
                {
                    live_replies.hold(&event, request.response);
                    desktop_replies.queued.push_back(event.clone());
                } else if event.state == "working" && voice_enabled {
                    let _ = request.response.send(crate::agent_speech::prompt_context());
                }
                ui.app.update(move |s, _| {
                    if !s.desktop_hook_sessions.contains(&event.session_id) {
                        s.desktop_hook_sessions.push(event.session_id.clone());
                    }
                    s.desktop_hook_status = format!("{} · {}", event.provider, event.state);
                    s.desktop_hook_target = Some(event);
                });
            }
            Cmd::SendDesktopReply { record_id, text } => {
                let message = match live_replies.submit(&record_id, &text) {
                    Some(true) => crate::Notice::Info("Reply handed to the source hook. Check the agent session for its response.".into()),
                    Some(false) | None if !live_replies.0.contains_key(&record_id) => {
                        crate::Notice::Error("The reply window closed. Copy your draft into the source session.".into())
                    }
                    _ => crate::Notice::Error("Enter a non-empty reply under 8,000 bytes.".into()),
                };
                ui.app.update(move |s, _| s.notice = Some(message));
            }
            Cmd::ReleaseDesktopReply(record_id) => {
                live_replies.0.remove(&record_id);
            }
            Cmd::DesktopHooksRead(key,generation,result) => match result {
                Err(error) => { if hook_reading==Some(generation) { hook_reading=None; } if generation==hook_observer_generation { ui.app.update(move|s,_|s.desktop_hook_status=format!("Hook read failed · {error}")); } }
                Ok((_high_water_hint,events)) => {
                    if hook_reading==Some(generation) { hook_reading=None; }
                    if generation!=hook_observer_generation || hook_project.as_deref()!=Some(&key) { continue; }
                    for event in events {
                        if !seen_hook_events.insert(event.record_id.clone()) {
                            continue;
                        }
                        let matches = desktop_session_matches(hook_session.as_deref(), &event);
                        let managed_session = match event.provider.as_str() {
                            "codex" => codex_thread_id.as_deref(),
                            "claude" => claude_session_id.as_deref(),
                            _ => None,
                        };
                        if matches
                            && desktop_replies.turns.accept(&event)
                            && speak_agent_replies
                            && !speech_muted
                            && !paused
                            && managed_session != Some(event.session_id.as_str())
                        {
                            desktop_replies.queued.push_back(event.clone());
                        }
                        ui.app.update(move |s, _| {
                            if !s.desktop_hook_sessions.contains(&event.session_id) {
                                s.desktop_hook_sessions.push(event.session_id.clone());
                            }
                            if matches && s.desktop_hook_observing {
                                s.desktop_hook_status = format!("{} · {}", event.provider, event.state);
                                s.desktop_hook_target = Some(event);
                            }
                        });
                    }
                }
            }
            Cmd::DesktopVoiceFinished(generation, record_id, played) => {
                if generation == hook_observer_generation
                    && let Some(event) = desktop_replies.speech_finished(&record_id, played)
                {
                    ui.app.update(move |s, _| s.desktop_reply_prompt = Some(event));
                } else {
                    live_replies.0.remove(&record_id);
                }
            }
            Cmd::AnswerDesktopReply { record_id, record: false } => {
                if desktop_replies.question(&record_id).is_some() {
                    live_replies.0.remove(&record_id);
                    desktop_replies.current = None;
                    ui.app.update(|s, _| s.desktop_reply_prompt = None);
                }
            }
            Cmd::SpeakClipboard => {
                if speech_muted {
                    continue;
                }
                let text = tokio::task::spawn_blocking(|| {
                    arboard::Clipboard::new().and_then(|mut c| c.get_text())
                })
                .await;
                match text {
                    Ok(Ok(text)) if !text.trim().is_empty() => {
                        speech_cancel.store(true, Ordering::Relaxed);
                        speech_cancel = Arc::new(AtomicBool::new(false));
                        speak(&cfg, text, &ui, speech_cancel.clone(), &mut speech_busy)
                    }
                    _ => ui.error("There's no text on the clipboard to speak.".into(), true),
                }
            }
            command @ (Cmd::VoiceDraft | Cmd::AnswerDesktopReply { record: true, .. }) => {
                let source = if let Cmd::AnswerDesktopReply { record_id, .. } = command {
                    let Some(event) = desktop_replies.question(&record_id) else {
                        continue;
                    };
                    Some(DesktopReplySource::from(event))
                } else {
                    None
                };
                if !matches!(mode, Mode::Idle) || voice_draft.is_some() || voice_draft_transcribing {
                    ui.error(
                        "Finish the current dictation before recording a voice draft.".into(),
                        true,
                    );
                    continue;
                }
                speech_cancel.store(true, Ordering::Relaxed);
                let (recorder, audio) = match Recorder::start() {
                    Ok(recording) => recording,
                    Err(e) => {
                        ui.error(format!("{e:#}"), true);
                        continue;
                    }
                };
                ui.set(
                    Phase::Recording {
                        hint: Some("Press the shortcut again to finish the draft".into()),
                    },
                    true,
                );
                let sample_rate = recorder.sample_rate;
                let mut audio = audio;
                let capture = tokio::spawn(async move {
                    let mut samples = Vec::new();
                    while let Some(chunk) = audio.recv().await {
                        samples.extend(chunk);
                    }
                    samples
                });
                voice_draft = Some((recorder, capture, sample_rate));
                let answered = source.is_some();
                voice_draft_source = source;
                if answered {
                    desktop_replies.current = None;
                }
                ui.app.update(move |s, _| {
                    s.voice_draft_recording = true;
                    if answered {
                        s.desktop_reply_prompt = None;
                    }
                });
            }
            Cmd::PrepareReply(text) => {
                ui.app.update(move |s, _| {
                    s.desktop_reply_draft_from = None;
                    s.reply_draft = Some(rune::TextEdit::new(text));
                    s.notice = Some(crate::Notice::Info("Reply draft ready. No connected session is selected, so use Copy for manual handoff.".into()));
                });
            }
        }
        let active_live_replies = live_replies.active();
        if active_live_replies != shown_live_replies {
            shown_live_replies = active_live_replies.clone();
            ui.app.update(move |s, _| s.desktop_live_replies = active_live_replies);
        }
        let ready = speak_agent_replies && !speech_muted && !paused
            && matches!(mode, Mode::Idle)
            && voice_draft.is_none() && !voice_draft_transcribing
            && !speech_busy.load(Ordering::Relaxed);
        while let Some(event) = desktop_replies.next(ready) {
            let Some(text) = event.reply.as_deref().and_then(crate::agent_speech::spoken_reply) else {
                live_replies.0.remove(&event.record_id);
                continue;
            };
            let text = format!("{text}\n\nWould you like to respond?");
            let record_id = event.record_id.clone();
            let generation = hook_observer_generation;
            let output = me.clone();
            speech_cancel = Arc::new(AtomicBool::new(false));
            desktop_replies.current = Some(DesktopPlayback::Speaking(event, speech_cancel.clone()));
            speech_busy = Arc::new(AtomicBool::new(false));
            speak_then(&cfg, text, &ui, speech_cancel.clone(), speech_busy.clone(), move |played| {
                let _ = output.send(Cmd::DesktopVoiceFinished(generation, record_id, played));
            });
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HotkeyAction, hotkey_action};

    #[test]
    fn active_voice_capture_owns_the_global_hotkey() {
        assert_eq!(hotkey_action(true), HotkeyAction::FinishVoiceDraft);
        assert_eq!(hotkey_action(false), HotkeyAction::Dictation);
    }
}

fn finish_voice_draft(
    mut recorder: Recorder,
    capture: tokio::task::JoinHandle<Vec<i16>>,
    sample_rate: u32,
    cfg: Config,
    me: mpsc::UnboundedSender<Cmd>,
    ui: Ui,
    source: Option<DesktopReplySource>,
) {
    recorder.stop();
    tokio::spawn(async move {
        let result = match capture.await {
            Ok(samples) => {
                stt::transcribe(
                    &cfg,
                    &whisperstream_core::audio::Pcm {
                        samples,
                        sample_rate,
                    },
                )
                .await
            }
            Err(e) => Err(anyhow::anyhow!("Voice recording failed: {e}")),
        };
        match result {
            Ok(text) if !text.trim().is_empty() => ui.app.update(move |s, _| {
                let text = text.trim().to_string();
                if source.is_some() && s.reply_draft.is_none() {
                    s.desktop_reply_draft_from = source;
                    s.reply_draft = Some(rune::TextEdit::new(text));
                } else {
                    s.voice_draft_from = source;
                    s.voice_draft = Some(text);
                }
                s.voice_draft_recording = false;
                s.notice = Some(crate::Notice::Info(
                    "Voice draft ready. Review it before sending.".into(),
                ));
            }),
            Ok(_) => ui.error("No speech heard in the voice draft.".into(), true),
            Err(e) => ui.error(format!("Voice draft failed: {e:#}"), true),
        }
        ui.hide_now();
        let _ = me.send(Cmd::VoiceDraftFinished);
    });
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
        _ => Some(format!(
            "Press {} again to finish",
            tray::pretty_chord(&cfg.dictation.hotkey)
        )),
    };
    // Holding Right Shift alone is also how capitals are typed: wait out a short press before
    // showing anything.
    let solo = hold && chord.solo();
    if solo {
        let generation = ui.set(Phase::Recording { hint }, false);
        ui.show_later(generation, SOLO_MIN_HOLD, cfg.dictation.show_overlay);
    } else {
        ui.set(Phase::Recording { hint }, cfg.dictation.show_overlay);
        ui.recording_icon(true);
    }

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

    let (stop_tx, stop_rx) = oneshot::channel::<bool>();
    let discard = Arc::new(AtomicBool::new(false));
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
        let dropped = discard.clone();
        let stopped = async move {
            dropped.store(stop_rx.await.unwrap_or(false), Ordering::SeqCst);
            recorder.stop();
        };
        let result = dictation::run(&cfg, rate, audio, stopped, on_event).await;
        if !discard.load(Ordering::SeqCst) {
            deliver(&cfg, result, &ui).await;
        }
        let _ = me.send(Cmd::Finished);
    });
    Mode::Recording {
        stop: stop_tx,
        watching,
        ticker,
        began: Instant::now(),
        solo,
    }
}

/// Drop a recording that was too short to be dictation.
fn cancel(mode: Mode, ui: &Ui) -> Mode {
    if let Mode::Recording {
        stop,
        watching,
        ticker,
        ..
    } = mode
    {
        watching.store(false, Ordering::Relaxed);
        ticker.abort();
        let _ = stop.send(true);
        ui.recording_icon(false);
        ui.hide_now();
    }
    Mode::Busy
}

fn stop(mode: Mode, ui: &Ui) -> Mode {
    if let Mode::Recording {
        stop,
        watching,
        ticker,
        ..
    } = mode
    {
        watching.store(false, Ordering::Relaxed);
        ticker.abort();
        let _ = stop.send(false);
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
    let text = whisperstream_core::cleanup::apply(&cfg.cleanup, text).await;
    if text.is_empty() {
        let generation = ui.set(Phase::Done("No speech heard".into()), show);
        ui.hide_later(generation, Duration::from_millis(1500));
        return;
    }
    let (do_paste, restore) = (cfg.dictation.paste, cfg.dictation.restore_clipboard);
    let delivered = {
        let text = text.clone();
        tokio::task::spawn_blocking(move || {
            if do_paste {
                paste::paste(&text, restore)
            } else {
                paste::copy(&text)
            }
        })
        .await
    };
    match delivered {
        Ok(Ok(())) => {
            let generation = ui.set(
                Phase::Done(if do_paste {
                    "Pasted".into()
                } else {
                    "Copied".into()
                }),
                show,
            );
            ui.hide_later(generation, Duration::from_millis(1200));
            ui.app.update(move |s, _| s.last_text = Some(text));
        }
        Ok(Err(e)) => ui.error(format!("{e:#}"), true),
        Err(e) => ui.error(format!("{e}"), true),
    }
}

/// Speak on a thread of its own: audio output isn't `Send` on every platform.
fn speak(cfg: &Config, text: String, ui: &Ui, cancel: Arc<AtomicBool>, busy: &mut Arc<AtomicBool>) {
    *busy = Arc::new(AtomicBool::new(false));
    speak_then(cfg, text, ui, cancel, busy.clone(), |_| {});
}

fn speak_then(
    cfg: &Config,
    text: String,
    ui: &Ui,
    cancelled: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    finished: impl FnOnce(bool) + Send + 'static,
) {
    busy.store(true, Ordering::Relaxed);
    let cfg = cfg.clone();
    let ui = ui.clone();
    let generation = ui.set(Phase::Speaking, cfg.dictation.show_overlay);
    let handle = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let result = (|| -> anyhow::Result<()> {
            let player = Player::new(cfg.fish.tts_sample_rate)?;
            let http = reqwest::Client::new();
            handle.block_on(async {
                tokio::select! {
                    biased;
                    _ = wait_for_speech_cancel(&cancelled) => {}
                    result = tts::fish::synthesize(&http, &cfg.fish, text.trim(), |samples| {
                        if !cancelled.load(Ordering::Relaxed) {
                            player.push(samples);
                        }
                    }) => { result?; }
                }
                while !player.is_empty() && !cancelled.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Ok::<_, anyhow::Error>(())
            })?;
            if cancelled.load(Ordering::Relaxed) {
                player.stop();
            }
            Ok(())
        })();
        let played = result.is_ok() && !cancelled.load(Ordering::Relaxed);
        let _enter = handle.enter();
        match result {
            Ok(()) => ui.hide_later(generation, Duration::from_millis(0)),
            Err(e) if !cancelled.load(Ordering::Relaxed) => {
                ui.error(format!("Speaking failed: {e:#}"), true);
            }
            Err(_) => {}
        }
        busy.store(false, Ordering::Relaxed);
        finished(played);
    });
}

async fn wait_for_speech_cancel(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Download a model on the engine runtime, reporting progress to the settings window.
fn download(
    m: &'static models::Model,
    root: std::path::PathBuf,
    cancel: Arc<AtomicBool>,
    me: mpsc::UnboundedSender<Cmd>,
    ui: Ui,
) {
    let id = m.id;
    ui.app.update(move |s, _| {
        s.downloads.insert(id, Download::Running(0));
    });
    tokio::spawn(async move {
        let app = ui.app.clone();
        let mut last = u32::MAX;
        let http = reqwest::Client::new();
        let result = models::download(&http, &root, m, &cancel, |p| {
            let pct = p.percent();
            if pct != last {
                last = pct;
                app.update(move |s, _| {
                    s.downloads.insert(id, Download::Running(pct));
                });
            }
        })
        .await;
        let cancelled = cancel.load(Ordering::Relaxed);
        ui.app.update(move |s, _| {
            match result {
                Ok(()) => {
                    s.downloads.remove(id);
                    s.notice = Some(crate::Notice::Info(format!("{} is ready.", m.name)));
                }
                Err(_) if cancelled => {
                    s.downloads.remove(id);
                    s.notice = Some(crate::Notice::Info(format!(
                        "{} download paused. Download again to resume.",
                        m.name
                    )));
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    s.downloads.insert(id, Download::Failed(msg.clone()));
                    s.notice = Some(crate::Notice::Error(format!(
                        "{} download failed: {msg}",
                        m.name
                    )));
                }
            }
            s.refresh_models();
        });
        let _ = me.send(Cmd::DownloadEnded(id));
    });
}
