//! App-owned Codex App Server sessions over stdio. Sandbox and approval policy remain
//! at Codex's configured defaults; requests are answered only after an explicit UI choice.

use std::{
    collections::{HashMap, VecDeque},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    process::{Child, Command as ProcessCommand, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread,
    time::Duration,
};

use serde_json::{Value, json};

#[derive(Debug)]
pub enum Event {
    Connected {
        thread_id: String,
    },
    Working {
        thread_id: String,
    },
    Done {
        thread_id: String,
        reply: Option<String>,
    },
    ApprovalRequired {
        thread_id: String,
        request_id: Value,
        kind: String,
        summary: String,
    },
    UserInputRequired {
        thread_id: String,
        summary: String,
    },
    Error {
        thread_id: Option<String>,
        message: String,
    },
    Disconnected,
}

#[derive(Debug)]
pub enum Command {
    Send(String),
    ResolveApproval {
        request_id: Value,
        decision: &'static str,
    },
    CancelTurn,
    Disconnect(Sender<()>),
}

pub fn connect(project: &Path, events: Sender<Event>) -> Result<Sender<Command>, String> {
    if !project.is_absolute() || !project.is_dir() {
        return Err(
            "Choose an existing absolute project folder before connecting to Codex.".into(),
        );
    }
    let cwd = project.to_string_lossy().into_owned();
    let mut process = ProcessCommand::new(codex_executable());
    process.args(["app-server", "--stdio"]).current_dir(project);
    Ok(connect_with_command(process, events, cwd))
}

fn codex_executable() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join(if cfg!(windows) { "codex.exe" } else { "codex" }))
        .find(|path| path.is_file())
        .or_else(|| {
            [
                PathBuf::from("/opt/homebrew/bin/codex"),
                PathBuf::from("/usr/local/bin/codex"),
            ]
            .into_iter()
            .find(|path| path.is_file())
        })
        .unwrap_or_else(|| PathBuf::from("codex"))
}

fn connect_with_command(
    mut process: ProcessCommand,
    events: Sender<Event>,
    cwd: String,
) -> Sender<Command> {
    let (commands_tx, commands_rx) = mpsc::channel();
    thread::Builder::new()
        .name("whisperstream-codex-server".into())
        .spawn(move || {
            if let Err(message) = run(&mut process, commands_rx, &events, &cwd) {
                let _ = events.send(Event::Error {
                    thread_id: None,
                    message,
                });
            }
        })
        .expect("starting Codex App Server client");
    commands_tx
}

