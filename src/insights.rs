//! Local reporting, plan utilization trends and opt-in notifications.
use crate::{AggCache, App, Filter, Range, Totals, demo, usage::Limit};
use chrono::{DateTime, Datelike, Duration, Local};
use std::{
    collections::{HashMap, VecDeque},
    io::Write,
    sync::{Arc, Mutex},
};

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct Options {
    pub offline: bool,
    pub alerts: bool,
    pub thresholds: [u8; 3],
    pub resets: bool,
    pub budget: f64,
    pub burn: u64,
    pub updates: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            offline: false,
            alerts: false,
            thresholds: [75, 90, 100],
            resets: true,
            budget: 0.,
            burn: 0,
            updates: false,
        }
    }
}

#[derive(Default)]
struct Trend {
    samples: VecDeque<(DateTime<Local>, f64)>,
    reset: Option<DateTime<Local>>,
    high: f64,
}
impl Trend {
    fn record(&mut self, l: &Limit, now: DateTime<Local>) -> Option<DateTime<Local>> {
        let seen = l.seen_at?;
        // Desktop snapshots have no reset timestamp. A drop is the only
        // indication of a new window, so re-arm its percentage thresholds.
        if l.resets_at.is_none() {
            if self.reset.take().is_some() || l.used_percent < self.high {
                self.high = 0.;
            }
            self.samples.clear();
            return None;
        }
        let end = l.resets_at?;
        if self.reset != Some(end)
            || self
                .samples
                .back()
                .is_some_and(|(_, v)| *v > l.used_percent)
        {
            self.samples.clear();
            self.reset = Some(end);
            self.high = 0.;
        }
        if now >= end || now - seen > Duration::minutes(15) {
            return None;
        }
        if self.samples.back().is_none_or(|(t, _)| *t < seen) {
            self.samples.push_back((seen, l.used_percent));
        }
        while self
            .samples
            .front()
            .is_some_and(|(t, _)| seen - *t > Duration::hours(1))
        {
            self.samples.pop_front();
        }
        let (first, pct) = self.samples.front()?;
        let seconds = (seen - *first).num_seconds();
        let gain = l.used_percent - pct;
        if seconds < 180 || gain <= 0. || l.used_percent >= 100. {
            return None;
        }
        let remaining = (100. - l.used_percent) * seconds as f64 / gain;
        if remaining > (end - seen).num_seconds() as f64 {
            return None;
        }
        let eta = seen + Duration::seconds(remaining.ceil() as i64);
        (eta > now && eta < end).then_some(eta)
    }
}

pub struct Insights {
    pub dates: [String; 2],
    pub dates_open: bool,
    pub feedback: String,
    pub forecasts: HashMap<String, DateTime<Local>>,
    trends: HashMap<String, Trend>,
    month_cache: AggCache,
    pub month: Totals,
    budget_hit: bool,
    fast: bool,
    pub update: Arc<Mutex<String>>,
    pub notification_status: Arc<Mutex<String>>,
    tray_label: String,
    last_tick: i64,
}
impl Insights {
    pub fn new(options: &Options) -> Self {
        let today = Local::now().date_naive();
        let data = Self {
            dates: [(today - Duration::days(6)).to_string(), today.to_string()],
            dates_open: false,
            feedback: String::new(),
            forecasts: Default::default(),
            trends: Default::default(),
            month_cache: Default::default(),
            month: Default::default(),
            budget_hit: false,
            fast: false,
            update: Default::default(),
            notification_status: Default::default(),
            tray_label: String::new(),
            last_tick: 0,
        };
        if options.updates && !options.offline && !demo::on() {
            data.check_update();
        }
        data
    }
    pub fn notify(&self, body: String, test: bool) {
        let status = self.notification_status.clone();
        std::thread::spawn(move || {
            *status.lock().unwrap() = match crate::notifications::send(&body) {
                Ok(()) if test => {
                    "Test sent. Check your system notification settings if it doesn’t appear."
                        .into()
                }
                Ok(()) => String::new(),
                Err(e) => format!("Notification failed: {e}"),
            };
        });
    }

