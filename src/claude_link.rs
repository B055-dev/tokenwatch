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
use serde_json::{Value, json};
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
    settings_path().map(|p| p.with_extension("json.tokenwatch-previous"))
}

pub fn settings_path() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("CLAUDE_CONFIG_DIR")
        && let Some(first) = v.split(',').next()
    {
        return Some(PathBuf::from(first.trim()).join("settings.json"));
    }
    dirs::home_dir().map(|h| h.join(".claude").join("settings.json"))
}

pub(crate) fn write_atomic(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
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
    let p = if p.exists() {
        p
    } else {
        data_dir()?.join("previous_statusline.json")
    };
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

#[derive(Clone)]
pub struct ClaudeLimits {
    pub limits: Vec<Limit>,
    pub updated_at: Option<DateTime<Local>>,
    pub desktop: bool,
}

pub fn read_limits(link: &LinkState, desktop: bool) -> Option<ClaudeLimits> {
    read_enabled(link, desktop, desktop_limits, status_limits)
}

// Gate the readers themselves so disabled sources never touch the filesystem.
fn read_enabled(
    link: &LinkState,
    desktop: bool,
    desktop_reader: impl FnOnce() -> Option<ClaudeLimits>,
    terminal_reader: impl FnOnce() -> Option<ClaudeLimits>,
) -> Option<ClaudeLimits> {
    let desktop = desktop.then(desktop_reader).flatten();
    let terminal = (*link == LinkState::Connected)
        .then(terminal_reader)
        .flatten();
    desktop
        .into_iter()
        .chain(terminal)
        .max_by_key(|c| c.updated_at)
}

fn desktop_limits() -> Option<ClaudeLimits> {
    let mut paths = Vec::new();
    if let Some(root) = dirs::config_dir() {
        paths.push(root.join("Claude/plan-usage-history.json"));
    }
    #[cfg(windows)]
    if let Some(root) = dirs::data_local_dir()
        && let Ok(dirs) = std::fs::read_dir(root.join("Claude-Data"))
    {
        for dir in dirs.flatten() {
            if dir.file_name().to_string_lossy().starts_with("claude_") {
                paths.push(dir.path().join("plan-usage-history.json"));
            }
        }
    }
    let now = Local::now();
    paths
        .into_iter()
        .filter_map(|p| {
            let v = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
            desktop_snapshot(&v, now)
        })
        .max_by_key(|c| c.updated_at)
}

// Desktop history contains usage samples without window boundaries.
fn desktop_snapshot(v: &Value, now: DateTime<Local>) -> Option<ClaudeLimits> {
    if v["version"] != 2 {
        return None;
    }
    let (at, row) = v["samples"]
        .as_array()?
        .iter()
        .filter_map(|row| {
            let at = DateTime::from_timestamp_millis(row["t"].as_i64()?)?.with_timezone(&Local);
            (at <= now).then_some((at, row))
        })
        .max_by_key(|(at, _)| *at)?;
    let mut limits = vec![];
    for (key, name, minutes) in [("fh", "5-hour", 300), ("sd", "Weekly", 10080)] {
        if now - at >= chrono::Duration::minutes(minutes) {
            continue;
        }
        let Some(pct) = row["u"][key].as_f64().filter(|p| (0.0..=100.0).contains(p)) else {
            continue;
        };
        limits.push(Limit {
            source: Source::Claude,
            name: name.into(),
            window_minutes: minutes as u64,
            used_percent: pct,
            resets_at: None,
            seen_at: Some(at),
        });
    }
    (!limits.is_empty()).then_some(ClaudeLimits {
        limits,
        updated_at: Some(at),
        desktop: true,
    })
}

fn status_limits() -> Option<ClaudeLimits> {
    let v: Value = serde_json::from_slice(&std::fs::read(limits_path()?).ok()?).ok()?;
    parse_status_limits(&v, Local::now())
}

fn parse_status_limits(v: &Value, now: DateTime<Local>) -> Option<ClaudeLimits> {
    let at = DateTime::from_timestamp(v["updated_at"].as_i64()?, 0)?.with_timezone(&Local);
    if at > now {
        return None;
    }
    let updated_at = Some(at);
    let mut limits = Vec::new();
    for (key, name, minutes) in [("five_hour", "5-hour", 300), ("seven_day", "Weekly", 10080)] {
        let Some(w) = v.pointer(&format!("/rate_limits/{key}")) else {
            continue;
        };
        let resets_at = w
            .get("resets_at")
            .and_then(Value::as_i64)
            .and_then(|s| DateTime::from_timestamp(s, 0))
            .map(|d| d.with_timezone(&Local));
        if resets_at.map_or(now - at >= chrono::Duration::minutes(minutes as i64), |r| {
            r <= now
        }) {
            continue;
        }
        let Some(used_percent) = w["used_percentage"]
            .as_f64()
            .filter(|p| (0.0..=100.0).contains(p))
        else {
            continue;
        };
        limits.push(Limit {
            source: Source::Claude,
            name: name.into(),
            window_minutes: minutes,
            used_percent,
            resets_at,
            seen_at: updated_at,
        });
    }
    (!limits.is_empty()).then_some(ClaudeLimits {
        limits,
        updated_at,
        desktop: false,
    })
}

#[test]
fn desktop_uses_latest_without_inventing_resets() {
    let now = Local::now();
    let v = json!({"version":2,"samples":[{"t":now.timestamp_millis(),"u":{"fh":1,"sd":10,"xu":2}},{"t":1,"u":{"fh":50}}]});
    let c = desktop_snapshot(&v, now).unwrap();
    assert!(c.desktop);
    assert_eq!(c.limits.len(), 2);
    assert_eq!(c.limits[0].used_percent, 1.);
    assert_eq!(c.limits[1].used_percent, 10.);
    assert!(c.limits.iter().all(|l| l.resets_at.is_none()));
    let later = desktop_snapshot(&v, now + chrono::Duration::hours(6)).unwrap();
    assert_eq!(later.limits.len(), 1);
    assert_eq!(later.limits[0].name, "Weekly");
    assert!(desktop_snapshot(&v, now + chrono::Duration::days(8)).is_none());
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
    let Some(s) = read_settings() else {
        return LinkState::Unavailable;
    };
    match s.pointer("/statusLine/command").and_then(Value::as_str) {
        Some(c) if owned(c) => LinkState::Connected,
        Some(_) => LinkState::HasOther,
        None => LinkState::NotConnected,
    }
}

fn owned(c: &str) -> bool {
    let Some(path) = c
        .strip_suffix(" --statusline")
        .and_then(|s| s.strip_prefix('"'))
        .and_then(|s| s.strip_suffix('"'))
    else {
        return false;
    };
    let name = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    name == "tokenwatch"
        || name == "tokenwatch.exe"
        || matches!(
            name.as_str(),
            "tokenwatch-windows-x64.exe" | "tokenwatch-macos-arm64" | "tokenwatch-linux-x64"
        )
        || our_command().as_deref() == Some(c)
}

pub fn connect() -> Result<(), String> {
    let path = settings_path().ok_or("no home directory")?;
    let cmd = our_command().ok_or("could not locate tokenwatch executable")?;
    change(&path, Some(cmd)).map_err(|e| e.to_string())
}
pub fn disconnect() -> Result<(), String> {
    change(&settings_path().ok_or("no home directory")?, None).map_err(|e| e.to_string())
}

fn change(path: &PathBuf, command: Option<String>) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => b"{}".to_vec(),
        Err(e) => return Err(e),
    };
    let mut settings: Value = serde_json::from_slice(&bytes)?;
    let obj = settings
        .as_object_mut()
        .ok_or_else(|| Error::other("Invalid Claude settings"))?;
    let current = obj.get("statusLine");
    let ours = current
        .and_then(|v| v.get("command"))
        .and_then(Value::as_str)
        .is_some_and(owned);
    let previous = path.with_extension("json.tokenwatch-previous");
    let backup = path.with_extension("json.tokenwatch-backup");
    let disconnecting = command.is_none();
    if let Some(cmd) = command {
        if !ours {
            // A new connection captures only this profile's current status line.
            write_atomic(&backup, &bytes)?;
            write_atomic(&previous, &serde_json::to_vec(&current)?)?;
        }
        obj.insert(
            "statusLine".into(),
            json!({"type":"command","command":cmd,"padding":0}),
        );
    } else {
        if !ours {
            return Ok(());
        }
        let old: Value = match std::fs::read(&previous) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                // Legacy installations stored one shared command. Use the profile's own backup.
                let saved: Value = serde_json::from_slice(&std::fs::read(&backup)?)?;
                let old = saved.get("statusLine").cloned().unwrap_or(Value::Null);
                if old
                    .get("command")
                    .and_then(Value::as_str)
                    .is_some_and(owned)
                {
                    return Err(Error::other(
                        "Backup already contains tokenwatch. Restore the original status line manually.",
                    ));
                }
                old
            }
            Err(e) => return Err(e),
        };
        if old.is_null() {
            obj.remove("statusLine");
        } else {
            obj.insert("statusLine".into(), old);
        }
    }
    if std::fs::read(path).unwrap_or_default() != bytes && (path.exists() || bytes != b"{}") {
        return Err(Error::other("Claude settings changed. Please retry."));
    }
    write_atomic(path, &serde_json::to_vec_pretty(&settings)?)?;
    if disconnecting {
        let _ = std::fs::remove_file(previous);
    }
    Ok(())
}

