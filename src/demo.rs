//! `TOKENWATCH_DEMO=1`: run with made-up usage, for screenshots and UI work.
//!
//! Reads no logs, saves no preferences, and can run next to a
//! real copy of the app.

use crate::claude_link::{ClaudeLimits, LinkState};
use crate::usage::{Event, Limit, Source};
use crate::{Prefs, Snapshot};
use chrono::{DateTime, Duration, Local};
use std::sync::Arc;

pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TOKENWATCH_DEMO").is_some())
}

pub fn prefs() -> Prefs {
    Prefs {
        overlay: true,
        tray: false,
        ..Default::default()
    }
}

/// Small deterministic generator, so screenshots are repeatable.
struct Rng(u64);

impl Rng {
    /// Uniform in `lo..hi`.
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        lo + self.0 % (hi - lo)
    }
}

fn event(rng: &mut Rng, ts: DateTime<Local>) -> Event {
    let (source, model) = match rng.range(0, 10) {
        0..=3 => (Source::Claude, "claude-sonnet-4-5"),
        4..=5 => (Source::Claude, "claude-opus-4-5"),
        6 => (Source::Claude, "claude-haiku-4-5"),
        _ => (Source::Codex, "gpt-5-codex"),
    };
    let claude = source == Source::Claude;
    Event {
        ts,
        source,
        model: model.into(),
        project: ["Atlas", "Orchard", "Workbench"][rng.range(0, 3) as usize].into(),
        input: rng.range(200, 4_000),
        output: rng.range(150, 2_500),
        cache_write: if claude { rng.range(500, 9_000) } else { 0 },
        cache_read: rng.range(20_000, 140_000),
    }
}

pub fn snapshot() -> Snapshot {
    let now = Local::now();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut events = Vec::new();
    for day in 1..60 {
        // Busier weeks and quieter days, but never an exact pattern.
        let count = if day % 7 < 2 {
            rng.range(15, 60)
        } else {
            rng.range(110, 320)
        };
        for _ in 0..count {
            let ago = Duration::days(day) + Duration::minutes(rng.range(0, 600) as i64);
            events.push(event(&mut rng, now - ago));
        }
    }
    // Today: spread from midnight until now, with the last one just now.
    let midnight = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(Local).earliest());
    let secs = midnight.map_or(3600, |m| (now - m).num_seconds().max(60)) as u64;
    for _ in 0..180 {
        let ago = Duration::seconds(rng.range(0, secs) as i64);
        events.push(event(&mut rng, now - ago));
    }
    events.push(event(&mut rng, now));
    events.sort_by_key(|e| e.ts);

    let limit = |source, name: &str, window_minutes, used_percent, resets: Duration| Limit {
        source,
        name: name.into(),
        window_minutes,
        used_percent,
        resets_at: Some(now + resets),
        seen_at: Some(now),
    };
    let claude = vec![
        limit(Source::Claude, "5-hour", 300, 42.0, Duration::minutes(134)),
        limit(
            Source::Claude,
            "Weekly",
            10080,
            61.0,
            Duration::minutes(4_510),
        ),
    ];
    Snapshot {
        events: Arc::new(events),
        codex_limits: vec![limit(
            Source::Codex,
            "Weekly",
            10080,
            28.0,
            Duration::minutes(7_390),
        )],
        claude_limits: Some(ClaudeLimits {
            desktop: false,
            limits: claude,
            updated_at: Some(now),
        }),
        desktop_enabled: false,
        link: Some(LinkState::Connected),
        generation: 1,
        last_scan: Some(now),
    }
}