    pub fn check_update(&self) {
        let state = self.update.clone();
        *state.lock().unwrap() = "Checking…".into();
        std::thread::spawn(move || {
            let result = (|| {
                let mut response =
                    ureq::get("https://api.github.com/repos/B055-dev/tokenwatch/releases/latest")
                        .header("User-Agent", "tokenwatch")
                        .config()
                        .timeout_global(Some(std::time::Duration::from_secs(12)))
                        .build()
                        .call()
                        .ok()?;
                let v: serde_json::Value =
                    serde_json::from_str(&response.body_mut().read_to_string().ok()?).ok()?;
                let latest =
                    semver::Version::parse(v["tag_name"].as_str()?.trim_start_matches('v')).ok()?;
                Some(
                    if latest > semver::Version::parse(env!("CARGO_PKG_VERSION")).ok()? {
                        format!("Version {latest} available")
                    } else {
                        "Up to date".into()
                    },
                )
            })();
            *state.lock().unwrap() = result.unwrap_or_else(|| "Update check failed".into());
        });
    }
}
impl App {
    pub fn monitor(&mut self) {
        let now = Local::now();
        let data = &mut self.insights;
        if data.last_tick == now.timestamp() {
            return;
        }
        data.last_tick = now.timestamp();
        let (mut limits, events, generation, terminal_active) = {
            let s = self.snap.lock().unwrap();
            let mut limits = s.codex_limits.clone();
            if let Some(c) = &s.claude_limits {
                limits.extend_from_slice(&c.limits);
            }
            (
                limits,
                s.events.clone(),
                s.generation,
                s.link == Some(crate::LinkState::Connected),
            )
        };
        let opts = &self.prefs.options;
        let mut messages = vec![];
        if !terminal_active {
            let prefix = format!("{}:", crate::Source::Claude.label());
            data.trends.retain(|key, t| {
                !key.starts_with(&prefix) || (self.prefs.claude_desktop && t.reset.is_none())
            });
        }
        for (key, trend) in &mut data.trends {
            if trend.reset.is_some_and(|r| r <= now) && trend.high > 0. {
                if opts.resets {
                    messages.push(format!("{key} reset"));
                }
                trend.high = 0.;
            }
        }
        data.forecasts.clear();
        for l in &limits {
            let key = l.key();
            let trend = data.trends.entry(key.clone()).or_default();
            if let Some(eta) = trend.record(l, now) {
                data.forecasts.insert(key, eta);
            }
            if l.resets_at.is_some_and(|r| r <= now) {
                continue;
            }
            if let Some(p) = opts
                .thresholds
                .iter()
                .copied()
                .filter(|p| f64::from(*p) > trend.high && f64::from(*p) <= l.used_percent)
                .max()
            {
                messages.push(format!("{} reached {p}%", l.short_label()));
            }
            trend.high = trend.high.max(l.used_percent);
        }
        limits.retain(|l| l.resets_at.is_none_or(|r| r > now));
        if let Some(tray) = &self.tray {
            let label = crate::usage::overlay_limit(&limits, self.prefs.overlay_limit.as_deref())
                .map(|l| format!("{} {:.0}%", l.short_label(), l.used_percent))
                .unwrap_or_default();
            if label != data.tray_label {
                tray.set_usage(&label);
                data.tray_label = label;
            }
        } else {
            data.tray_label.clear();
        }
        let today = now.date_naive();
        data.month = data
            .month_cache
            .get(
                &events,
                generation,
                Range::Custom(today.with_day(1).unwrap(), today),
                Filter::Both,
                &self.pricing,
                now,
            )
            .total;
        let over = opts.budget > 0. && data.month.cost >= opts.budget;
        if over && !data.budget_hit {
            messages.push(format!("Monthly estimate passed ${:.2}", opts.budget));
        }
        data.budget_hit = over;
        let burn = events
            .iter()
            .rev()
            .take_while(|e| now - e.ts < Duration::minutes(5))
            .map(|e| e.total())
            .sum::<u64>()
            / 5;
        let fast = opts.burn > 0 && burn >= opts.burn;
        if fast && !data.fast {
            messages.push(format!("{burn} tokens/min over the last five minutes"));
        }
        data.fast = fast;
        if opts.alerts && !messages.is_empty() && !demo::on() {
            data.notify(messages.join("\n"), false);
        }
    }

    pub fn export(
        &self,
        events: &[crate::usage::Event],
        now: DateTime<Local>,
        json: bool,
    ) -> std::io::Result<std::path::PathBuf> {
        let dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .ok_or_else(|| std::io::Error::other("No export directory"))?;
        let ext = if json { "json" } else { "csv" };
        let dest = dir.join(format!(
            "tokenwatch-{}.{ext}",
            now.format("%Y%m%d-%H%M%S-%3f")
        ));
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let mut out = std::io::BufWriter::new(&mut file);
        write_report(
            &mut out,
            events,
            now,
            self.range,
            self.filter,
            self.pricing.lock().unwrap().as_mut(),
            json,
        )?;
        out.flush()?;
        drop(out);
        file.persist_noclobber(&dest)?;
        Ok(dest)
    }
}