#[test]
fn preserve_status_line() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    let original = json!({"statusLine":{"command":"my-command --statusline"},"theme":"dark"});
    std::fs::write(&p, original.to_string()).unwrap();
    change(&p, None).unwrap();
    let cmd = Some("\"/bin/tokenwatch\" --statusline".to_owned());
    change(&p, cmd.clone()).unwrap();
    change(&p, cmd).unwrap();
    change(&p, None).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(p).unwrap()).unwrap(),
        original
    );
}

#[test]
fn failed_backup_and_external_replacement_are_safe() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let original = r#"{"statusLine":{"command":"other-tool"}}"#;
    std::fs::write(&path, original).unwrap();
    let backup = path.with_extension("json.tokenwatch-backup");
    std::fs::create_dir(&backup).unwrap();
    let cmd = Some("\"/bin/tokenwatch\" --statusline".to_owned());
    assert!(change(&path, cmd.clone()).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    std::fs::remove_dir(backup).unwrap();
    change(&path, cmd).unwrap();
    let replacement = r#"{"statusLine":{"command":"\"/bin/tokenwatch-other\" --statusline"}}"#;
    std::fs::write(&path, replacement).unwrap();
    change(&path, None).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), replacement);
}

#[test]
fn desktop_requires_its_own_opt_in() {
    let disabled = || panic!("disabled reader ran");
    let sample = |desktop| {
        Some(ClaudeLimits {
            desktop,
            updated_at: None,
            limits: vec![],
        })
    };
    assert!(read_enabled(&LinkState::NotConnected, false, disabled, disabled).is_none());
    assert!(
        !read_enabled(&LinkState::Connected, false, disabled, || sample(false))
            .unwrap()
            .desktop
    );
    assert!(
        read_enabled(&LinkState::NotConnected, true, || sample(true), disabled)
            .unwrap()
            .desktop
    );
    assert!(
        read_enabled(&LinkState::HasOther, true, || sample(true), disabled)
            .unwrap()
            .desktop
    );
}

