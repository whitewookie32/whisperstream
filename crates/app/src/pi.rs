//! A Whisperstream-owned Pi RPC session. This never attaches to a terminal Pi process.

use std::{
    ffi::OsStr,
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
        return Err("Choose an existing absolute project folder before connecting to Pi.".into());
    }
    let executable = find_executable(&std::env::var_os("PATH").unwrap_or_default(), cfg!(windows))
        .ok_or_else(|| {
            String::from(
                "Pi wasn't found on PATH. Install Pi, then restart Whisperstream so it can find Pi.",
            )
        })?;
    let mut process = pi_process(executable, cfg!(windows));
    process.current_dir(project);
    Ok(connect_with_command(process, events))
}

fn find_executable(path: &OsStr, windows: bool) -> Option<std::path::PathBuf> {
    let names: &[&str] = if windows {
        &["pi.exe", "pi.cmd", "pi.bat"]
    } else {
        &["pi"]
    };
    std::env::split_paths(path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|path| path.is_file())
}

fn pi_process(executable: std::path::PathBuf, windows: bool) -> ProcessCommand {
    if windows
        && executable.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
    {
        let mut command = ProcessCommand::new("cmd.exe");
        command.arg("/D").arg("/S").arg("/C").arg(format!(
            "\"\"{}\" --mode rpc --no-session\"",
            executable.display()
        ));
        return command;
    }

    let mut command = ProcessCommand::new(executable);
    command.args(["--mode", "rpc", "--no-session"]);
    command
}

