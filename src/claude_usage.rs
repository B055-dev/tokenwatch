//! Opt-in: Claude plan limits from the endpoint behind Claude Code's `/usage`.
//!
//! Uses the login the Claude Code CLI saves in `~/.claude/.credentials.json`.
//! The token is read on each poll, sent only to api.anthropic.com, and never
//! stored, logged or refreshed by tokenwatch (refreshing would rotate the
//! token and could sign the CLI out). The endpoint is undocumented, so every
//! failure is reported as a readable status instead of a crash.

use crate::usage::{Limit, Source};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::path::PathBuf;

/// How often to ask for limits while things are working.
pub const POLL_SECS: u64 = 180;

const URL: &str = "https://api.anthropic.com/api/oauth/usage";

#[derive(Clone, Debug)]
pub enum Status {
    Ok,
    NotSignedIn,
    Expired,
    /// HTTP 429. Carries the server's Retry-After, in seconds, if it sent one.
    RateLimited(Option<u64>),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Fetch {
    pub status: Status,
    pub limits: Vec<Limit>,
    pub fetched_at: DateTime<Local>,
    /// When the next request is scheduled (set by the poller).
    pub next_at: Option<DateTime<Local>>,
}

fn credentials_path() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("CLAUDE_CONFIG_DIR")
        && let Some(first) = v.split(',').next() {
            return Some(PathBuf::from(first.trim()).join(".credentials.json"));
        }
    dirs::home_dir().map(|h| h.join(".claude").join(".credentials.json"))
}

/// Returns the access token if present and unexpired.
fn token() -> Result<String, Status> {
    let path = credentials_path().ok_or(Status::NotSignedIn)?;
    let bytes = std::fs::read(path).map_err(|_| Status::NotSignedIn)?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| Status::NotSignedIn)?;
    let o = v.get("claudeAiOauth").ok_or(Status::NotSignedIn)?;
    let tok = o.get("accessToken").and_then(Value::as_str).ok_or(Status::NotSignedIn)?;
    if let Some(exp) = o.get("expiresAt").and_then(Value::as_i64)
        && exp <= Utc::now().timestamp_millis() {
            return Err(Status::Expired);
        }
    Ok(tok.to_string())
}

