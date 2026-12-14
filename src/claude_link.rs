//! Claude plan limits via Claude Code's documented status line hook.
//!
//! Claude Code pipes a JSON blob (including `rate_limits.five_hour` and
//! `rate_limits.seven_day` for Pro/Max subscribers) into the `statusLine`
//! command on every update. When "connected", that command is this binary
//! with `--statusline`: it saves the limits to a small file the GUI reads,
//! then prints a status line (or runs the user's previous status line command
//! and passes its output through, so nothing they had is lost).

use crate::usage::{Limit, Source};
use chrono::{DateTime, Local, Utc};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const MARK: &str = "--statusline";

fn data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("tokenwatch"))
}

fn limits_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("claude_limits.json"))
}

fn previous_cmd_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("previous_statusline.json"))
}

pub fn settings_path() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("CLAUDE_CONFIG_DIR")
        && let Some(first) = v.split(',').next() {
            return Some(PathBuf::from(first.trim()).join("settings.json"));
        }
    dirs::home_dir().map(|h| h.join(".claude").join("settings.json"))
}

fn write_atomic(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

// ---- status line side (runs inside Claude Code) -----------------------------

pub fn is_statusline_invocation() -> bool {
    std::env::args().any(|a| a == MARK)
}

pub fn run_statusline() {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let v: Value = serde_json::from_str(&input).unwrap_or(Value::Null);

    if let Some(rl) = v.get("rate_limits").filter(|r| r.is_object()) {
        let rec = json!({ "updated_at": Utc::now().timestamp(), "rate_limits": rl });
        if let Some(p) = limits_path() {
            let _ = write_atomic(&p, rec.to_string().as_bytes());
        }
    }

    let out = previous_command()
        .and_then(|cmd| run_previous(&cmd, &input))
        .unwrap_or_else(|| default_line(&v));
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(out.as_bytes());
    let _ = stdout.flush();
}

fn default_line(v: &Value) -> String {
    let model = v
        .pointer("/model/display_name")
        .and_then(Value::as_str)
        .unwrap_or("Claude");
    let pct = |k: &str| {
        v.pointer(&format!("/rate_limits/{k}/used_percentage"))
            .and_then(Value::as_f64)
    };
    let mut parts = vec![model.to_string()];
    if let Some(p) = pct("five_hour") {
        parts.push(format!("5h {p:.0}%"));
    }
    if let Some(p) = pct("seven_day") {
        parts.push(format!("week {p:.0}%"));
    }
    parts.join(" · ")
}

fn previous_command() -> Option<String> {
    let p = previous_cmd_path()?;
    let v: Value = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
    v.get("command").and_then(Value::as_str).map(String::from)
}

fn run_previous(cmd: &str, input: &str) -> Option<String> {
    let mut child = shell(cmd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(input.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn shell(cmd: &str) -> Command {
    if cfg!(windows) {
        // Claude Code on Windows runs status lines through Git Bash.
        let mut c = Command::new("bash");
        c.arg("-c").arg(cmd);
        if which_ok("bash") {
            return c;
        }
        let mut c = Command::new("cmd");
        c.arg("/C").arg(cmd);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(cmd);
        c
    }
}

fn which_ok(bin: &str) -> bool {
    Command::new(bin)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

// ---- GUI side ------------------------------------------------------------------

pub struct ClaudeLimits {
    pub limits: Vec<Limit>,
    pub updated_at: Option<DateTime<Local>>,
}

pub fn read_limits() -> Option<ClaudeLimits> {
    let v: Value = serde_json::from_slice(&std::fs::read(limits_path()?).ok()?).ok()?;
    let updated_at = v
        .get("updated_at")
        .and_then(Value::as_i64)
        .and_then(|s| DateTime::from_timestamp(s, 0))
        .map(|d| d.with_timezone(&Local));
    let now = Local::now();
    let mut limits = Vec::new();
    for (key, name, minutes) in [("five_hour", "5-hour", 300), ("seven_day", "Weekly", 10080)] {
        let Some(w) = v.pointer(&format!("/rate_limits/{key}")) else { continue };
        let resets_at = w
            .get("resets_at")
            .and_then(Value::as_i64)
            .and_then(|s| DateTime::from_timestamp(s, 0))
            .map(|d| d.with_timezone(&Local));
        // A window whose reset time has passed has rolled over to 0%.
        let expired = resets_at.is_some_and(|r| r <= now);
        limits.push(Limit {
            source: Source::Claude,
            name: name.into(),
            window_minutes: minutes,
            used_percent: if expired {
                0.0
            } else {
                w.get("used_percentage").and_then(Value::as_f64).unwrap_or(0.0)
            },
            resets_at: resets_at.filter(|_| !expired),
            seen_at: updated_at,
        });
    }
    Some(ClaudeLimits { limits, updated_at })
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkState {
    Connected,
    NotConnected,
    /// The user has their own status line; connecting will wrap it.
    HasOther,
    Unavailable,
}

fn our_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.to_string_lossy().replace('\\', "/");
    Some(format!("\"{exe}\" {MARK}"))
}

fn read_settings() -> Option<Value> {
    let p = settings_path()?;
    match std::fs::read(&p) {
        Ok(b) => serde_json::from_slice(&b).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(json!({})),
        Err(_) => None,
    }
}

pub fn link_state() -> LinkState {
    let Some(s) = read_settings() else { return LinkState::Unavailable };
    match s.pointer("/statusLine/command").and_then(Value::as_str) {
        Some(c) if c.contains(MARK) && c.contains("tokenwatch") => LinkState::Connected,
        Some(_) => LinkState::HasOther,
        None => LinkState::NotConnected,
    }
}

pub fn connect() -> Result<(), String> {
    let path = settings_path().ok_or("no home directory")?;
    let mut s = read_settings().ok_or("could not read Claude settings.json")?;
    let cmd = our_command().ok_or("could not locate tokenwatch executable")?;
    let obj = s.as_object_mut().ok_or("settings.json is not an object")?;

    if let Some(prev) = obj.get("statusLine").cloned() {
        let prev_cmd = prev.get("command").and_then(Value::as_str).unwrap_or("");
        if !prev_cmd.contains(MARK) {
            let p = previous_cmd_path().ok_or("no data directory")?;
            write_atomic(&p, prev.to_string().as_bytes()).map_err(|e| e.to_string())?;
        }
    }
    if path.exists() {
        let _ = std::fs::copy(&path, path.with_extension("json.tokenwatch-backup"));
    }
    obj.insert(
        "statusLine".into(),
        json!({ "type": "command", "command": cmd, "padding": 0 }),
    );
    let text = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())
}

pub fn disconnect() -> Result<(), String> {
    let path = settings_path().ok_or("no home directory")?;
    let mut s = read_settings().ok_or("could not read Claude settings.json")?;
    let obj = s.as_object_mut().ok_or("settings.json is not an object")?;
    let prev = previous_cmd_path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    match prev {
        Some(p) => {
            obj.insert("statusLine".into(), p);
        }
        None => {
            obj.remove("statusLine");
        }
    }
    let text = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())?;
    if let Some(p) = previous_cmd_path() {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}
