//! A Whisperstream-owned Claude Code streaming session. It never resumes or attaches to a
//! desktop or terminal session. Permission requests are denied because the CLI stream has no
//! documented host callback; the CLI default permission mode remains in force.

use std::{
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
    process::{Child, Command as ProcessCommand, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread,
    time::Duration,
};

use serde_json::{Value, json};

#[derive(Debug)]
pub enum Event {
    Connected {
        session_id: String,
    },
    Working {
        session_id: String,
    },
    Done {
        session_id: String,
        reply: Option<String>,
    },
    PermissionDenied {
        session_id: String,
        summary: String,
    },
    Error {
        session_id: Option<String>,
        message: String,
    },
    Disconnected,
}

#[derive(Debug)]
pub enum Command {
    Send(String),
    Disconnect(Sender<()>),
}

pub fn connect(project: &Path, events: Sender<Event>) -> Result<Sender<Command>, String> {
    if !project.is_absolute() || !project.is_dir() {
        return Err(
            "Choose an existing absolute project folder before connecting to Claude Code.".into(),
        );
    }
    let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| {
            dir.join(if cfg!(windows) {
                "claude.exe"
            } else {
                "claude"
            })
        })
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            Path::new(if cfg!(windows) {
                "claude.exe"
            } else {
                "claude"
            })
            .to_path_buf()
        });
    let mut process = ProcessCommand::new(executable);
    process
        .args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--replay-user-messages",
            "--permission-prompts",
            "none",
        ])
        .current_dir(project);
    Ok(connect_with_command(process, events))
}

fn connect_with_command(mut process: ProcessCommand, events: Sender<Event>) -> Sender<Command> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("whisperstream-claude-stream".into())
        .spawn(move || {
            if let Err(message) = run(&mut process, rx, &events) {
                let _ = events.send(Event::Error {
                    session_id: None,
                    message,
                });
            }
        })
        .expect("starting Claude Code stream client");
    tx
}

