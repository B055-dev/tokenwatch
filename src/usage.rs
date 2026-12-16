//! Incremental readers for Claude Code and Codex JSONL session logs.
//!
//! Each file is tailed by byte offset, so a refresh only parses lines that were
//! appended since the previous scan.

use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Source {
    Claude,
    Codex,
    Gemini,
    OpenCode,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Claude => "Claude Code",
            Source::Codex => "Codex",
            Source::Gemini => "Gemini CLI",
            Source::OpenCode => "OpenCode",
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Event {
    pub ts: DateTime<Local>,
    pub source: Source,
    pub model: String,
    pub project: String,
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

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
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
            Source::Gemini => "Gemini CLI",
            Source::OpenCode => "OpenCode",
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
        .or_else(|| {
            limits
                .iter()
                .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
        })
}

pub fn window_name(minutes: u64) -> String {
    match minutes {
        m if m >= 10080 => "Weekly".into(),
        m if m >= 60 => format!("{}-hour", m / 60),
        m => format!("{m}-min"),
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct FileState {
    offset: u64,
    model: Option<String>,
    project: String,
    limits: Vec<Limit>,
    last_total: Option<u64>,
}

#[derive(Default)]
pub struct Scanner {
    files: HashMap<PathBuf, (Source, u64, u128)>,
    states: HashMap<PathBuf, FileState>,
    seen: HashSet<String>,
    // Pending additions are moved into the shared snapshot after each poll.
    pub events: Vec<Event>,
    pub codex_limits: Vec<Limit>,
    db: Option<rusqlite::Connection>,
    discovery: Option<std::time::Instant>,
    open_stamp: Option<(u128, u128)>,
    pub rebuild: bool,
    pub replace_open: bool,
}

const SCHEMA:&str="PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS logs(path TEXT PRIMARY KEY,size INTEGER,stamp TEXT,offset INTEGER,state BLOB);
CREATE TABLE IF NOT EXISTS batches(path TEXT REFERENCES logs(path) ON DELETE CASCADE,offset INTEGER,records BLOB,PRIMARY KEY(path,offset));";
type Rows = Vec<(String, Event)>;

fn restore(
    db: &rusqlite::Connection,
    key: &str,
    len: u64,
    stamp: u128,
) -> Option<(FileState, Rows)> {
    let tx = db.unchecked_transaction().ok()?;
    let meta: Vec<u8> = tx
        .query_row(
            "SELECT state FROM logs WHERE path=? AND (size<? OR (size=? AND stamp=?))",
            rusqlite::params![key, len as i64, len as i64, stamp.to_string()],
            |r| r.get(0),
        )
        .ok()?;
    let state: FileState = serde_json::from_slice(&meta).ok()?;
    if state.offset > len {
        return None;
    }
    let mut records = Vec::new();
    let mut query = tx
        .prepare("SELECT records FROM batches WHERE path=? ORDER BY offset")
        .ok()?;
    for row in query.query_map([key], |r| r.get::<_, Vec<u8>>(0)).ok()? {
        records.extend(serde_json::from_slice::<Rows>(&row.ok()?).ok()?);
    }
    Some((state, records))
}

// Only serialize new records. The offset check protects concurrent CLI and GUI scans.
fn persist(
    db: &rusqlite::Connection,
    key: &str,
    len: u64,
    stamp: u128,
    from: u64,
    state: &FileState,
    rows: &Rows,
) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    let bytes = serde_json::to_vec(state)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    if from == 0 {
        tx.execute("DELETE FROM logs WHERE path=?", [key])?;
        tx.execute(
            "INSERT INTO logs VALUES(?,?,?,?,?)",
            rusqlite::params![
                key,
                len as i64,
                stamp.to_string(),
                state.offset as i64,
                bytes
            ],
        )?;
    } else if tx.execute(
        "UPDATE logs SET size=?,stamp=?,offset=?,state=? WHERE path=? AND offset=?",
        rusqlite::params![
            len as i64,
            stamp.to_string(),
            state.offset as i64,
            bytes,
            key,
            from as i64
        ],
    )? == 0
    {
        return Ok(());
    }
    if !rows.is_empty() {
        let bytes = serde_json::to_vec(rows)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        tx.execute(
            "INSERT INTO batches VALUES(?,?,?)",
            rusqlite::params![key, state.offset as i64, bytes],
        )?;
    }
    tx.commit()
}

fn modified(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

fn project(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_owned()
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
    pub fn cached() -> Self {
        let db = dirs::cache_dir().and_then(|d| {
            let dir = d.join("tokenwatch");
            std::fs::create_dir_all(&dir).ok()?;
            let db = rusqlite::Connection::open(dir.join("usage-v1.sqlite")).ok()?;
            db.execute_batch(SCHEMA).ok()?;
            Some(db)
        });
        Self {
            db,
            ..Self::default()
        }
    }

    fn discover(&mut self) {
        let mut roots: Vec<_> = claude_roots()
            .into_iter()
            .map(|p| (p, Source::Claude))
            .chain(codex_roots().into_iter().map(|p| (p, Source::Codex)))
            .collect();
        if let Some(h) = dirs::home_dir() {
            roots.push((h.join(".gemini/tmp"), Source::Gemini));
        }
        for (root, src) in roots {
            for p in jsonl_files(&root) {
                if src == Source::Gemini
                    && p.parent().and_then(Path::file_name) != Some(std::ffi::OsStr::new("chats"))
                {
                    continue;
                }
                self.files.entry(p).or_insert((src, 0, 0));
            }
        }
        self.discovery = Some(std::time::Instant::now());
    }

    pub fn scan(&mut self) -> bool {
        if self.discovery.is_none_or(|d| d.elapsed().as_secs() >= 20) {
            self.discover();
        }
        let mut dirty = vec![];
        self.rebuild = false;
        self.files.retain(|path, (src, size, stamp)| {
            let meta = match path.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.rebuild = true;
                    if let Some(db) = &self.db {
                        let _ = db.execute(
                            "DELETE FROM logs WHERE path=?",
                            [path.to_string_lossy().as_ref()],
                        );
                    }
                    return false;
                }
                Err(_) => return true,
            };
            let time = modified(&meta);
            if meta.len() != *size || time != *stamp {
                if *size > 0 && meta.len() <= *size {
                    self.rebuild = true;
                }
                *size = meta.len();
                *stamp = time;
                dirty.push((path.clone(), *src, *size, time));
            }
            true
        });
        let open = opencode_path();
        let stamp = open.as_ref().and_then(|p| {
            Some((
                modified(&p.metadata().ok()?),
                p.with_extension("db-wal")
                    .metadata()
                    .map_or(0, |m| modified(&m)),
            ))
        });
        self.replace_open = self.open_stamp != stamp && self.open_stamp.is_some();
        if self.rebuild {
            self.events.clear();
            self.states.clear();
            self.seen.clear();
            self.codex_limits.clear();
            dirty = self
                .files
                .iter()
                .map(|(p, (s, l, t))| (p.clone(), *s, *l, *t))
                .collect();
        }
        let before = self.events.len();
        for (path, src, len, time) in dirty {
            if self.read_file(&path, src, len, time).is_err()
                && let Some(item) = self.files.get_mut(&path)
            {
                item.1 = 0;
            }
        }
        if (self.rebuild || self.open_stamp != stamp)
            && let Some(p) = open
            && stamp.is_some()
        {
            self.events.extend(read_opencode(&p));
        }
        self.open_stamp = stamp;
        self.events.sort_by_key(|e| e.ts);
        self.rebuild || self.replace_open || before != self.events.len()
    }

    fn read_file(
        &mut self,
        path: &Path,
        src: Source,
        len: u64,
        stamp: u128,
    ) -> std::io::Result<()> {
        let key = path.to_string_lossy();
        let mut state = if let Some(current) = self.states.remove(path) {
            current
        } else if let Some((saved, rows)) = self
            .db
            .as_ref()
            .and_then(|db| restore(db, &key, len, stamp))
        {
            for (id, e) in rows {
                if self.seen.insert(id) {
                    self.events.push(e);
                }
            }
            saved
        } else {
            FileState::default()
        };
        let from = state.offset;
        let mut records = Vec::new();
        if state.offset < len {
            let mut file = File::open(path)?;
            file.seek(SeekFrom::Start(state.offset))?;
            let mut reader = BufReader::new(file.take(len - state.offset));
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line)? > 0 && line.last() == Some(&b'\n') {
                state.offset += line.len() as u64;
                let row = match src {
                    Source::Claude => Self::claude_line(&line),
                    Source::Codex => Self::codex_line(&line, &mut state),
                    Source::Gemini => gemini_line(&line, path),
                    Source::OpenCode => None,
                };
                if let Some((mut id, e)) = row
                    && e.total() > 0
                {
                    if id.is_empty() {
                        id = format!("{key}:{}", state.offset);
                    }
                    if self.seen.insert(id.clone()) {
                        self.events.push(e.clone());
                    }
                    records.push((id, e));
                }
                line.clear();
            }
            if let Some(db) = &self.db {
                let _ = persist(db, &key, len, stamp, from, &state, &records);
            }
        }
        if state.limits.first().and_then(|l| l.seen_at)
            > self.codex_limits.first().and_then(|l| l.seen_at)
        {
            self.codex_limits = state.limits.clone();
        }
        self.states.insert(path.into(), state);
        Ok(())
    }

    fn claude_line(line: &[u8]) -> Option<(String, Event)> {
        if !contains(line, b"\"usage\"") {
            return None;
        }
        let v: Value = serde_json::from_slice(line).ok()?;
        let msg = v.get("message")?;
        let usage = msg.get("usage")?;
        let ts = parse_ts(&v)?;
        let id = msg.get("id").and_then(Value::as_str).unwrap_or("");
        let req = v.get("requestId").and_then(Value::as_str).unwrap_or("");
        let model = msg
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if model == "<synthetic>" {
            return None;
        }
        let id = if id.is_empty() {
            String::new()
        } else {
            format!("c:{id}:{req}")
        };
        Some((
            id,
            Event {
                ts,
                source: Source::Claude,
                project: project(v.get("cwd")),
                model: model.into(),
                input: u(usage, "input_tokens"),
                output: u(usage, "output_tokens"),
                cache_write: u(usage, "cache_creation_input_tokens"),
                cache_read: u(usage, "cache_read_input_tokens"),
            },
        ))
    }

    fn codex_line(line: &[u8], state: &mut FileState) -> Option<(String, Event)> {
        if !contains(line, b"\"turn_context\"")
            && !contains(line, b"\"token_count\"")
            && !contains(line, b"\"session_meta\"")
        {
            return None;
        }
        let v: Value = serde_json::from_slice(line).ok()?;
        let p = v.get("payload")?;
        if matches!(v["type"].as_str(), Some("turn_context" | "session_meta")) {
            if let Some(m) = p["model"].as_str() {
                state.model = Some(m.into());
            }
            if p["cwd"].is_string() {
                state.project = project(p.get("cwd"));
            }
            return None;
        }
        if p["type"] != "token_count" {
            return None;
        }
        let ts = parse_ts(&v)?;
        if let Some(rl) = p.get("rate_limits").filter(|r| r.is_object()) {
            let newest = state.limits.first().and_then(|l| l.seen_at);
            if newest.is_none_or(|n| ts >= n) {
                state.limits = ["primary", "secondary"]
                    .iter()
                    .filter_map(|k| rl.get(*k).filter(|w| w.is_object()))
                    .map(|w| {
                        let minutes = u(w, "window_minutes");
                        let resets_at = w
                            .get("resets_at")
                            .and_then(Value::as_i64)
                            .and_then(|s| DateTime::from_timestamp(s, 0))
                            .map(|d| d.with_timezone(&Local));
                        Limit {
                            source: Source::Codex,
                            name: window_name(minutes),
                            window_minutes: minutes,
                            used_percent: w["used_percent"].as_f64().unwrap_or(0.0),
                            resets_at,
                            seen_at: Some(ts),
                        }
                    })
                    .collect();
            }
        }

        let info = p.get("info")?;
        let last = info.get("last_token_usage")?;
        // Forked/sub-agent rollouts copy parent history; the running total plus
        // timestamp identifies a usage event across files.
        let total = info
            .get("total_token_usage")
            .map(|t| u(t, "total_tokens"))
            .unwrap_or(0);
        let ts_raw = v.get("timestamp").and_then(Value::as_str).unwrap_or("");
        if total > 0 && state.last_total == Some(total) {
            return None;
        }
        if total > 0 {
            state.last_total = Some(total);
        }
        let input = u(last, "input_tokens");
        let cached = u(last, "cached_input_tokens");
        let ev = Event {
            ts,
            source: Source::Codex,
            project: state.project.clone(),
            model: state
                .model
                .clone()
                .unwrap_or_else(|| "gpt (unknown)".into()),
            input: input.saturating_sub(cached),
            // reasoning_output_tokens are already included in output_tokens.
            output: u(last, "output_tokens"),
            cache_write: u(last, "cache_write_input_tokens"),
            cache_read: cached,
        };
        Some((format!("x:{ts_raw}:{total}"), ev))
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(hay, needle).is_some()
}

fn gemini_line(line: &[u8], path: &Path) -> Option<(String, Event)> {
    if !contains(line, b"\"tokens\"") {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    if v["type"] != "gemini" {
        return None;
    }
    let t = v.get("tokens")?;
    let cached = u(t, "cached");
    let folder = path.parent()?.parent()?.file_name()?.to_string_lossy();
    Some((
        format!("g:{}", v["id"].as_str()?),
        Event {
            source: Source::Gemini,
            ts: parse_ts(&v)?,
            project: folder.into_owned(),
            model: v["model"].as_str().unwrap_or("unknown").into(),
            input: u(t, "input").saturating_sub(cached) + u(t, "tool"),
            output: u(t, "output") + u(t, "thoughts"),
            cache_read: cached,
            cache_write: 0,
        },
    ))
}

fn opencode_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))?;
    Some(base.join("opencode/opencode.db"))
}