fn connect_with_command(mut process: ProcessCommand, events: Sender<Event>) -> Sender<Command> {
    let (commands_tx, commands_rx) = mpsc::channel();
    thread::Builder::new()
        .name("whisperstream-pi-rpc".into())
        .spawn(move || {
            if let Err(message) = run(&mut process, commands_rx, &events) {
                let _ = events.send(Event::Error {
                    session_id: None,
                    message,
                });
            }
        })
        .expect("starting Pi RPC client");
    commands_tx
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
        .map_err(|e| format!("Could not start Pi RPC: {e}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Pi stdin unavailable".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Pi stdout unavailable".to_string())?;
    let (out_tx, out_rx) = mpsc::channel::<Value>();
    let (in_tx, in_rx) = mpsc::channel::<Value>();
    thread::spawn(move || {
        let mut writer = BufWriter::new(stdin);
        while let Ok(value) = out_rx.recv() {
            if writeln!(writer, "{value}")
                .and_then(|_| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                if in_tx.send(value).is_err() {
                    break;
                }
            }
        }
    });
    let mut ack = None;
    let result = match session_loop(&mut child, commands, &out_tx, &in_rx, events, &mut ack) {
        Err(message) if message == "Pi disconnected by the user." => {
            let _ = events.send(Event::Disconnected);
            Ok(())
        }
        other => other,
    };
    drop(out_tx);
    if result.is_ok() {
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < until {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    if let Some(done) = ack {
        let _ = done.send(());
    }
    result
}

fn session_loop(
    child: &mut Child,
    commands: Receiver<Command>,
    outgoing: &Sender<Value>,
    incoming: &Receiver<Value>,
    events: &Sender<Event>,
    disconnect_ack: &mut Option<Sender<()>>,
) -> Result<(), String> {
    outgoing
        .send(json!({"id":"ws-state","type":"get_state"}))
        .map_err(|e| e.to_string())?;
    let state = wait_response(
        child,
        incoming,
        &commands,
        disconnect_ack,
        events,
        "ws-state",
    )?;
    if state["success"] != true {
        return Err(format!(
            "Pi could not report its session: {}",
            state["error"]
        ));
    }
    let session_id = state
        .pointer("/data/sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "Pi did not return a session ID".to_string())?
        .to_string();
    let _ = events.send(Event::Connected {
        session_id: session_id.clone(),
    });
    let mut next_id = 1_u64;
    let mut active = false;
    let mut final_reply = None;
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("Pi RPC exited.".into());
        }
        match commands.try_recv() {
            Ok(Command::Disconnect(done)) => {
                *disconnect_ack = Some(done);
                let _ = events.send(Event::Disconnected);
                return Ok(());
            }
            Ok(Command::Send(text)) if !active && !text.trim().is_empty() => {
                let id = format!("ws-prompt-{next_id}");
                next_id += 1;
                outgoing
                    .send(json!({"id":id,"type":"prompt","message":text}))
                    .map_err(|e| e.to_string())?;
                active = true;
                final_reply = None;
                let _ = events.send(Event::Working {
                    session_id: session_id.clone(),
                });
            }
            Ok(Command::Send(_)) => {
                let _ = events.send(Event::Error {
                    session_id: Some(session_id.clone()),
                    message: "Pi is busy; the draft remains available.".into(),
                });
            }
            Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => {}
        }
        match incoming.recv_timeout(Duration::from_millis(40)) {
            Ok(value)
                if value["type"] == "message_end"
                    && value.pointer("/message/role").and_then(Value::as_str)
                        == Some("assistant") =>
            {
                final_reply = value
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .map(|content| {
                        content
                            .iter()
                            .filter(|part| part["type"] == "text")
                            .filter_map(|part| part["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("")
                    });
            }
            Ok(value) if value["type"] == "agent_settled" && active => {
                let reply = final_reply.take().filter(|text| !text.trim().is_empty());
                let _ = events.send(Event::Done {
                    session_id: session_id.clone(),
                    reply,
                });
                active = false;
            }
            Ok(value) if value["type"] == "agent_start" => {
                active = true;
                let _ = events.send(Event::Working {
                    session_id: session_id.clone(),
                });
            }
            Ok(value)
                if value["type"] == "response"
                    && value["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("ws-prompt-"))
                    && value["success"] == false =>
            {
                active = false;
                let _ = events.send(Event::Error {
                    session_id: Some(session_id.clone()),
                    message: format!("Pi rejected the draft: {}", value["error"]),
                });
            }
            Ok(value)
                if value["type"] == "agent_end"
                    && value["messages"]
                        .as_array()
                        .is_some_and(|items| items.iter().any(|m| m["stopReason"] == "error")) =>
            {
                let _ = events.send(Event::Error {
                    session_id: Some(session_id.clone()),
                    message: "Pi reported an agent error.".into(),
                });
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("Pi RPC closed its output.".into()),
        }
    }
}

fn wait_response(
    child: &mut Child,
    incoming: &Receiver<Value>,
    commands: &Receiver<Command>,
    disconnect_ack: &mut Option<Sender<()>>,
    events: &Sender<Event>,
    id: &str,
) -> Result<Value, String> {
    let began = std::time::Instant::now();
    loop {
        match incoming.recv_timeout(Duration::from_millis(50)) {
            Ok(value) if value["type"] == "response" && value["id"] == id => return Ok(value),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {
                match commands.try_recv() {
                    Ok(Command::Disconnect(done)) => {
                        *disconnect_ack = Some(done);
                        return Err("Pi disconnected by the user.".into());
                    }
                    Ok(Command::Send(_)) => {
                        let _ = events.send(Event::Error {
                            session_id: None,
                            message: "Pi is starting; the draft remains available.".into(),
                        });
                    }
                    Err(TryRecvError::Disconnected) => return Err("Pi connection closed.".into()),
                    Err(TryRecvError::Empty) => {}
                }
                if began.elapsed() > Duration::from_secs(30) {
                    return Err("Pi timed out waiting for a response.".into());
                }
                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                    return Err("Pi RPC exited.".into());
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Err("Pi RPC closed its output.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Event, connect_with_command, find_executable, pi_process};
    use std::{
        ffi::OsStr,
        fs,
        process::Command as ProcessCommand,
        sync::mpsc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn windows_finds_npm_pi_cmd_shims() {
        let root =
            std::env::temp_dir().join(format!("whisperstream-pi-path-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("pi.cmd"), "@echo off\r\n").unwrap();
        let found = find_executable(root.as_os_str(), true).unwrap();
        assert_eq!(found.file_name(), Some(OsStr::new("pi.cmd")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fixture_child() {
        if std::env::var_os("WHISPERSTREAM_PI_FIXTURE_CHILD").is_none() {
            return;
        }
        use std::io::{self, BufRead, Write};
        for line in io::stdin().lock().lines().flatten() {
            if line.contains("get_state") {
                println!(
                    r#"{{"id":"ws-state","type":"response","success":true,"data":{{"sessionId":"fixture-pi-session"}}}}"#
                );
            } else if line.contains("prompt") && line.contains("edited instruction") {
                println!(
                    r#"{{"id":"ws-prompt-1","type":"response","success":true,"command":"prompt","data":{{"disposition":"started"}}}}"#
                );
                println!(r#"{{"type":"agent_start"}}"#);
                println!(
                    r#"{{"type":"message_end","message":{{"role":"assistant","content":[{{"type":"text","text":"fixture reply"}}]}}}}"#
                );
                println!(r#"{{"type":"agent_settled","aborted":false}}"#);
                let _ = io::stdout().flush();
            }
        }
    }

    #[test]
    fn managed_rpc_round_trip_routes_the_edited_prompt_and_final_reply() {
        let mut process = ProcessCommand::new(std::env::current_exe().unwrap());
        process
            .args(["--exact", "pi::tests::fixture_child", "--nocapture"])
            .env("WHISPERSTREAM_PI_FIXTURE_CHILD", "1");
        let (tx, rx) = mpsc::channel();
        let commands = connect_with_command(process, tx);
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Connected { session_id } => assert_eq!(session_id, "fixture-pi-session"),
            e => panic!("{e:?}"),
        }
        commands
            .send(Command::Send("edited instruction".into()))
            .unwrap();
        let mut saw_working = false;
        loop {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Working { session_id } => {
                    assert_eq!(session_id, "fixture-pi-session");
                    saw_working = true;
                }
                Event::Done { session_id, reply } => {
                    assert!(saw_working);
                    assert_eq!(session_id, "fixture-pi-session");
                    assert_eq!(reply.as_deref(), Some("fixture reply"));
                    break;
                }
                other => panic!("unexpected fixture event: {other:?}"),
            }
        }
        let (done_tx, done_rx) = mpsc::channel();
        commands.send(Command::Disconnect(done_tx)).unwrap();
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn windows_npm_pi_cmd_shim_runs_the_managed_rpc_session() {
        if !cfg!(windows) {
            return;
        }
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("whisperstream pi shim & fixture-{unique}"));
        fs::create_dir_all(&root).unwrap();
        let shim = root.join("pi.cmd");
        let test_exe = std::env::current_exe().unwrap();
        fs::write(
            &shim,
            format!(
                "@echo off\r\nset WHISPERSTREAM_PI_FIXTURE_CHILD=1\r\n\"{}\" --exact pi::tests::fixture_child --nocapture\r\n",
                test_exe.display()
            ),
        )
        .unwrap();
        let executable = find_executable(root.as_os_str(), true).unwrap();
        assert_eq!(executable, shim);
        let process = pi_process(executable, true);
        let (tx, rx) = mpsc::channel();
        let commands = connect_with_command(process, tx);
        match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            Event::Connected { session_id } => assert_eq!(session_id, "fixture-pi-session"),
            event => panic!("{event:?}"),
        }
        commands
            .send(Command::Send("edited instruction".into()))
            .unwrap();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Done { reply, .. } => {
                    assert_eq!(reply.as_deref(), Some("fixture reply"));
                    break;
                }
                Event::Working { .. } => {}
                event => panic!("{event:?}"),
            }
        }
        let (done_tx, done_rx) = mpsc::channel();
        commands.send(Command::Disconnect(done_tx)).unwrap();
        done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