fn write_report(
    mut out: impl Write,
    events: &[crate::usage::Event],
    now: DateTime<Local>,
    range: Range,
    filter: Filter,
    mut pricing: Option<&mut crate::Pricing>,
    json: bool,
) -> std::io::Result<()> {
    let start = crate::range_start(range, now, events);
    if json {
        write!(out, "[")?
    } else {
        writeln!(
            out,
            "timestamp,tool,project,model,input,output,cache_read,cache_write,estimated_usd"
        )?;
    }
    for (i, e) in events
        .iter()
        .filter(|e| filter.allows(e.source) && e.ts >= start && e.ts.date_naive() <= range.end(now))
        .enumerate()
    {
        let cost = pricing.as_deref_mut().and_then(|p| p.cost(e));
        if json {
            if i > 0 {
                write!(out, ",")?;
            }
            let mut row = serde_json::to_value(e)?;
            row["estimated_usd"] = serde_json::json!(cost);
            serde_json::to_writer(&mut out, &row)?;
        } else {
            writeln!(
                out,
                "{},{},{},{},{},{},{},{},{}",
                e.ts.to_rfc3339(),
                e.source.label(),
                csv(&e.project),
                csv(&e.model),
                e.input,
                e.output,
                e.cache_read,
                e.cache_write,
                cost.map(|x| x.to_string()).unwrap_or_default()
            )?;
        }
    }
    if json {
        writeln!(out, "]")?;
    }
    Ok(())
}

fn csv(s: &str) -> String {
    let prefix =
        if s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\t', '\r', '\n']) {
            "'"
        } else {
            ""
        };
    format!("\"{prefix}{}\"", s.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trend_needs_recent_observations_in_same_window() {
        let now = Local::now();
        let mut t = Trend::default();
        let mut l = Limit {
            source: crate::Source::Codex,
            name: "5-hour".into(),
            used_percent: 50.,
            seen_at: Some(now - Duration::minutes(5)),
            resets_at: Some(now + Duration::hours(2)),
            window_minutes: 300,
        };
        assert!(t.record(&l, now).is_none());
        l.used_percent = 60.;
        l.seen_at = Some(now);
        assert_eq!(t.record(&l, now), Some(now + Duration::minutes(20)));
        assert!(t.record(&l, now + Duration::minutes(16)).is_none());
        l.resets_at = Some(now + Duration::hours(5));
        assert!(t.record(&l, now).is_none());
    }
    #[test]
    fn desktop_alerts_rearm_after_a_drop() {
        let now = Local::now();
        let mut trend = Trend {
            high: 90.,
            ..Default::default()
        };
        let mut sample = Limit {
            source: crate::Source::Claude,
            name: "Weekly".into(),
            window_minutes: 10080,
            used_percent: 91.,
            resets_at: None,
            seen_at: Some(now),
        };
        assert!(trend.record(&sample, now).is_none());
        assert_eq!(trend.high, 90.);
        sample.used_percent = 1.;
        assert!(trend.record(&sample, now).is_none());
        assert_eq!(trend.high, 0.);
    }

    #[test]
    fn spreadsheet_text() {
        assert_eq!(csv("=x"), "\"'=x\"");
        assert_eq!(csv("a,\"b"), "\"a,\"\"b\"");
    }

    #[test]
    fn reports_respect_source_and_inclusive_dates() {
        let now = Local::now();
        let snapshot = crate::demo::snapshot();
        let range = Range::Custom(now.date_naive(), now.date_naive());
        let mut buf = vec![];
        let filter = Filter::Only(crate::Source::Claude);
        write_report(&mut buf, &snapshot.events, now, range, filter, None, true).unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&buf).unwrap();
        assert!(!rows.is_empty());
        for row in &rows {
            assert_eq!(row["source"], "Claude");
            assert!(row["estimated_usd"].is_null());
            let ts: DateTime<Local> = serde_json::from_value(row["ts"].clone()).unwrap();
            assert_eq!(ts.date_naive(), now.date_naive());
        }
        buf.clear();
        write_report(
            &mut buf,
            &snapshot.events,
            now,
            range,
            filter,
            Some(&mut crate::Pricing::sample()),
            false,
        )
        .unwrap();
        let csv = String::from_utf8(buf).unwrap();
        assert_eq!(csv.lines().count(), rows.len() + 1);
        assert!(csv.lines().skip(1).all(|row| !row.ends_with(',')));
    }
}
