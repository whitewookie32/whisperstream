use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::io::{Read, Write};
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};
use whisperstream_rs::audio::{Pcm, Player, Recorder};
use whisperstream_rs::config::{Config, HotkeyMode, SttProvider};
use whisperstream_rs::dictation::{self, Event};
use whisperstream_rs::{paste, stt, tts};

#[derive(Parser)]
#[command(name = "whisperstream-rs", version, about = "Dictation into any app with Fish Audio or any OpenAI-compatible speech service")]
struct Cli {
    /// Config file (default: the platform config folder).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Override the speech-to-text provider: fish-realtime, fish or openai.
    #[arg(long, global = true, value_parser = parse_provider)]
    provider: Option<SttProvider>,
    /// Language hint (ISO 639-1, e.g. "en").
    #[arg(long, global = true)]
    language: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Listen for the global hotkey and dictate into the focused app.
    Listen,
    /// Dictate once from the microphone. Press Enter to stop.
    Dictate {
        /// Stop automatically after this many seconds.
        #[arg(long)]
        seconds: Option<f32>,
        /// Paste into the focused app after transcribing.
        #[arg(long)]
        paste: bool,
        /// Copy the text to the clipboard.
        #[arg(long)]
        copy: bool,
    },
    /// Transcribe a WAV file.
    Transcribe { file: PathBuf },
    /// Speak text with Fish Audio. Use "-" to read from standard input.
    Speak {
        text: String,
        /// Save to a WAV file instead of playing.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Fish Audio voice model ID (overrides config).
        #[arg(long)]
        voice: Option<String>,
    },
    /// Manage the config file.
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Write a config file with the defaults.
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Print the config file location.
    Path,
    /// Print the effective configuration.
    Show,
}

fn parse_provider(s: &str) -> Result<SttProvider, String> {
    match s {
        "fish-realtime" => Ok(SttProvider::FishRealtime),
        "fish" => Ok(SttProvider::Fish),
        "openai" => Ok(SttProvider::Openai),
        _ => Err("expected fish-realtime, fish or openai".into()),
    }
}

fn preview(ev: Event) {
    let mut err = std::io::stderr();
    match ev {
        Event::Draft(t) => {
            let _ = write!(err, "\r\x1b[2K… {t}");
        }
        Event::Committed(_) => {
            let _ = write!(err, "\r\x1b[2K");
        }
    }
    let _ = err.flush();
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let path = cli.config.clone().unwrap_or_else(Config::default_path);
    let mut cfg = Config::load(&path)?;
    if let Some(p) = cli.provider {
        cfg.stt.provider = p;
    }
    if let Some(l) = cli.language.clone() {
        cfg.stt.language = l;
    }

    match cli.cmd {
        Cmd::Listen => listen(cfg),
        Cmd::Config { action } => config_cmd(action, &path, &cfg),
        other => tokio::runtime::Runtime::new()?.block_on(run_async(other, cfg)),
    }
}

fn config_cmd(action: ConfigCmd, path: &std::path::Path, cfg: &Config) -> Result<()> {
    match action {
        ConfigCmd::Path => println!("{}", path.display()),
        ConfigCmd::Show => print!("{}", cfg.to_toml()?),
        ConfigCmd::Init { force } => {
            if path.exists() && !force {
                bail!("{} already exists (use --force to overwrite)", path.display());
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(path, Config::default().to_toml()?)?;
            println!("Wrote {}", path.display());
        }
    }
    Ok(())
}

async fn run_async(cmd: Cmd, mut cfg: Config) -> Result<()> {
    match cmd {
        Cmd::Transcribe { file } => {
            let pcm = Pcm::from_wav_file(&file)?;
            let text = if cfg.stt.provider == SttProvider::FishRealtime {
                // Stream the file through the realtime service.
                let (tx, rx) = mpsc::unbounded_channel();
                let chunk = (pcm.sample_rate / 25) as usize;
                for c in pcm.samples.chunks(chunk) {
                    tx.send(c.to_vec())?;
                }
                drop(tx);
                dictation::run(&cfg, pcm.sample_rate, rx, std::future::pending(), preview).await?
            } else {
                stt::transcribe(&cfg, &pcm).await?
            };
            println!("{text}");
        }
        Cmd::Dictate { seconds, paste: do_paste, copy } => {
            let (mut rec, rx) = Recorder::start()?;
            eprintln!("Recording at {} Hz. Press Enter to stop.", rec.sample_rate);
            let stop = async move {
                match seconds {
                    Some(s) => tokio::time::sleep(std::time::Duration::from_secs_f32(s)).await,
                    None => {
                        let _ = tokio::task::spawn_blocking(|| {
                            let mut line = String::new();
                            let _ = std::io::stdin().read_line(&mut line);
                        })
                        .await;
                    }
                }
            };
            let rate = rec.sample_rate;
            let (stop_tx, stop_rx) = oneshot::channel::<()>();
            let stopper = tokio::spawn(async move {
                stop.await;
                let _ = stop_tx.send(());
            });
            let text = dictation::run(&cfg, rate, rx, async move {
                let _ = stop_rx.await;
                rec.stop();
            }, preview)
            .await?;
            stopper.abort();
            eprint!("\r\x1b[2K");
            println!("{text}");
            if do_paste && !text.is_empty() {
                paste::paste(&text, cfg.dictation.restore_clipboard)?;
            } else if copy && !text.is_empty() {
                paste::copy(&text)?;
            }
        }
        Cmd::Speak { text, out, voice } => {
            let text = if text == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                s
            } else {
                text
            };
            if text.trim().is_empty() {
                bail!("Nothing to speak");
            }
            if let Some(v) = voice {
                cfg.fish.voice_id = v;
            }
            let http = reqwest::Client::new();
            match out {
                Some(path) => {
                    let pcm = tts::fish::synthesize(&http, &cfg.fish, text.trim(), |_| {}).await?;
                    std::fs::write(&path, pcm.to_wav()?)?;
                    eprintln!("Saved {:.1} s of audio to {}", pcm.duration_secs(), path.display());
                }
                None => {
                    let player = Player::new(cfg.fish.tts_sample_rate)?;
                    tts::fish::synthesize(&http, &cfg.fish, text.trim(), |s| player.push(s)).await?;
                    tokio::task::block_in_place(|| player.wait());
                }
            }
        }
        Cmd::Listen | Cmd::Config { .. } => unreachable!(),
    }
    Ok(())
}