fn run(
    process: &mut ProcessCommand,
    commands: Receiver<Command>,
    events: &Sender<Event>,
    cwd: &str,
) -> Result<(), String> {
    let mut child = process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start Codex App Server: {e}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Codex stdin unavailable".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Codex stdout unavailable".to_string())?;
    let (outgoing_tx, outgoing_rx) = mpsc::channel::<Value>();
    let (incoming_tx, incoming_rx) = mpsc::channel::<Value>();

    thread::spawn(move || {
        let mut writer = BufWriter::new(stdin);
        while let Ok(message) = outgoing_rx.recv() {
            if writeln!(writer, "{message}")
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
            if let Ok(message) = serde_json::from_str::<Value>(&line) {
                if incoming_tx.send(message).is_err() {
                    break;
                }
            }
        }
    });

    let mut disconnect_ack = None;
    let result = session_loop(
        &mut child,
        commands,
        &outgoing_tx,
        &incoming_rx,
        events,
        &mut disconnect_ack,
        cwd,
    );
    let _ = child.kill();
    let _ = child.wait();
    if let Some(ack) = disconnect_ack {
        let _ = ack.send(());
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
    cwd: &str,
) -> Result<(), String> {
    let mut deferred = VecDeque::new();
    request(
        outgoing,
        incoming,
        &commands,
        &mut deferred,
        disconnect_ack,
        events,
        None,
        1,
        "initialize",
        json!({
            "clientInfo": { "name": "whisperstream", "title": "Whisperstream", "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;
    outgoing
        .send(json!({ "jsonrpc": "2.0", "method": "initialized" }))
        .map_err(|e| e.to_string())?;
    let started = request(
        outgoing,
        incoming,
        &commands,
        &mut deferred,
        disconnect_ack,
        events,
        None,
        2,
        "thread/start",
        json!({ "cwd": cwd }),
    )?;
    let thread_id = started
        .pointer("/result/thread/id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Codex did not return a thread ID".to_string())?
        .to_string();
    let _ = events.send(Event::Connected {
        thread_id: thread_id.clone(),
    });

    let mut next_id = 3_u64;
    let mut active_turn: Option<String> = None;
    let mut final_reply: Option<String> = None;
    let mut pending_approvals = HashMap::<String, (String, String)>::new();
    let mut started_items = HashMap::<String, Value>::new();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("Codex App Server exited.".into());
        }
        let command = deferred
            .pop_front()
            .map(Ok)
            .unwrap_or_else(|| commands.try_recv());
        match command {
            Ok(Command::Disconnect(ack)) => {
                *disconnect_ack = Some(ack);
                let _ = events.send(Event::Disconnected);
                return Ok(());
            }
            Ok(Command::Send(text)) => {
                if active_turn.is_some() {
                    let _ = events.send(Event::Error {
                        thread_id: Some(thread_id.clone()),
                        message: "Codex is still working on the current turn.".into(),
                    });
                    continue;
                }
                if text.trim().is_empty() {
                    continue;
                }
                final_reply = None;
                let response = request(
                    outgoing,
                    incoming,
                    &commands,
                    &mut deferred,
                    disconnect_ack,
                    events,
                    Some(thread_id.as_str()),
                    next_id,
                    "turn/start",
                    json!({
                        "threadId": thread_id,
                        "input": [{ "type": "text", "text": text }]
                    }),
                )?;
                next_id += 1;
                let turn_id = response
                    .pointer("/result/turn/id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Codex did not return a turn ID.".to_string())?
                    .to_string();
                active_turn = Some(turn_id);
                let _ = events.send(Event::Working {
                    thread_id: thread_id.clone(),
                });
            }
            Ok(Command::ResolveApproval {
                request_id,
                decision,
            }) => {
                let key = request_id.to_string();
                let Some((approval_thread, approval_turn)) = pending_approvals.remove(&key) else {
                    continue;
                };
                if approval_thread != thread_id
                    || active_turn.as_deref() != Some(approval_turn.as_str())
                {
                    continue;
                }
                outgoing
                    .send(json!({
                        "jsonrpc": "2.0", "id": request_id, "result": { "decision": decision }
                    }))
                    .map_err(|e| e.to_string())?;
            }
            Ok(Command::CancelTurn) => {
                if let Some(turn_id) = active_turn.as_deref() {
                    outgoing.send(json!({"jsonrpc":"2.0","id":next_id,"method":"turn/interrupt","params":{"threadId":thread_id,"turnId":turn_id}})).map_err(|e| e.to_string())?;
                    next_id += 1;
                }
            }
            Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => {}
        }
        match incoming.recv_timeout(Duration::from_millis(40)) {
            Ok(message) => {
                let method = message
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if method == "item/started" {
                    let params = &message["params"];
                    if params["threadId"].as_str() == Some(&thread_id) {
                        if let Some(item_id) = params.pointer("/item/id").and_then(Value::as_str) {
                            started_items.insert(item_id.to_string(), params["item"].clone());
                        }
                    }
                } else if method == "item/completed" {
                    let params = &message["params"];
                    if params["threadId"].as_str() != Some(&thread_id)
                        || active_turn.as_deref() != params["turnId"].as_str()
                    {
                        continue;
                    }
                    if let Some(reply) = final_message(&params["item"]) {
                        final_reply = Some(reply);
                    }
                } else if method == "turn/completed" {
                    let params = &message["params"];
                    let got_thread = params["threadId"].as_str().unwrap_or_default();
                    let turn = &params["turn"];
                    let got_turn = turn["id"].as_str().unwrap_or_default();
                    if got_thread != thread_id || active_turn.as_deref() != Some(got_turn) {
                        continue;
                    }
                    pending_approvals.retain(|_, (_, approval_turn)| approval_turn != got_turn);
                    let status = turn["status"].as_str().unwrap_or_default();
                    if status != "completed" {
                        let error = turn["error"].to_string();
                        let _ = events.send(Event::Error {
                            thread_id: Some(thread_id.clone()),
                            message: format!("Codex turn {status}: {error}"),
                        });
                    } else {
                        let reply = final_reply.take();
                        let _ = events.send(Event::Done {
                            thread_id: thread_id.clone(),
                            reply,
                        });
                    }
                    active_turn = None;
                } else if method == "item/commandExecution/requestApproval"
                    || method == "item/fileChange/requestApproval"
                {
                    let params = &message["params"];
                    let Some(turn_id) = params["turnId"].as_str() else {
                        continue;
                    };
                    if params["threadId"].as_str() != Some(&thread_id)
                        || active_turn.as_deref() != Some(turn_id)
                    {
                        continue;
                    }
                    let kind = if method.contains("commandExecution") {
                        "Command approval"
                    } else {
                        "File change approval"
                    }
                    .to_string();
                    let item = params["itemId"]
                        .as_str()
                        .and_then(|id| started_items.get(id));
                    let summary = params["command"]
                        .as_str()
                        .or_else(|| item.and_then(|i| i["command"].as_str()))
                        .or_else(|| params["reason"].as_str())
                        .or_else(|| item.and_then(|i| i["reason"].as_str()))
                        .or_else(|| item.and_then(|i| i["path"].as_str()))
                        .map(|preview| {
                            let cwd = params["cwd"]
                                .as_str()
                                .or_else(|| item.and_then(|i| i["cwd"].as_str()));
                            cwd.map(|cwd| format!("{preview} (in {cwd})"))
                                .unwrap_or_else(|| preview.to_string())
                        })
                        .unwrap_or_default();
                    let request_id = message["id"].clone();
                    pending_approvals.insert(
                        request_id.to_string(),
                        (thread_id.clone(), turn_id.to_string()),
                    );
                    let _ = events.send(Event::ApprovalRequired {
                        thread_id: thread_id.clone(),
                        request_id,
                        kind,
                        summary,
                    });
                } else if method == "item/tool/requestUserInput" {
                    let params = &message["params"];
                    if params["threadId"].as_str() != Some(&thread_id)
                        || active_turn.as_deref() != params["turnId"].as_str()
                    {
                        continue;
                    }
                    let summary = params["questions"]
                        .as_array()
                        .map(|questions| {
                            questions
                                .iter()
                                .map(|q| {
                                    let title = q["question"]
                                        .as_str()
                                        .or_else(|| q["header"].as_str())
                                        .unwrap_or("Codex asks for input");
                                    let options = q["options"]
                                        .as_array()
                                        .map(|items| {
                                            items
                                                .iter()
                                                .filter_map(Value::as_str)
                                                .collect::<Vec<_>>()
                                                .join(" / ")
                                        })
                                        .unwrap_or_default();
                                    if options.is_empty() {
                                        title.to_string()
                                    } else {
                                        format!("{title} [{options}]")
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();
                    let _ = events.send(Event::UserInputRequired {
                        thread_id: thread_id.clone(),
                        summary,
                    });
                } else if message.get("id").is_some() && message.get("method").is_some() {
                    let _ = events.send(Event::Error {
                        thread_id: Some(thread_id.clone()),
                        message: format!("Codex requested a decision ({method}); handle it in Codex. Whisperstream did not approve it."),
                    });
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Codex App Server closed its output.".into());
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn final_message(item: &Value) -> Option<String> {
    (item["type"] == "agentMessage"
        && (item.get("phase").is_none() || item["phase"] == "final_answer"))
        .then(|| item["text"].as_str().map(str::to_string))
        .flatten()
        .filter(|text| !text.trim().is_empty())
}

fn request(
    outgoing: &Sender<Value>,
    incoming: &Receiver<Value>,
    commands: &Receiver<Command>,
    deferred: &mut VecDeque<Command>,
    disconnect_ack: &mut Option<Sender<()>>,
    _events: &Sender<Event>,
    _thread_id: Option<&str>,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    outgoing
        .send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
        .map_err(|e| e.to_string())?;
    let began = std::time::Instant::now();
    loop {
        let message = match incoming.recv_timeout(Duration::from_millis(50)) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => {
                loop {
                    match commands.try_recv() {
                        Ok(Command::Disconnect(ack)) => {
                            *disconnect_ack = Some(ack);
                            return Err("Codex disconnected by the user.".into());
                        }
                        Ok(command) => deferred.push_back(command),
                        Err(_) => break,
                    }
                }
                if began.elapsed() >= Duration::from_secs(30) {
                    return Err(format!("Codex timed out while handling {method}."));
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Codex App Server closed its output.".into());
            }
        };
        if message["id"].as_u64() == Some(id) {
            if let Some(error) = message.get("error") {
                return Err(format!("Codex {method} failed: {error}"));
            }
            return Ok(message);
        }
        if message.get("id").is_some() && message.get("method").is_some() {
            return Err(format!(
                "Codex requires a decision before {method}; no approval was sent."
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Event, connect_with_command};
    use serde_json::json;
    use std::{process::Command as ProcessCommand, sync::mpsc, time::Duration};

    const THREAD: &str = "fixture-thread-1";

    #[cfg(unix)]
    #[test]
    fn stdio_round_trip_routes_edited_text_to_the_started_thread() {
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}' ;;
    *'"method":"initialized"'*) ;;
    *'"method":"thread/start"'*) printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"thread":{"id":"fixture-thread-1"}}}' ;;
    *'"method":"turn/start"'*)
      case "$line" in
        *'edited instruction'*'"threadId":"fixture-thread-1"'*)
          printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"turn":{"id":"fixture-turn-1","status":"inProgress","items":[]}}}'
          printf '%s\n' '{"jsonrpc":"2.0","id":"approval-fixture","method":"item/commandExecution/requestApproval","params":{"threadId":"fixture-thread-1","turnId":"fixture-turn-1","itemId":"fixture-item","startedAtMs":1,"command":"synthetic command"}}'
          IFS= read -r decision
          case "$decision" in
            *'"id":"approval-fixture"'*'"decision":"accept"'*) ;;
            *) exit 4 ;;
          esac
          printf '%s\n' '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"another-thread","turn":{"id":"fixture-turn-1","status":"completed","items":[{"type":"agentMessage","phase":"final_answer","text":"wrong thread"}]}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"completedAtMs":3,"threadId":"fixture-thread-1","turnId":"fixture-turn-1","item":{"type":"agentMessage","text":"delivered to fixture-thread-1: edited instruction"}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"fixture-thread-1","turn":{"id":"fixture-turn-1","status":"completed","items":[]}}}'
          ;;
        *) printf '%s\n' '{"jsonrpc":"2.0","id":3,"error":{"message":"wrong thread or text"}}' ;;
      esac
      ;;
  esac
done
"#;
        let mut process = ProcessCommand::new("sh");
        process.args(["-c", script]);
        let (events_tx, events_rx) = mpsc::channel();
        let commands = connect_with_command(
            process,
            events_tx,
            std::env::current_dir()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
        let thread_id = match events_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Connected { thread_id } => thread_id,
            other => panic!("expected connected event, got {other:?}"),
        };
        assert_eq!(thread_id, THREAD);
        commands
            .send(Command::Send("edited instruction".into()))
            .unwrap();
        loop {
            match events_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Working { thread_id } => assert_eq!(thread_id, THREAD),
                Event::ApprovalRequired {
                    thread_id,
                    request_id,
                    kind,
                    summary,
                } => {
                    assert_eq!(thread_id, THREAD);
                    assert_eq!(request_id, json!("approval-fixture"));
                    assert_eq!(kind, "Command approval");
                    assert_eq!(summary, "synthetic command");
                    commands
                        .send(Command::ResolveApproval {
                            request_id,
                            decision: "accept",
                        })
                        .unwrap();
                }
                Event::Done { thread_id, reply } => {
                    assert_eq!(thread_id, THREAD);
                    assert_eq!(
                        reply.as_deref(),
                        Some("delivered to fixture-thread-1: edited instruction")
                    );
                    break;
                }
                Event::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
        let (ack_tx, ack_rx) = mpsc::channel();
        commands.send(Command::Disconnect(ack_tx)).unwrap();
        ack_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn cross_platform_fixture_child() {
        if std::env::var_os("WHISPERSTREAM_CODEX_FIXTURE_CHILD").is_none() {
            return;
        }
        use std::io::{self, BufRead, Write};
        for line in io::stdin().lock().lines().flatten() {
            if line.contains("initialize") {
                println!(r#"{{"jsonrpc":"2.0","id":1,"result":{{}}}}"#);
            } else if line.contains("thread/start") {
                assert!(line.contains("\"cwd\":"));
                println!(
                    r#"{{"jsonrpc":"2.0","id":2,"result":{{"thread":{{"id":"fixture-thread-1"}}}}}}"#
                );
            } else if line.contains("turn/start") {
                assert!(line.contains("edited instruction") && line.contains("fixture-thread-1"));
                println!(
                    r#"{{"jsonrpc":"2.0","id":3,"result":{{"turn":{{"id":"fixture-turn-1","status":"inProgress","items":[]}}}}}}"#
                );
                println!(
                    r#"{{"jsonrpc":"2.0","method":"item/completed","params":{{"completedAtMs":3,"threadId":"fixture-thread-1","turnId":"fixture-turn-1","item":{{"type":"agentMessage","text":"fixture final answer"}}}}}}"#
                );
                println!(
                    r#"{{"jsonrpc":"2.0","method":"turn/completed","params":{{"threadId":"fixture-thread-1","turn":{{"id":"fixture-turn-1","status":"completed","items":[]}}}}}}"#
                );
            }
            let _ = io::stdout().flush();
        }
    }

    #[test]
    fn app_server_fake_process_round_trip_runs_on_windows_and_unix() {
        let mut process = ProcessCommand::new(std::env::current_exe().unwrap());
        process
            .args([
                "--exact",
                "codex::tests::cross_platform_fixture_child",
                "--nocapture",
            ])
            .env("WHISPERSTREAM_CODEX_FIXTURE_CHILD", "1");
        let (events_tx, events_rx) = mpsc::channel();
        let cwd = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let commands = connect_with_command(process, events_tx, cwd);
        assert!(
            matches!(events_rx.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Connected { thread_id } if thread_id == THREAD)
        );
        commands
            .send(Command::Send("edited instruction".into()))
            .unwrap();
        loop {
            match events_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Working { thread_id } => assert_eq!(thread_id, THREAD),
                Event::Done { thread_id, reply } => {
                    assert_eq!(thread_id, THREAD);
                    assert_eq!(reply.as_deref(), Some("fixture final answer"));
                    break;
                }
                Event::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
        let (ack_tx, ack_rx) = mpsc::channel();
        commands.send(Command::Disconnect(ack_tx)).unwrap();
        ack_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }
}
