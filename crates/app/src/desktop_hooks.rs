//! Opt-in, project-local event intake. It records only lifecycle, session/turn IDs and the final
//! message field supplied by documented Stop hooks; it never reads transcript files.

use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub record_id: String,
    pub provider: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub state: String,
    pub reply: Option<String>,
}

pub fn receive(provider: &str, mut input: impl Read) -> Result<(), String> {
    if provider != "codex" && provider != "claude" {
        return Err("Expected provider codex or claude.".into());
    }
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Hook payload is larger than 2 MiB.".into());
    }
    let payload: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid hook JSON: {e}"))?;
    let event = parse(provider, &payload)?;
    let cwd = payload["cwd"].as_str().ok_or("Hook payload omitted cwd.")?;
    let project = Path::new(cwd)
        .canonicalize()
        .map_err(|e| format!("Cannot resolve hook project folder: {e}"))?;
    if !project.is_dir() {
        return Err("Hook cwd is not a project folder.".into());
    }
    let dir = project.join(".whisperstream");
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create project event folder: {e}"))?;
    let spool = dir.join("desktop-agent-events");
    fs::create_dir_all(&spool).map_err(|e| e.to_string())?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let name = format!("{}-{}-{}.json", id, std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let temp = spool.join(format!(".{name}.tmp"));
    let final_path = spool.join(name);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file,&json!({"provider":event.provider,"session_id":event.session_id,"turn_id":event.turn_id,"state":event.state,"reply":event.reply})).map_err(|e|e.to_string())?;
    file.sync_all().map_err(|e|e.to_string())?;
    fs::rename(temp, final_path).map_err(|e|e.to_string())?;
    Ok(())
}