#[test]
fn newest_enabled_source_wins_and_terminal_breaks_ties() {
    let now = Local::now();
    let at = |desktop, updated_at| {
        Some(ClaudeLimits {
            desktop,
            updated_at: Some(updated_at),
            limits: vec![],
        })
    };
    for delta in [-1, 0, 1] {
        let chosen = read_enabled(
            &LinkState::Connected,
            true,
            || at(true, now + chrono::Duration::seconds(delta)),
            || at(false, now),
        )
        .unwrap();
        assert_eq!(chosen.desktop, delta > 0);
    }
}

#[test]
fn terminal_limits_expire_even_if_reset_is_missing() {
    let now = Local::now();
    let payload = json!({"updated_at":now.timestamp(),"rate_limits":{
        "five_hour":{"used_percentage":24},
        "seven_day":{"used_percentage":39,"resets_at":now.timestamp()+24*3600}
    }});
    assert_eq!(parse_status_limits(&payload, now).unwrap().limits.len(), 2);
    let after = parse_status_limits(&payload, now + chrono::Duration::hours(6)).unwrap();
    assert_eq!(after.limits.len(), 1);
    assert_eq!(after.limits[0].used_percent, 39.);
    assert!(parse_status_limits(&payload, now + chrono::Duration::days(2)).is_none());
}