pub fn fetch_raw() -> Result<Value, Status> {
    let tok = token()?;
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(15)))
        .build()
        .new_agent();
    let mut resp = agent
        .get(URL)
        .header("Authorization", &format!("Bearer {tok}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("Accept", "application/json")
        .header("User-Agent", concat!("tokenwatch/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| Status::Failed(format!("network error: {e}")))?;
    let code = resp.status().as_u16();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let body = resp.body_mut().read_to_string().unwrap_or_default();
    match code {
        200 => serde_json::from_str(&body).map_err(|_| Status::Failed("unexpected response".into())),
        401 => Err(Status::Expired),
        429 => Err(Status::RateLimited(retry_after)),
        c => Err(Status::Failed(format!("HTTP {c}"))),
    }
}

/// Window keys we know how to name; anything else with a `utilization`
/// field is shown with a name derived from its key.
fn window_name(key: &str) -> (String, u64) {
    match key {
        "five_hour" => ("5-hour".into(), 300),
        "seven_day" => ("Weekly".into(), 10080),
        "seven_day_opus" => ("Weekly Opus".into(), 10080),
        "seven_day_sonnet" => ("Weekly Sonnet".into(), 10080),
        other => {
            let mut s = other.replace('_', " ");
            if let Some(c) = s.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            (s, 0)
        }
    }
}

fn parse_time(v: Option<&Value>) -> Option<DateTime<Local>> {
    v.and_then(Value::as_str)
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        .map(|d| d.with_timezone(&Local))
}

pub fn parse(v: &Value) -> Vec<Limit> {
    let now = Local::now();
    let mut out = Vec::new();

    // Preferred: the `limits` list, which also carries per-model weekly caps.
    if let Some(list) = v.get("limits").and_then(Value::as_array).filter(|l| !l.is_empty()) {
        for l in list {
            let kind = l.get("kind").and_then(Value::as_str).unwrap_or("");
            let pct = l
                .get("percent_precise")
                .and_then(Value::as_f64)
                .or_else(|| l.get("percent").and_then(Value::as_f64));
            let Some(pct) = pct else { continue };
            let model = l.pointer("/scope/model/display_name").and_then(Value::as_str);
            let (name, minutes) = match (kind, model) {
                ("session", _) => ("5-hour".to_string(), 300),
                ("weekly_all", _) => ("Weekly".to_string(), 10080),
                (k, Some(m)) if k.starts_with("weekly") => (format!("Weekly {m}"), 10080),
                (k, _) => (window_name(k).0, 0),
            };
            out.push(Limit {
                source: Source::Claude,
                name,
                window_minutes: minutes,
                used_percent: pct,
                resets_at: parse_time(l.get("resets_at")),
                seen_at: Some(now),
            });
        }
        return out;
    }

    // Fallback: top-level windows such as `five_hour` / `seven_day`.
    let Some(obj) = v.as_object() else { return out };
    for (key, w) in obj {
        let pct = w
            .get("utilization_precise")
            .and_then(Value::as_f64)
            .or_else(|| w.get("utilization").and_then(Value::as_f64));
        let resets_at = parse_time(w.get("resets_at"));
        // Real plan windows have a reset time; this skips e.g. extra-usage credits.
        let (Some(pct), Some(_)) = (pct, resets_at) else { continue };
        let (name, minutes) = window_name(key);
        out.push(Limit {
            source: Source::Claude,
            name,
            window_minutes: minutes,
            used_percent: pct,
            resets_at,
            seen_at: Some(now),
        });
    }
    out.sort_by_key(|l| (l.window_minutes != 300, l.window_minutes == 0, l.name.clone()));
    out
}

pub fn fetch() -> Fetch {
    let now = Local::now();
    match fetch_raw() {
        Ok(v) => Fetch { status: Status::Ok, limits: parse(&v), fetched_at: now, next_at: None },
        Err(status) => Fetch { status, limits: Vec::new(), fetched_at: now, next_at: None },
    }
}

// ---- persisted schedule --------------------------------------------------
// The last good limits and the next allowed request time survive restarts, so
// relaunching the app (or starting it at sign-in) never skips a backoff.

fn state_path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("tokenwatch").join("claude_usage.json"))
}

pub struct Saved {
    pub limits: Vec<Limit>,
    pub fetched_at: Option<DateTime<Local>>,
    pub not_before: DateTime<Local>,
    pub strikes: u32,
}

pub fn save_state(limits: &[Limit], fetched_at: Option<DateTime<Local>>, not_before: DateTime<Local>, strikes: u32) {
    let Some(p) = state_path() else { return };
    let v = serde_json::json!({
        "fetched_at": fetched_at.map(|t| t.to_rfc3339()),
        "not_before": not_before.to_rfc3339(),
        "strikes": strikes,
        "limits": limits.iter().map(|l| serde_json::json!({
            "name": l.name,
            "window_minutes": l.window_minutes,
            "used_percent": l.used_percent,
            "resets_at": l.resets_at.map(|t| t.to_rfc3339()),
        })).collect::<Vec<_>>(),
    });
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, v.to_string());
}

pub fn load_state() -> Option<Saved> {
    let v: Value = serde_json::from_slice(&std::fs::read(state_path()?).ok()?).ok()?;
    let time = |v: Option<&Value>| parse_time(v);
    let fetched_at = time(v.get("fetched_at"));
    let limits = v
        .get("limits")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| {
                    Some(Limit {
                        source: Source::Claude,
                        name: l.get("name")?.as_str()?.to_string(),
                        window_minutes: l.get("window_minutes")?.as_u64()?,
                        used_percent: l.get("used_percent")?.as_f64()?,
                        resets_at: time(l.get("resets_at")),
                        seen_at: fetched_at,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Saved {
        limits,
        fetched_at,
        not_before: time(v.get("not_before"))?,
        strikes: v.get("strikes").and_then(Value::as_u64).unwrap_or(0) as u32,
    })
}