pub fn parse(provider: &str, payload: &Value) -> Result<Event, String> {
    let name = payload["hook_event_name"]
        .as_str()
        .ok_or("Hook event name is missing.")?;
    let state = match (provider, name) {
        ("codex", "UserPromptSubmit") | ("claude", "UserPromptSubmit") => "working",
        ("codex", "Stop") | ("claude", "Stop") => "done",
        ("codex", "Interrupt") => "interrupted",
        ("claude", "StopFailure") => "error",
        _ => return Err("This hook event is outside the supported lifecycle sample.".into()),
    };
    let session_id = payload["session_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("Hook event has no stable session ID.")?
        .to_string();
    let turn_id = payload[if provider == "codex" {
        "turn_id"
    } else {
        "prompt_id"
    }]
    .as_str()
    .map(str::to_owned);
    let reply = if state == "done" || state == "error" {
        payload["last_assistant_message"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    } else {
        None
    };
    Ok(Event {
        record_id: String::new(),
        provider: provider.into(),
        session_id,
        turn_id,
        state: state.into(),
        reply,
    })
}

pub fn event_path(project: &Path) -> PathBuf {
    project
        .join(".whisperstream")
        .join("desktop-agent-events")
}

pub fn baseline_offset(path: &Path) -> u64 {
    fs::read_dir(path).ok().into_iter().flatten().filter_map(Result::ok).filter_map(|e|e.file_name().to_string_lossy().split('-').next()?.parse::<u64>().ok()).max().unwrap_or(0)
}

/// Event files are atomically renamed into place, so readers never observe partial records.
pub fn read_new(path: &Path, offset: u64) -> Result<(u64, Vec<Event>), String> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((offset, Vec::new())),
        Err(e) => return Err(e.to_string()),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e|e.to_string())?.is_file() { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.split('-').next().and_then(|s|s.parse::<u64>().ok()) else { continue; };
        if id > offset { files.push((id, name, entry.path())); }
    }
    files.sort_by_key(|(id, _, _)| *id);
    let mut new_offset = offset;
    let mut events = Vec::new();
    for (id, record_id, file) in files {
        let value: Value = serde_json::from_slice(&fs::read(file).map_err(|e|e.to_string())?).map_err(|e| format!("Invalid local hook event: {e}"))?;
        new_offset = new_offset.max(id);
        let provider = value["provider"].as_str().unwrap_or_default();
        events.push(Event {
            record_id,
            provider: provider.into(),
            session_id: value["session_id"].as_str().unwrap_or_default().into(),
            turn_id: value["turn_id"].as_str().map(str::to_owned),
            state: value["state"].as_str().unwrap_or_default().into(),
            reply: value["reply"].as_str().map(str::to_owned),
        });
    }
    Ok((new_offset, events))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_session_and_turn_are_preserved_without_transcript_access() {
        let codex = json!({"hook_event_name":"Stop","cwd":"/tmp","session_id":"codex-1","turn_id":"turn-9","last_assistant_message":"final"});
        let ev = parse("codex", &codex).unwrap();
        assert_eq!(
            ev,
            Event {
                record_id: String::new(),
                provider: "codex".into(),
                session_id: "codex-1".into(),
                turn_id: Some("turn-9".into()),
                state: "done".into(),
                reply: Some("final".into())
            }
        );
        let claude = json!({"hook_event_name":"StopFailure","cwd":"/tmp","session_id":"claude-2","prompt_id":"prompt-4","last_assistant_message":"API error"});
        assert_eq!(parse("claude", &claude).unwrap().state, "error");
        assert!(
            parse(
                "claude",
                &json!({"hook_event_name":"Stop","last_assistant_message":"unidentified"})
            )
            .is_err()
        );
    }
    #[test]
    fn initial_tail_does_not_replay_old_reply_and_atomic_events_survive_concurrent_writes() {
        let root = std::env::temp_dir().join(format!("ws-hooks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("events");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("1-1-1.json"), br#"{"provider":"codex","session_id":"old","state":"done"}"#).unwrap();
        let offset = baseline_offset(&path);
        assert!(read_new(&path, offset).unwrap().1.is_empty());
        let project = root.canonicalize().unwrap();
        std::thread::scope(|scope| {
            for i in 0..24 {
                let project=project.clone();
                scope.spawn(move|| {
                    let payload=json!({"hook_event_name":"Stop","cwd":project,"session_id":format!("s{i}"),"turn_id":format!("t{i}"),"last_assistant_message":format!("reply-{i}")});
                    receive("codex",payload.to_string().as_bytes()).unwrap();
                });
            }
        });
        let (new_offset,new)=read_new(&event_path(&project),offset).unwrap();
        assert_eq!(new.len(),24);
        assert!(new_offset>offset);
        assert_eq!(new.iter().map(|e|e.session_id.as_str()).collect::<std::collections::HashSet<_>>().len(),24);
        let _=fs::remove_dir_all(root);
    }
    #[test]
    fn absent_spool_is_empty_and_out_of_order_commits_remain_readable() {
        let root=std::env::temp_dir().join(format!("ws-hook-order-{}",std::process::id()));let _=fs::remove_dir_all(&root);
        let spool=root.join("not-created-yet");assert!(read_new(&spool,0).unwrap().1.is_empty());
        fs::create_dir_all(&spool).unwrap();
        fs::write(spool.join("1-0-0.json"),br#"{"provider":"codex","session_id":"older-committed-late","state":"done"}"#).unwrap();
        fs::write(spool.join("3-0-0.json"),br#"{"provider":"codex","session_id":"newer","state":"done"}"#).unwrap();
        let first=read_new(&spool,0).unwrap().1;assert_eq!(first.len(),2);
        fs::write(spool.join("2-0-0.json"),br#"{"provider":"codex","session_id":"older","state":"done"}"#).unwrap();
        let second=read_new(&spool,0).unwrap().1;assert_eq!(second.len(),3);assert!(second.iter().any(|e|e.session_id=="older"));
        let _=fs::remove_dir_all(root);
    }
    #[test]
    fn receiver_writes_only_whitelisted_fields_to_the_project_spool() {
        let root = std::env::temp_dir().join(format!("ws-hook-receive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let cwd = root.canonicalize().unwrap();
        let payload = json!({"hook_event_name":"Stop","cwd":cwd,"session_id":"claude-1","prompt_id":"prompt-2","transcript_path":"private/transcript","last_assistant_message":"synthetic final"});
        receive("claude", payload.to_string().as_bytes()).unwrap();
        let path = event_path(&root).canonicalize().unwrap();
        let event_file=fs::read_dir(&path).unwrap().next().unwrap().unwrap().path();
        let record: Value = serde_json::from_slice(&fs::read(event_file).unwrap()).unwrap();
        assert_eq!(record["session_id"], "claude-1");
        assert_eq!(record["reply"], "synthetic final");
        assert!(record.get("transcript_path").is_none());
        let _ = fs::remove_dir_all(root);
    }
}