fn run(
    process: &mut ProcessCommand,
    commands: Receiver<Command>,
    events: &Sender<Event>,
) -> Result<(), String> {
    let mut child = process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start Claude Code: {e}"))?;
    let stdin = child.stdin.take().ok_or("Claude stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("Claude stdout unavailable")?;
    let (out_tx, out_rx) = mpsc::channel::<Value>();
    let (in_tx, in_rx) = mpsc::channel::<Value>();
    thread::spawn(move || {
        let mut writer = BufWriter::new(stdin);
        while let Ok(v) = out_rx.recv() {
            if writeln!(writer, "{v}")
                .and_then(|_| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().flatten() {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if in_tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    let result = session_loop(&mut child, commands, &out_tx, &in_rx, events);
    drop(out_tx);
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn session_loop(
    child: &mut Child,
    commands: Receiver<Command>,
    outgoing: &Sender<Value>,
    incoming: &Receiver<Value>,
    events: &Sender<Event>,
) -> Result<(), String> {
    let mut session_id: Option<String> = None;
    let mut active = false;
    let mut reply = String::new();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("Claude Code exited.".into());
        }
        match commands.try_recv() {
            Ok(Command::Disconnect(done)) => {
                let _ = events.send(Event::Disconnected);
                let _ = done.send(());
                return Ok(());
            }
            Ok(Command::Send(text)) if !active && !text.trim().is_empty() => {
                outgoing.send(json!({"type":"user","message":{"role":"user","content":text},"parent_tool_use_id":null})).map_err(|e|e.to_string())?;
                active = true;
                reply.clear();
                if let Some(id) = &session_id {
                    let _ = events.send(Event::Working {
                        session_id: id.clone(),
                    });
                }
            }
            Ok(Command::Send(_)) => {
                let _ = events.send(Event::Error {
                    session_id: session_id.clone(),
                    message: "Claude Code is busy; the draft remains available.".into(),
                });
            }
            Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => {}
        }
        match incoming.recv_timeout(Duration::from_millis(40)) {
            Ok(v) => {
                if v["type"] != "system"
                    && session_id
                        .as_deref()
                        .is_some_and(|expected| v["session_id"].as_str() != Some(expected))
                {
                    continue;
                }
                if v["type"] == "system" && v["subtype"] == "init" {
                    let id = v["session_id"]
                        .as_str()
                        .ok_or("Claude Code did not identify its session")?
                        .to_string();
                    session_id = Some(id.clone());
                    let _ = events.send(Event::Connected { session_id: id });
                } else if v["type"] == "user"
                    && v["tool_use_result"].is_object()
                    && v["tool_use_result"]["is_error"] == true
                {
                    if let Some(id) = &session_id {
                        let _ = events.send(Event::PermissionDenied {
                            session_id: id.clone(),
                            summary: v["tool_use_result"]["content"]
                                .as_str()
                                .unwrap_or("Claude Code denied a permission request.")
                                .to_string(),
                        });
                    }
                } else if v["type"] == "assistant" {
                    if let Some(content) = v.pointer("/message/content").and_then(Value::as_array) {
                        for block in content {
                            if block["type"] == "text" {
                                if let Some(t) = block["text"].as_str() {
                                    if !reply.is_empty() {
                                        reply.push('\n');
                                    }
                                    reply.push_str(t);
                                }
                            }
                        }
                    }
                } else if v["type"] == "result" && active {
                    let id = session_id
                        .clone()
                        .ok_or("Claude Code completed before identifying its session")?;
                    if v["subtype"] != "success" {
                        let _ = events.send(Event::Error {
                            session_id: Some(id),
                            message: v["errors"]
                                .as_array()
                                .map(|e| {
                                    e.iter()
                                        .filter_map(Value::as_str)
                                        .collect::<Vec<_>>()
                                        .join("; ")
                                })
                                .filter(|e| !e.is_empty())
                                .unwrap_or_else(|| {
                                    "Claude Code did not complete successfully.".into()
                                }),
                        });
                        active = false;
                        continue;
                    }
                    let done_reply = if reply.trim().is_empty() {
                        v["result"].as_str().map(str::to_owned)
                    } else {
                        Some(reply.clone())
                    };
                    let _ = events.send(Event::Done {
                        session_id: id,
                        reply: done_reply,
                    });
                    active = false;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Claude Code closed its output.".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Event, connect_with_command};
    use std::{process::Command as ProcessCommand, sync::mpsc, time::Duration};
    #[test]
    fn fixture_child() {
        if std::env::var_os("WHISPERSTREAM_CLAUDE_FIXTURE_CHILD").is_none() {
            return;
        }
        use std::io::{self, BufRead, Write};
        println!(r#"{{"type":"system","subtype":"init","session_id":"fixture-claude-session"}}"#);
        let _ = io::stdout().flush();
        for line in io::stdin().lock().lines().flatten() {
            if line.contains("edited instruction") {
                println!(
                    r#"{{"type":"result","subtype":"success","result":"missing ID must not finish"}}"#
                );
                println!(
                    r#"{{"type":"result","subtype":"success","result":"missing ID must not finish"}}"#
                );
                println!(
                    r#"{{"type":"assistant","session_id":"another-session","message":{{"content":[{{"type":"text","text":"wrong session reply"}}]}}}}"#
                );
                println!(
                    r#"{{"type":"result","session_id":"another-session","subtype":"success","result":"wrong session reply"}}"#
                );
                println!(
                    r#"{{"type":"assistant","session_id":"fixture-claude-session","message":{{"content":[{{"type":"text","text":"fixture Claude reply"}}]}}}}"#
                );
                println!(
                    r#"{{"type":"result","session_id":"fixture-claude-session","subtype":"success","result":"fixture Claude reply"}}"#
                );
                let _ = io::stdout().flush();
            }
        }
    }
    #[test]
    fn managed_stream_routes_edited_prompt_and_returns_matching_session_reply() {
        let mut process = ProcessCommand::new(std::env::current_exe().unwrap());
        process
            .args(["--exact", "claude::tests::fixture_child", "--nocapture"])
            .env("WHISPERSTREAM_CLAUDE_FIXTURE_CHILD", "1");
        let (tx, rx) = mpsc::channel();
        let commands = connect_with_command(process, tx);
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Connected { session_id } => assert_eq!(session_id, "fixture-claude-session"),
            e => panic!("{e:?}"),
        }
        commands
            .send(Command::Send("edited instruction".into()))
            .unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Working { session_id } => assert_eq!(session_id, "fixture-claude-session"),
            e => panic!("{e:?}"),
        }
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Done { session_id, reply } => {
                assert_eq!(session_id, "fixture-claude-session");
                assert_eq!(reply.as_deref(), Some("fixture Claude reply"));
            }
            e => panic!("{e:?}"),
        }
        let (done_tx, done_rx) = mpsc::channel();
        commands.send(Command::Disconnect(done_tx)).unwrap();
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
