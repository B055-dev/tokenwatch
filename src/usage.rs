//! Incremental readers for Claude Code and Codex JSONL session logs.
//!
//! Each file is tailed by byte offset, so a refresh only parses lines that were
//! appended since the previous scan.

use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Claude,
    Codex,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Claude => "Claude Code",
            Source::Codex => "Codex",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Event {
    pub ts: DateTime<Local>,
    pub source: Source,
    pub model: String,
    /// Fresh (non-cached) input tokens.
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
}

impl Event {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write + self.cache_read
    }
}

#[derive(Clone, Debug)]
pub struct Limit {
    pub source: Source,
    pub name: String,
    pub window_minutes: u64,
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Local>>,
    pub seen_at: Option<DateTime<Local>>,
}

impl Limit {
    /// Stable id used to remember which limit the overlay shows.
    pub fn key(&self) -> String {
        format!("{}:{}", self.source.label(), self.name)
    }

    /// Compact label: "Claude 5h", "Claude week", "Fable week", "Codex week".
    pub fn short_label(&self) -> String {
        let tag = match self.source {
            Source::Claude => "Claude",
            Source::Codex => "Codex",
        };
        match self.name.as_str() {
            "5-hour" => format!("{tag} 5h"),
            "Weekly" => format!("{tag} week"),
            // Model-specific weekly caps: the model name says enough.
            n if n.starts_with("Weekly ") => format!("{} week", &n[7..]),
            n => format!("{tag} {}", n.to_lowercase()),
        }
    }
}

/// The limit the overlay gauge shows: the chosen one if it's present,
/// otherwise whichever is closest to running out.
pub fn overlay_limit<'a>(limits: &'a [Limit], chosen: Option<&str>) -> Option<&'a Limit> {
    chosen
        .and_then(|k| limits.iter().find(|l| l.key() == k))
        .or_else(|| limits.iter().max_by(|a, b| a.used_percent.total_cmp(&b.used_percent)))
}

pub fn window_name(minutes: u64) -> String {
    match minutes {
        m if m >= 10080 => "Weekly".into(),
        m if m >= 60 => format!("{}-hour", m / 60),
        m => format!("{m}-min"),
    }
}

#[derive(Default)]
struct FileState {
    offset: u64,
    /// Codex: model from the latest turn_context in this file.
    model: Option<String>,
}

#[derive(Default)]
pub struct Scanner {
    files: HashMap<PathBuf, FileState>,
    seen: HashSet<String>,
    pub events: Vec<Event>,
    /// Latest Codex rate-limit windows (primary, secondary).
    pub codex_limits: Vec<Limit>,
}

fn claude_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(v) = std::env::var("CLAUDE_CONFIG_DIR") {
        for p in v.split(',') {
            roots.push(PathBuf::from(p.trim()).join("projects"));
        }
    }
    if let Some(h) = dirs::home_dir() {
        roots.push(h.join(".claude").join("projects"));
        roots.push(h.join(".config").join("claude").join("projects"));
    }
    roots
}

fn codex_roots() -> Vec<PathBuf> {
    let home = std::env::var("CODEX_HOME")
        .map(PathBuf::from)
        .ok()
        .or_else(|| dirs::home_dir().map(|h| h.join(".codex")));
    home.map(|h| vec![h.join("sessions"), h.join("archived_sessions")])
        .unwrap_or_default()
}

fn jsonl_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    WalkDir::new(root)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
}

