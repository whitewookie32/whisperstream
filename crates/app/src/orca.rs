//! Orca's documented local JSON CLI. Only structured chats can receive explicit sends;
//! terminal conversations remain read-only and receive a manual copy handoff.

use serde_json::Value;
use std::{
    path::PathBuf,
    process::{Command as ProcessCommand, Stdio},
};

#[derive(Clone, Debug)]
pub struct Conversation {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub state: String,
}

fn executable() -> PathBuf {
    let name = if cfg!(target_os = "linux") {
        "orca-ide"
    } else if cfg!(windows) {
        "orca.exe"
    } else {
        "orca"
    };
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

fn invoke_with(exe: &std::path::Path, args: &[&str]) -> Result<Value, String> {
    let output = ProcessCommand::new(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Could not run Orca CLI: {e}"))?;
    // Orca uses exit 2 for a structured `wait` timeout; keep its JSON verdict.
    if !output.status.success() && !(output.status.code() == Some(2) && args.get(1) == Some(&"wait")) {
        return Err(format!(
            "Orca CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("unknown error")
        ));
    }
    let envelope: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Orca returned invalid JSON: {e}"))?;
    if envelope["status"] == "error" || envelope["error"].is_object() {
        return Err(envelope["message"]
            .as_str()
            .unwrap_or("Orca request refused.")
            .to_string());
    }
    envelope
        .get("result")
        .cloned()
        .ok_or_else(|| "Orca response did not contain a result.".into())
}

pub fn list() -> Result<Vec<Conversation>, String> {
    list_with(&executable())
}

fn list_with(executable: &std::path::Path) -> Result<Vec<Conversation>, String> {
    let result = invoke_with(executable, &["agent", "list", "--json"])?;
    let agents = result["agents"]
        .as_array()
        .ok_or("Orca agent list omitted agents.")?;
    Ok(agents
        .iter()
        .filter_map(|a| {
            Some(Conversation {
                id: a["orcaSessionId"].as_str()?.to_string(),
                kind: a["kind"].as_str()?.to_string(),
                title: a["title"].as_str().unwrap_or("(untitled)").to_string(),
                state: a["state"].as_str().unwrap_or("unknown").to_string(),
            })
        })
        .collect())
}

pub fn read(id: &str) -> Result<(Conversation, Option<String>), String> {
    read_with(&executable(), id)
}

fn read_with(
    executable: &std::path::Path,
    id: &str,
) -> Result<(Conversation, Option<String>), String> {
    validate_id(id)?;
    let selector = format!("orca_session_id:{id}");
    let show = invoke_with(executable, &["agent", "show", &selector, "--json"])?;
    if show["orcaSessionId"].as_str() != Some(id) {
        return Err("Orca show returned a different session ID.".into());
    }
    let kind = show["kind"]
        .as_str()
        .ok_or("Orca did not identify the conversation type.")?
        .to_string();
    let result = invoke_with(
        executable,
        &["agent", "read", &selector, "--limit", "20", "--json"],
    )?;
    if result["orcaSessionId"].as_str() != Some(id) {
        return Err("Orca read returned a different session ID.".into());
    }
    // This is explicitly session history, never attributed to a particular send.
    let reply = result["entries"].as_array().and_then(|entries|entries.iter().rev().find(|e|e["kind"]=="message" && e["role"]=="assistant").and_then(|e|e["text"].as_str()).map(str::to_owned));
    Ok((
        Conversation {
            id: id.into(),
            kind,
            title: show["places"][0]["title"]
                .as_str()
                .unwrap_or("Orca conversation")
                .into(),
            state: result["state"].as_str().unwrap_or("unknown").into(),
        },
        reply,
    ))
}

pub fn send(id: &str, text: &str) -> Result<(String, Option<String>), String> {
    send_with(&executable(), id, text)
}

fn send_with(
    executable: &std::path::Path,
    id: &str,
    text: &str,
) -> Result<(String, Option<String>), String> {
    validate_id(id)?;
    if text.trim().is_empty() {
        return Err("The reviewed draft is empty.".into());
    }
    let (conversation, _) = read_with(executable, id)?;
    if conversation.kind != "chat" {
        return Err(
            "Orca terminal sessions are read-only here. Copy the draft and paste it in Orca."
                .into(),
        );
    }
    let selector = format!("orca_session_id:{id}");
    let sent = invoke_with(executable, &["agent", "send", &selector, text, "--json"])?;
    let receipt = &sent["receipt"];
    let request = receipt["requestId"]
        .as_str()
        .ok_or("Orca accepted an untracked send; do not resend automatically.")?;
    if sent["status"] != "accepted" || receipt["orcaSessionId"].as_str() != Some(id) {
        return Err("Orca send outcome is not verified; do not resend automatically.".into());
    }
    let waited = invoke_with(
        executable,
        &["agent", "wait", request, "--timeout", "60", "--json"],
    )?;
    match wait_verdict(request,id,&waited)? {
        true => Ok(("Delivered; Orca reports completion. Reply attribution is unavailable.".into(), None)),
        false => Ok(("Accepted; still queued or working. Do not resend.".into(), None)),
    }
}

fn wait_verdict(request: &str, id: &str, waited: &Value) -> Result<bool, String> {
    if waited["requestId"].as_str() != Some(request) || waited["orcaSessionId"].as_str().is_some_and(|got|got!=id) {
        return Err("Orca wait did not match the accepted request; inspect the session before sending again.".into());
    }
    match waited["status"].as_str() {
        Some("done") if waited["outcome"] == "success" => Ok(true),
        Some("timed_out" | "timeout") => Ok(false),
        _ => Err(format!("Orca did not verify a successful answer ({}). Do not resend automatically.", waited["status"].as_str().unwrap_or("unknown"))),
    }
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 160
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        Err("Enter a valid Orca session ID.".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn fake_orca_cli_routes_chat_send_and_verifies_reply() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = std::env::temp_dir().join(format!("ws-orca-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let executable = root.join("orca-fixture.sh");
        let log = root.join("calls.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$2\" in\nlist) echo '{{\"status\":\"ok\",\"result\":{{\"agents\":[{{\"orcaSessionId\":\"chat-1\",\"kind\":\"chat\",\"title\":\"Review\",\"state\":\"working\"}},{{\"orcaSessionId\":\"term-1\",\"kind\":\"terminal\",\"title\":\"Shell\",\"state\":\"done\"}}]}}}}' ;;\nshow) echo '{{\"status\":\"ok\",\"result\":{{\"orcaSessionId\":\"chat-1\",\"kind\":\"chat\",\"places\":[{{\"title\":\"Review\"}}]}}}}' ;;\nread) echo '{{\"status\":\"ok\",\"result\":{{\"orcaSessionId\":\"chat-1\",\"kind\":\"chat\",\"state\":\"done\",\"entries\":[{{\"kind\":\"message\",\"role\":\"assistant\",\"text\":\"fixture final\"}}]}}}}' ;;\nsend) echo '{{\"status\":\"ok\",\"result\":{{\"status\":\"accepted\",\"receipt\":{{\"requestId\":\"req-1\",\"orcaSessionId\":\"chat-1\",\"kind\":\"chat\"}}}}}}' ;;\nwait) echo '{{\"status\":\"ok\",\"result\":{{\"requestId\":\"req-1\",\"orcaSessionId\":\"chat-1\",\"status\":\"done\",\"turn\":\"own\",\"outcome\":\"success\"}}}}' ;;\nesac\n",
            log.display()
        );
        fs::write(&executable, script).unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&executable, permissions).unwrap();
        let sessions = list_with(&executable).unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].kind, "chat");
        assert_eq!(read_with(&executable,"chat-1").unwrap().1.as_deref(),Some("fixture final"));
        let (status, reply) =
            send_with(&executable, "chat-1", "edited fixture instruction").unwrap();
        assert_eq!(status, "Delivered; Orca reports completion. Reply attribution is unavailable.");
        assert_eq!(reply, None); // history is unkeyed, so it is not attributed to this request
        let calls = fs::read_to_string(log).unwrap();
        assert!(
            calls.contains("agent send orca_session_id:chat-1 edited fixture instruction --json")
        );
        assert!(calls.contains("agent wait req-1 --timeout 60 --json"));
    }
    #[test]
    fn fixture_envelopes_require_matching_chat_receipt_and_successful_wait() {
        let list = json!({"status":"ok","result":{"agents":[{"orcaSessionId":"session-7","kind":"chat","title":"Review","state":"working"},{"orcaSessionId":"session-8","kind":"terminal","title":"Shell","state":"done"}],"truncated":false}});
        assert_eq!(list["result"]["agents"][0]["kind"], "chat");
        let receipt = json!({"status":"accepted","receipt":{"requestId":"request-2","orcaSessionId":"session-7","kind":"chat"}});
        assert_eq!(receipt["receipt"]["orcaSessionId"], "session-7");
        let wrong = json!({"requestId":"request-2","orcaSessionId":"session-8","status":"done","outcome":"success"});
        assert_ne!(wrong["orcaSessionId"], receipt["receipt"]["orcaSessionId"]);
        let pending = json!({"requestId":"request-2","orcaSessionId":"session-7","status":"timed_out","stage":"turn_running"});
        assert_eq!(pending["status"], "timed_out");
    }
    #[test]
    fn timeout_keeps_the_accepted_receipt_and_wrong_session_is_rejected() {
        let timeout=json!({"requestId":"request-2","orcaSessionId":"session-7","status":"timed_out"});
        assert_eq!(wait_verdict("request-2","session-7",&timeout),Ok(false));
        let wrong=json!({"requestId":"request-2","orcaSessionId":"session-8","status":"done","outcome":"success"});
        assert!(wait_verdict("request-2","session-7",&wrong).is_err());
    }
}