fn read_opencode(path: &Path) -> Vec<Event> {
    use rusqlite::{Connection, OpenFlags};
    let Ok(db) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return vec![];
    };
    let Ok(mut q)=db.prepare("SELECT m.time_created, json_extract(m.data,'$.modelID'),json_extract(m.data,'$.tokens'),s.directory
        FROM message m JOIN session s ON s.id=m.session_id WHERE json_extract(m.data,'$.role')='assistant'") else{return vec![]};
    let Ok(rows) = q.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    }) else {
        return vec![];
    };
    rows.flatten()
        .filter_map(|(ms, model, raw, dir)| {
            let t: Value = serde_json::from_str(&raw).ok()?;
            let e = Event {
                ts: DateTime::from_timestamp_millis(ms)?.with_timezone(&Local),
                model,
                source: Source::OpenCode,
                project: project(Some(&Value::String(dir))),
                input: u(&t, "input"),
                output: u(&t, "output") + u(&t, "reasoning"),
                cache_read: u(&t["cache"], "read"),
                cache_write: u(&t["cache"], "write"),
            };
            (e.total() > 0).then_some(e)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn claude_cache_partial_and_dedupe() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("log.jsonl");
        let row = r#"{"timestamp":"2026-01-01T00:00:00Z","cwd":"/home/me/Atlas","requestId":"r","message":{"id":"a","content":"PRIVATE MESSAGE","model":"x","usage":{"input_tokens":2,"cache_creation_input_tokens":5,"cache_read_input_tokens":10,"output_tokens":3}}}"#;
        std::fs::write(
            &p,
            format!("{row}\n{row}\n{}", row.replace("\"a\"", "\"b\"")),
        )
        .unwrap();
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        let mut s = Scanner {
            db: Some(db),
            ..Default::default()
        };
        let load = |s: &mut Scanner| {
            s.read_file(&p, Source::Claude, p.metadata().unwrap().len(), 1)
                .unwrap()
        };
        load(&mut s);
        assert_eq!(s.events.len(), 1);
        assert_eq!(s.events[0].total(), 20);
        assert_eq!(s.events[0].project, "Atlas");
        let bytes: Vec<u8> =
            s.db.as_ref()
                .unwrap()
                .query_row("SELECT records FROM batches", [], |r| r.get(0))
                .unwrap();
        assert!(!contains(&bytes, b"PRIVATE MESSAGE"));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(b"\n")
            .unwrap();
        load(&mut s);
        assert_eq!(s.events.len(), 2);
        let mut warm = Scanner {
            db: s.db,
            ..Default::default()
        };
        load(&mut warm);
        assert_eq!(warm.events.len(), 2);
        std::fs::write(&p, format!("{row}\n")).unwrap();
        let mut short = Scanner {
            db: warm.db,
            ..Default::default()
        };
        load(&mut short);
        assert_eq!(short.events.len(), 1);
        let count: i64 = short
            .db
            .unwrap()
            .query_row("SELECT COUNT(*) FROM batches", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }
    #[test]
    fn codex_cached_and_repeated_totals() {
        let mut state = FileState::default();
        Scanner::codex_line(
            br#"{"type":"turn_context","payload":{"model":"sample","cwd":"C:\\work\\demo"}}"#,
            &mut state,
        );
        let row=br#"{"timestamp":"2026-01-02T12:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":16},"last_token_usage":{"input_tokens":12,"cached_input_tokens":10,"output_tokens":4,"reasoning_output_tokens":2}}}}"#;
        let (_, e) = Scanner::codex_line(row, &mut state).unwrap();
        assert_eq!((e.total(), e.input, e.output), (16, 2, 4));
        assert_eq!(e.project, "demo");
        assert_eq!(e.model, "sample");
        assert!(Scanner::codex_line(row, &mut state).is_none());
    }
    #[test]
    fn gemini_counts_thoughts_once() {
        let (_,e)=gemini_line(br#"{"type":"gemini","id":"1","timestamp":"2026-01-01T00:00:00Z","tokens":{"input":50,"cached":10,"thoughts":5,"output":7}}"#,Path::new("Atlas/chats/a.jsonl")).unwrap();
        assert_eq!((e.total(), e.cache_read, e.output), (62, 10, 12));
    }
    #[test]
    fn opencode_assistant_only() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("opencode.db");
        let db = rusqlite::Connection::open(&p).unwrap();
        db.execute_batch(r#"CREATE TABLE session(id TEXT,directory TEXT);CREATE TABLE message(session_id TEXT,time_created INTEGER,data TEXT);
          INSERT INTO session VALUES('s','/work/Atlas');
          INSERT INTO message VALUES('s',1000,'{"role":"assistant","modelID":"x","tokens":{"input":1,"output":2,"cache":{"read":3,"write":4}}}'),('s',2000,'{"role":"user"}');"#).unwrap();
        let rows = read_opencode(&p);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].total(), 10);
    }
}