fn u(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn parse_ts(v: &Value) -> Option<DateTime<Local>> {
    let s = v.get("timestamp")?.as_str()?;
    Some(s.parse::<DateTime<Utc>>().ok()?.with_timezone(&Local))
}

impl Scanner {
    /// Scan all known roots, reading only newly-appended bytes. Returns true if
    /// anything changed.
    pub fn scan(&mut self) -> bool {
        let before = self.events.len();
        for root in claude_roots() {
            for p in jsonl_files(&root) {
                self.read_file(&p, Source::Claude);
            }
        }
        for root in codex_roots() {
            for p in jsonl_files(&root) {
                self.read_file(&p, Source::Codex);
            }
        }
        if self.events.len() != before {
            self.events.sort_by_key(|e| e.ts);
            true
        } else {
            false
        }
    }

    fn read_file(&mut self, path: &Path, source: Source) {
        let Ok(meta) = std::fs::metadata(path) else { return };
        let len = meta.len();
        let state = self.files.entry(path.to_path_buf()).or_default();
        if len < state.offset {
            // Truncated/rewritten: start over (dedupe keys prevent double counting).
            state.offset = 0;
        }
        if len == state.offset {
            return;
        }
        let Ok(mut f) = File::open(path) else { return };
        if f.seek(SeekFrom::Start(state.offset)).is_err() {
            return;
        }
        let mut buf = Vec::with_capacity((len - state.offset) as usize);
        if f.take(len - state.offset).read_to_end(&mut buf).is_err() {
            return;
        }
        // Only consume complete lines; a partially-written last line waits.
        let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') else { return };
        state.offset += last_nl as u64 + 1;
        let mut model = state.model.take();

        for line in buf[..last_nl].split(|&b| b == b'\n') {
            match source {
                Source::Claude => self.claude_line(line),
                Source::Codex => self.codex_line(line, &mut model),
            }
        }
        if let Some(s) = self.files.get_mut(path) {
            s.model = model;
        }
    }

    fn claude_line(&mut self, line: &[u8]) {
        if !contains(line, b"\"usage\"") {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        let Some(msg) = v.get("message") else { return };
        let Some(usage) = msg.get("usage") else { return };
        let Some(ts) = parse_ts(&v) else { return };
        // The same API response is logged once per content block; count it once.
        let id = msg.get("id").and_then(Value::as_str).unwrap_or("");
        let req = v.get("requestId").and_then(Value::as_str).unwrap_or("");
        if !id.is_empty() && !self.seen.insert(format!("c:{id}:{req}")) {
            return;
        }
        let model = msg.get("model").and_then(Value::as_str).unwrap_or("unknown");
        if model == "<synthetic>" {
            return;
        }
        let ev = Event {
            ts,
            source: Source::Claude,
            model: model.to_string(),
            input: u(usage, "input_tokens"),
            output: u(usage, "output_tokens"),
            cache_write: u(usage, "cache_creation_input_tokens"),
            cache_read: u(usage, "cache_read_input_tokens"),
        };
        if ev.total() > 0 {
            self.events.push(ev);
        }
    }

    fn codex_line(&mut self, line: &[u8], model: &mut Option<String>) {
        let is_ctx = contains(line, b"\"turn_context\"");
        let is_tok = contains(line, b"\"token_count\"");
        if !is_ctx && !is_tok {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        let Some(p) = v.get("payload") else { return };
        if is_ctx {
            if let Some(m) = p.get("model").and_then(Value::as_str) {
                *model = Some(m.to_string());
            }
            return;
        }
        if p.get("type").and_then(Value::as_str) != Some("token_count") {
            return;
        }
        let Some(ts) = parse_ts(&v) else { return };

        if let Some(rl) = p.get("rate_limits").filter(|r| r.is_object()) {
            let newest = self.codex_limits.first().and_then(|l| l.seen_at);
            if newest.is_none_or(|n| ts >= n) {
                self.codex_limits = ["primary", "secondary"]
                    .iter()
                    .filter_map(|k| rl.get(*k).filter(|w| w.is_object()))
                    .map(|w| {
                        let minutes = u(w, "window_minutes");
                        let resets_at = w
                            .get("resets_at")
                            .and_then(Value::as_i64)
                            .and_then(|s| DateTime::from_timestamp(s, 0))
                            .map(|d| d.with_timezone(&Local));
                        let expired = resets_at.is_some_and(|r| r <= Local::now());
                        Limit {
                            source: Source::Codex,
                            name: window_name(minutes),
                            window_minutes: minutes,
                            used_percent: if expired {
                                0.0
                            } else {
                                w.get("used_percent").and_then(Value::as_f64).unwrap_or(0.0)
                            },
                            resets_at: resets_at.filter(|_| !expired),
                            seen_at: Some(ts),
                        }
                    })
                    .collect();
            }
        }

        let Some(info) = p.get("info").filter(|i| !i.is_null()) else { return };
        let Some(last) = info.get("last_token_usage") else { return };
        // Forked/sub-agent rollouts copy parent history; the running total plus
        // timestamp identifies a usage event across files.
        let total = info
            .get("total_token_usage")
            .map(|t| u(t, "total_tokens"))
            .unwrap_or(0);
        let ts_raw = v.get("timestamp").and_then(Value::as_str).unwrap_or("");
        if !self.seen.insert(format!("x:{ts_raw}:{total}")) {
            return;
        }
        let input = u(last, "input_tokens");
        let cached = u(last, "cached_input_tokens");
        let ev = Event {
            ts,
            source: Source::Codex,
            model: model.clone().unwrap_or_else(|| "gpt (unknown)".into()),
            input: input.saturating_sub(cached),
            // reasoning_output_tokens are already included in output_tokens.
            output: u(last, "output_tokens"),
            cache_write: u(last, "cache_write_input_tokens"),
            cache_read: cached,
        };
        if ev.total() > 0 {
            self.events.push(ev);
        }
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(hay, needle).is_some()
}