enum HotkeyMsg {
    Down,
    Up,
}

/// Global hotkey daemon. The hotkey manager needs the platform event loop on
/// the main thread; recording and transcription run on a Tokio thread.
fn listen(cfg: Config) -> Result<()> {
    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    let hotkey: HotKey = cfg
        .dictation
        .hotkey
        .parse()
        .with_context(|| format!("Invalid hotkey \"{}\"", cfg.dictation.hotkey))?;
    let event_loop = tao::event_loop::EventLoopBuilder::new().build();
    let manager = GlobalHotKeyManager::new().context("Global hotkeys unavailable")?;
    manager.register(hotkey).context("Could not register the hotkey (another app may be using it)")?;

    let (tx, rx) = mpsc::unbounded_channel::<HotkeyMsg>();
    let id = hotkey.id();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.id == id {
            let _ = tx.send(match e.state {
                HotKeyState::Pressed => HotkeyMsg::Down,
                HotKeyState::Released => HotkeyMsg::Up,
            });
        }
    }));

    let mode = cfg.dictation.hotkey_mode;
    eprintln!(
        "Listening. {} {} to dictate. Ctrl+C to quit.",
        if mode == HotkeyMode::Hold { "Hold" } else { "Press" },
        cfg.dictation.hotkey
    );
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(hotkey_worker(cfg, rx));
    });

    event_loop.run(move |_, _, flow| {
        let _ = &manager;
        *flow = tao::event_loop::ControlFlow::Wait;
    })
}

async fn hotkey_worker(cfg: Config, mut rx: mpsc::UnboundedReceiver<HotkeyMsg>) {
    let mode = cfg.dictation.hotkey_mode;
    let mut active: Option<oneshot::Sender<()>> = None;
    while let Some(msg) = rx.recv().await {
        let start = match (mode, &msg, active.is_some()) {
            (HotkeyMode::Hold, HotkeyMsg::Down, false) | (HotkeyMode::Toggle, HotkeyMsg::Down, false) => true,
            (HotkeyMode::Hold, HotkeyMsg::Up, true) | (HotkeyMode::Toggle, HotkeyMsg::Down, true) => {
                if let Some(s) = active.take() {
                    let _ = s.send(());
                }
                false
            }
            _ => false,
        };
        if !start {
            continue;
        }
        let (mut rec, audio) = match Recorder::start() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{e:#}");
                continue;
            }
        };
        let (stop_tx, stop_rx) = oneshot::channel();
        active = Some(stop_tx);
        let cfg = cfg.clone();
        tokio::spawn(async move {
            let rate = rec.sample_rate;
            let result = dictation::run(&cfg, rate, audio, async move {
                let _ = stop_rx.await;
                rec.stop();
            }, preview)
            .await;
            eprint!("\r\x1b[2K");
            match result {
                Ok(text) if text.is_empty() => eprintln!("(no speech detected)"),
                Ok(text) => {
                    println!("{text}");
                    let delivered = if cfg.dictation.paste {
                        paste::paste(&text, cfg.dictation.restore_clipboard)
                    } else {
                        paste::copy(&text)
                    };
                    if let Err(e) = delivered {
                        eprintln!("{e:#}");
                    }
                }
                Err(e) => eprintln!("Dictation failed: {e:#}"),
            }
        });
    }
}
