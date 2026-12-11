//! The command line: `whisperstream dictate | transcribe | speak | config`. With no command
//! the program starts the menu-bar app instead.

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use std::io::{Read, Write};
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};
use whisperstream_core::audio::{Pcm, Player, Recorder};
use whisperstream_core::config::{Config, SttProvider};
use whisperstream_core::dictation::{self, Event};
use whisperstream_core::{models, paste, stt, tts};

#[derive(Parser)]
#[command(name = "whisperstream", version, about = "Dictation into any app with Fish Audio or any OpenAI-compatible speech service.\nRun with no command to start the menu-bar app.")]
struct Cli {
    /// Config file (default: the platform config folder).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Override the speech-to-text provider: local, fish-realtime, fish, openai or codex.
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
    /// List, download or delete on-device speech models.
    Models {
        #[command(subcommand)]
        action: ModelsCmd,
    },
    /// Manage the config file.
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
    /// Receive one documented Codex or Claude project hook event from standard input.
    DesktopHook {
        hook_provider: String,
        /// Connect to the active desktop observer and return a provider hook response.
        #[arg(long)]
        live: bool,
    },
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// Show each model, its size and whether it's downloaded.
    List,
    /// Download a model (resumes an interrupted download).
    Download { id: String },
    /// Delete a downloaded model.
    Delete { id: String },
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
        "codex" => Ok(SttProvider::Codex),
        "local" => Ok(SttProvider::Local),
        _ => Err("expected local, fish-realtime, fish, openai or codex".into()),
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

/// Commands the program answers without starting the app.
pub const COMMANDS: &[&str] = &["dictate", "transcribe", "speak", "models", "config", "desktop-hook", "help", "--help", "-h", "--version", "-V"];

pub fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Cmd::DesktopHook { hook_provider, live } = &cli.cmd {
        let input = std::io::stdin().lock();
        if *live {
            let response = crate::hook_bridge::forward(&crate::hook_bridge_path(), hook_provider, input);
            println!("{response}");
            return Ok(());
        }
        return crate::desktop_hooks::receive(hook_provider, input).map_err(anyhow::Error::msg);
    }
    let path = cli.config.clone().unwrap_or_else(Config::default_path);
    let mut cfg = Config::load(&path)?;
    if let Some(p) = cli.provider {
        cfg.stt.provider = p;
    }
    if let Some(l) = cli.language.clone() {
        cfg.stt.language = l;
    }

    match cli.cmd {
        Cmd::Config { action } => config_cmd(action, &path, &cfg),
        other => tokio::runtime::Runtime::new()?.block_on(run_async(other, cfg)),
    }
}

#[cfg(test)]
mod parser_tests {
    use super::*;

    #[test]
    fn codex_is_available_as_a_transcription_provider() {
        let cli = Cli::try_parse_from([
            "whisperstream",
            "--provider",
            "codex",
            "transcribe",
            "dictation.wav",
        ])
        .unwrap();
        assert_eq!(cli.provider, Some(SttProvider::Codex));
        assert!(matches!(cli.cmd, Cmd::Transcribe { .. }));
    }

    #[test]
    fn desktop_hook_provider_does_not_shadow_global_stt_provider() {
        let cli=Cli::try_parse_from(["whisperstream","--provider","fish","desktop-hook","codex"]).unwrap();
        assert_eq!(cli.provider,Some(SttProvider::Fish));
        assert!(matches!(cli.cmd,Cmd::DesktopHook{hook_provider, live: false} if hook_provider=="codex"));
        assert!(Cli::try_parse_from(["whisperstream","--provider","openai","desktop-hook","claude"]).is_ok());
    }

    #[test]
    fn cli_entry_detection_accepts_global_options_before_subcommand() {
        let args=["whisperstream","--config","settings.toml","--provider","fish","desktop-hook","codex"];
        assert!(args.iter().skip(1).any(|a|COMMANDS.contains(a)));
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
            let text = whisperstream_core::cleanup::apply(&cfg.cleanup, text).await;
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
            let text = whisperstream_core::cleanup::apply(&cfg.cleanup, text).await;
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
        Cmd::DesktopHook { .. } => unreachable!("handled before configuration loading"),
        Cmd::Models { action } => models_cmd(action, &cfg).await?,
        Cmd::Config { .. } => unreachable!(),
    }
    Ok(())
}

fn model(id: &str) -> Result<&'static models::Model> {
    match models::get(id) {
        Some(m) => Ok(m),
        None => bail!("No model \"{id}\". Run `whisperstream models list` for the IDs."),
    }
}

async fn models_cmd(action: ModelsCmd, cfg: &Config) -> Result<()> {
    let root = cfg.local.models_dir();
    match action {
        ModelsCmd::List => {
            let using = models::resolve(&cfg.local.model, &cfg.stt.language).id;
            println!("Models folder: {}", root.display());
            for m in models::CATALOG {
                let state = if models::is_installed(&root, m) { "downloaded" } else { "-" };
                let mark = if m.id == using { "*" } else { " " };
                println!("{mark} {:<34} {:<20} {:>7}  {state}", m.id, m.name, models::human_size(m.size()));
            }
            println!("* = the model local transcription uses with these settings");
        }
        ModelsCmd::Download { id } => {
            let m = model(&id)?;
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let mut last = u32::MAX;
            models::download(&reqwest::Client::new(), &root, m, &cancel, |p| {
                if p.percent() != last {
                    last = p.percent();
                    eprint!("\r{}: {}% of {}", m.name, last, models::human_size(p.total));
                }
            })
            .await?;
            eprintln!();
            println!("{} is ready in {}", m.name, models::model_dir(&root, m).display());
        }
        ModelsCmd::Delete { id } => {
            let m = model(&id)?;
            models::delete(&root, m)?;
            println!("Deleted {}", m.name);
        }
    }
    Ok(())
}
