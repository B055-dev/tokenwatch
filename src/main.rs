#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod claude_link;
mod claude_usage;
mod demo;
mod island;
mod pricing;
mod single_instance;
mod theme;
mod tray;
mod ui;
mod usage;

use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Timelike};
use claude_link::{ClaudeLimits, LinkState};
use eframe::egui;
use pricing::Pricing;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use usage::{Event, Limit, Scanner, Source};

const POLL: std::time::Duration = std::time::Duration::from_secs(2);

/// Release builds are GUI-subsystem apps with no console, so command-line
/// flags would print nothing in a terminal. Attach to the parent console when
/// output isn't already redirected (Claude Code pipes `--statusline`).
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h.is_null() || h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    if std::env::args().skip(1).any(|a| a.starts_with("--") && a != autostart::MINIMIZED_FLAG) {
        attach_console();
    }
    if claude_link::is_statusline_invocation() {
        claude_link::run_statusline();
        return Ok(());
    }
    for (flag, connect) in [("--connect-claude", true), ("--disconnect-claude", false)] {
        if std::env::args().any(|a| a == flag) {
            let r = if connect { claude_link::connect() } else { claude_link::disconnect() };
            match r {
                Ok(()) => println!("ok: {:?}", claude_link::link_state()),
                Err(e) => println!("error: {e}"),
            }
            return Ok(());
        }
    }
    // `--autostart on|off`: handy for installers and scripts.
    if let Some(i) = std::env::args().position(|a| a == "--autostart") {
        let on = std::env::args().nth(i + 1).as_deref() == Some("on");
        match autostart::set(on) {
            Ok(()) => println!("autostart: {}", if autostart::is_enabled() { "on" } else { "off" }),
            Err(e) => println!("error: {e}"),
        }
        return Ok(());
    }
    if std::env::args().any(|a| a == "--claude-usage") {
        match claude_usage::fetch_raw() {
            Ok(v) => {
                println!("raw: {v}");
                for l in claude_usage::parse(&v) {
                    println!("{:<16} {:>5.1}%  resets {:?}", l.name, l.used_percent, l.resets_at);
                }
            }
            Err(e) => println!("status: {e:?}"),
        }
        return Ok(());
    }
    if std::env::args().any(|a| a == "--summary") {
        print_summary();
        return Ok(());
    }
    if std::env::args().any(|a| a == "--dump") {
        dump();
        return Ok(());
    }
    // A second launch just brings the running copy forward.
    if !demo::on() && !single_instance::acquire() {
        return Ok(());
    }
    let prefs = Prefs::load();
    let minimized = std::env::args().any(|a| a == autostart::MINIMIZED_FLAG);
    // Start hidden in the tray when launched at sign-in (if the tray is on).
    let start_hidden = minimized && prefs.tray && tray::supported();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_visible(!start_hidden)
            .with_title("tokenwatch")
            .with_icon(Arc::new(theme::icon()))
            .with_inner_size([1060.0, 900.0])
            .with_min_inner_size([980.0, 560.0]),
        // OpenGL supports per-pixel transparency on Windows (needed for the overlay).
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "tokenwatch",
        opts,
        Box::new(move |cc| {
            if minimized && !start_hidden {
                cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            Ok(Box::new(App::new(&cc.egui_ctx, prefs, start_hidden)))
        }),
    )
}

// ---- shared state written by background threads ---------------------------------

#[derive(Default)]
pub struct Snapshot {
    pub events: Arc<Vec<Event>>,
    pub codex_limits: Vec<Limit>,
    pub claude_limits: Option<ClaudeLimits>,
    pub claude_api: Option<claude_usage::Fetch>,
    pub link: Option<LinkState>,
    pub generation: u64,
    pub last_scan: Option<DateTime<Local>>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Range {
    Today,
    Week,
    Month,
    All,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    Both,
    Only(Source),
}

impl Filter {
    pub fn allows(self, s: Source) -> bool {
        match self {
            Filter::Both => true,
            Filter::Only(x) => x == s,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Totals {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub cost: f64,
    pub priced: bool,
    pub count: usize,
}

impl Totals {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write + self.cache_read
    }
    fn add(&mut self, e: &Event, cost: Option<f64>) {
        self.input += e.input;
        self.output += e.output;
        self.cache_write += e.cache_write;
        self.cache_read += e.cache_read;
        self.count += 1;
        if let Some(c) = cost {
            self.cost += c;
            self.priced = true;
        }
    }
}

pub struct Bucket {
    pub label: String,
    pub long_label: String,
    pub claude: u64,
    pub codex: u64,
}

/// Everything derived from the event list for one (range, filter) view.
pub struct Agg {
    pub total: Totals,
    pub claude: Totals,
    pub codex: Totals,
    pub models: Vec<(Source, String, Totals)>,
    pub buckets: Vec<Bucket>,
    pub hourly: bool,
}

/// Small persisted UI preferences.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub overlay: bool,
    /// Opt-in: read Claude limits via the Claude Code CLI login.
    pub claude_api: bool,
    /// Show a tray icon; closing or minimizing the window hides it there.
    pub tray: bool,
    /// Limit shown in the overlay gauge (`Limit::key`); None = closest to running out.
    pub overlay_limit: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { overlay: false, claude_api: false, tray: true, overlay_limit: None }
    }
}

impl Prefs {
    fn path() -> Option<std::path::PathBuf> {
        dirs::data_local_dir().map(|d| d.join("tokenwatch").join("prefs.json"))
    }
    fn load() -> Self {
        if demo::on() {
            return demo::prefs();
        }
        Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save(&self) {
        if demo::on() {
            return;
        }
        if let Some(p) = Self::path() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(p, serde_json::to_vec(self).unwrap_or_default());
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
struct AggKey {
    generation: u64,
    range: Range,
    filter: Filter,
    priced: bool,
    day: NaiveDate,
}

pub struct App {
    snap: Arc<Mutex<Snapshot>>,
    pricing: Arc<Mutex<Option<Pricing>>>,
    pub range: Range,
    pub filter: Filter,
    cache: AggCache,
    pub confirm_connect: bool,
    pub prefs: Prefs,
    pub copied_at: Option<f64>,
    island: Arc<island::Island>,
    api_enabled: Arc<AtomicBool>,
    pub notice: Option<(String, bool)>,
    tray: Option<tray::Tray>,
    tray_queue: tray::Queue,
    /// The main window is hidden in the tray.
    hidden: bool,
    shown_at: std::time::Instant,
    /// eframe shows the window after its first frame; re-hide it this many times.
    pending_hide: u8,
    quitting: bool,
    pub settings_open: bool,
    pub autostart: bool,
}

impl App {
    fn new(ctx: &egui::Context, prefs: Prefs, start_hidden: bool) -> Self {
        theme::apply(ctx);
        let start = if demo::on() { demo::snapshot() } else { Snapshot::default() };
        let snap = Arc::new(Mutex::new(start));
        let pricing = Arc::new(Mutex::new(None));
        let api_enabled = Arc::new(AtomicBool::new(prefs.claude_api));

        // Claude usage endpoint poller (only does anything while opted in).
        if !demo::on() {
            let snap = snap.clone();
            let ctx = ctx.clone();
            let enabled = api_enabled.clone();
            std::thread::spawn(move || {
                use claude_usage::Status;
                // Resume the saved schedule: never request earlier than allowed,
                // even across restarts, and show the last good values meanwhile.
                let saved = claude_usage::load_state();
                let mut not_before = saved.as_ref().map_or(Local::now(), |s| s.not_before);
                // Consecutive rate-limit / error responses, for backoff.
                let mut strikes: u32 = saved.as_ref().map_or(0, |s| s.strikes);
                let mut last_good: Option<(Vec<Limit>, DateTime<Local>)> = saved
                    .and_then(|s| Some((s.limits, s.fetched_at?)))
                    .filter(|(l, _)| !l.is_empty());
                let mut shown_saved = false;
                loop {
                    if !enabled.load(Ordering::SeqCst) {
                        snap.lock().unwrap().claude_api = None;
                        shown_saved = false;
                    } else if Local::now() < not_before {
                        if !shown_saved {
                            shown_saved = true;
                            let (limits, at) = last_good.clone().unwrap_or((Vec::new(), Local::now()));
                            snap.lock().unwrap().claude_api = Some(claude_usage::Fetch {
                                // Still inside a backoff from an earlier run.
                                status: if strikes > 0 { Status::RateLimited(None) } else { Status::Ok },
                                limits,
                                fetched_at: at,
                                next_at: Some(not_before),
                            });
                            ctx.request_repaint();
                        }
                    } else {
                        let mut f = claude_usage::fetch();
                        let backoff = |strikes: u32| (300u64 << strikes.min(3)).min(1800);
                        let wait = match &f.status {
                            Status::Ok => {
                                strikes = 0;
                                claude_usage::POLL_SECS
                            }
                            // Honor the server's Retry-After, else 5, 10, 20, 30 min.
                            Status::RateLimited(after) => {
                                let w = after.unwrap_or(0).max(backoff(strikes));
                                strikes += 1;
                                w
                            }
                            Status::Failed(_) => {
                                let w = backoff(strikes);
                                strikes += 1;
                                w
                            }
                            // Re-checks the credentials file first, so usually no request.
                            Status::NotSignedIn | Status::Expired => 120,
                        };
                        not_before = Local::now() + Duration::seconds(wait as i64);
                        f.next_at = Some(not_before);
                        if matches!(f.status, Status::Ok) && !f.limits.is_empty() {
                            last_good = Some((f.limits.clone(), f.fetched_at));
                        }
                        let (good, at) = match &last_good {
                            Some((l, t)) => (l.as_slice(), Some(*t)),
                            None => (&[][..], None),
                        };
                        claude_usage::save_state(good, at, not_before, strikes);
                        let mut s = snap.lock().unwrap();
                        // Keep the last good numbers through transient failures.
                        let keep = matches!(f.status, Status::Failed(_) | Status::RateLimited(_));
                        let prev = s.claude_api.take();
                        s.claude_api = Some(match (keep, prev) {
                            (true, Some(p)) if !p.limits.is_empty() => claude_usage::Fetch {
                                status: f.status,
                                limits: p.limits,
                                fetched_at: p.fetched_at,
                                next_at: f.next_at,
                            },
                            _ => f,
                        });
                        drop(s);
                        ctx.request_repaint();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            });
        }

        if !demo::on() {
            let snap = snap.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let mut scanner = Scanner::default();
                loop {
                    let changed = scanner.scan();
                    let file = claude_link::read_limits();
                    let link = claude_link::link_state();
                    {
                        let mut s = snap.lock().unwrap();
                        if changed || s.generation == 0 {
                            s.events = Arc::new(scanner.events.clone());
                            s.generation += 1;
                        }
                        s.codex_limits = scanner.codex_limits.clone();
                        // Prefer the usage endpoint when it has data.
                        s.claude_limits = match &s.claude_api {
                            Some(f) if !f.limits.is_empty() => Some(ClaudeLimits {
                                limits: f.limits.clone(),
                                updated_at: Some(f.fetched_at),
                            }),
                            _ if link == LinkState::Connected => file,
                            _ => None,
                        };
                        s.link = Some(link);
                        s.last_scan = Some(Local::now());
                    }
                    ctx.request_repaint();
                    std::thread::sleep(POLL);
                }
            });
        }
        {
            let pricing = pricing.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let p = Pricing::load();
                *pricing.lock().unwrap() = Some(p);
                ctx.request_repaint();
            });
        }

        let mut app = App {
            range: if demo::on() { Range::Month } else { Range::Today },
            filter: Filter::Both,
            cache: AggCache::default(),
            confirm_connect: false,
            notice: None,
            prefs,
            api_enabled,
            copied_at: None,
            island: Arc::new(island::Island::new(snap.clone(), pricing.clone())),
            snap,
            pricing,
            tray: None,
            tray_queue: tray::queue(),
            hidden: start_hidden,
            shown_at: std::time::Instant::now(),
            pending_hide: if start_hidden { 3 } else { 0 },
            quitting: false,
            settings_open: false,
            autostart: autostart::is_enabled(),
        };
        app.set_tray(ctx, app.prefs.tray);
        app.island.set_chosen(app.prefs.overlay_limit.clone());
        if !demo::on() {
            // A second launch asks us to show the window.
            let queue = app.tray_queue.clone();
            let ctx = ctx.clone();
            single_instance::listen(move || {
                queue.lock().unwrap().push(tray::Action::Show);
                ctx.request_repaint();
            });
        }
        app
    }

    /// Create or remove the tray icon.
    pub fn set_tray(&mut self, ctx: &egui::Context, on: bool) {
        self.prefs.tray = on;
        if !on || !tray::supported() {
            self.tray = None;
            return;
        }
        if self.tray.is_none() {
            match tray::Tray::new(ctx, self.tray_queue.clone(), self.prefs.overlay) {
                Ok(t) => self.tray = Some(t),
                Err(e) => self.notice = Some((format!("Couldn't create the tray icon: {e}"), true)),
            }
        }
    }

    pub fn set_autostart(&mut self, on: bool) {
        match autostart::set(on) {
            Ok(()) => self.autostart = autostart::is_enabled(),
            Err(e) => self.notice = Some((format!("Couldn't change startup setting: {e}"), true)),
        }
    }

    /// Choose the limit the overlay gauge shows (None = automatic).
    pub fn set_overlay_limit(&mut self, key: Option<String>) {
        self.island.set_chosen(key.clone());
        self.prefs.overlay_limit = key;
        self.prefs.save();
    }

    pub fn set_overlay(&mut self, on: bool) {
        self.prefs.overlay = on;
        self.island.reset();
        self.prefs.save();
        if let Some(t) = &self.tray {
            t.set_overlay_checked(on);
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        self.shown_at = std::time::Instant::now();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    pub fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

}

/// Memoizes the aggregate for one (range, filter) view until new events arrive.
#[derive(Default)]
pub struct AggCache(Option<(AggKey, Arc<Agg>)>);

impl AggCache {
    pub fn get(
        &mut self,
        events: &[Event],
        generation: u64,
        range: Range,
        filter: Filter,
        pricing: &Mutex<Option<Pricing>>,
        now: DateTime<Local>,
    ) -> Arc<Agg> {
        let mut pricing = pricing.lock().unwrap();
        let key = AggKey { generation, range, filter, priced: pricing.is_some(), day: now.date_naive() };
        if let Some((k, a)) = &self.0
            && *k == key {
                return a.clone();
            }
        let start = range_start(range, now, events);
        let mut total = Totals::default();
        let mut claude = Totals::default();
        let mut codex = Totals::default();
        let mut models: std::collections::HashMap<(Source, &str), Totals> = Default::default();

        let hourly = range == Range::Today;
        let days = (now.date_naive() - start.date_naive()).num_days() + 1;
        let step = if hourly { 0 } else if days > 120 { 7 } else { 1 };
        let n = if hourly { 24 } else { (days as usize).div_ceil(step as usize) };
        let mut buckets: Vec<Bucket> = (0..n)
            .map(|i| {
                let (label, long_label) = if hourly {
                    (format!("{i:02}:00"), format!("{i:02}:00 – {:02}:00", (i + 1) % 24))
                } else {
                    let d = start.date_naive() + Duration::days(i as i64 * step);
                    let l = d.format("%b %-d").to_string();
                    let long = if step == 7 {
                        format!("Week of {}", d.format("%b %-d, %Y"))
                    } else {
                        d.format("%A, %b %-d").to_string()
                    };
                    (l, long)
                };
                Bucket { label, long_label, claude: 0, codex: 0 }
            })
            .collect();

        for e in events.iter().filter(|e| e.ts >= start && filter.allows(e.source)) {
            let c = pricing.as_mut().and_then(|p| p.cost(e));
            total.add(e, c);
            match e.source {
                Source::Claude => claude.add(e, c),
                Source::Codex => codex.add(e, c),
            }
            models.entry((e.source, e.model.as_str())).or_default().add(e, c);
            let i = if hourly {
                e.ts.hour() as usize
            } else {
                ((e.ts.date_naive() - start.date_naive()).num_days() / step) as usize
            };
            if let Some(b) = buckets.get_mut(i) {
                match e.source {
                    Source::Claude => b.claude += e.total(),
                    Source::Codex => b.codex += e.total(),
                }
            }
        }
        let mut models: Vec<_> =
            models.into_iter().map(|((s, m), t)| (s, m.to_string(), t)).collect();
        models.sort_by_key(|m| std::cmp::Reverse(m.2.total()));

        let agg = Arc::new(Agg { total, claude, codex, models, buckets, hourly });
        self.0 = Some((key, agg.clone()));
        agg
    }
}

impl App {
    pub fn pricing_state(&self) -> (bool, bool) {
        let p = self.pricing.lock().unwrap();
        (p.is_none(), p.as_ref().is_some_and(|p| p.available()))
    }

    pub fn set_claude_api(&mut self, on: bool) {
        self.prefs.claude_api = on;
        self.prefs.save();
        self.api_enabled.store(on, Ordering::SeqCst);
        self.notice = on.then(|| ("Reading limits with your Claude Code login…".to_string(), false));
    }

    /// Turn off every Claude limits source.
    pub fn disconnect_claude(&mut self) {
        if self.prefs.claude_api {
            self.set_claude_api(false);
        }
        if claude_link::link_state() == LinkState::Connected {
            self.do_connect(false);
        } else {
            self.notice = Some(("Claude limits turned off.".into(), false));
        }
        let mut s = self.snap.lock().unwrap();
        s.claude_limits = None;
    }

    pub fn do_connect(&mut self, connect: bool) {
        let r = if connect { claude_link::connect() } else { claude_link::disconnect() };
        self.notice = Some(match r {
            Ok(()) if connect => (
                "Connected. Limits appear after Claude Code's next response.".into(),
                false,
            ),
            Ok(()) => ("Disconnected. Claude Code's status line was restored.".into(), false),
            Err(e) => (format!("Couldn't update Claude settings: {e}"), true),
        });
        self.snap.lock().unwrap().link = Some(claude_link::link_state());
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Opaque black: the overlay is shaped by its window region, so any
        // pixel exposed mid-animation matches the pill instead of flashing.
        [0.0, 0.0, 0.0, 1.0]
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.pending_hide > 0 {
            self.pending_hide -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        let actions: Vec<tray::Action> = std::mem::take(&mut *self.tray_queue.lock().unwrap());
        for a in actions {
            match a {
                tray::Action::Show => self.show_window(ctx),
                tray::Action::ToggleOverlay => self.set_overlay(!self.prefs.overlay),
                tray::Action::Quit => self.quit(ctx),
            }
        }
        if self.tray.is_some() && !self.quitting {
            let (close, minimized) =
                ctx.input(|i| (i.viewport().close_requested(), i.viewport().minimized));
            if close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide_window(ctx);
            } else if minimized == Some(true)
                && !self.hidden
                // Ignore the stale "minimized" flag right after restoring.
                && self.shown_at.elapsed() > std::time::Duration::from_millis(600)
            {
                self.hide_window(ctx);
            }
        }

        // Keep the overlay alive while the main window is minimized or hidden.
        if self.prefs.overlay {
            island::show(ctx, &self.island);
        }
        if let Some(key) = self.island.take_chosen_change() {
            self.prefs.overlay_limit = key;
            self.prefs.save();
        }
        if self.island.take_close_request() {
            self.set_overlay(false);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Keeps "updated 3s ago" and reset countdowns current. Data changes
        // trigger their own repaint from the scanner thread.
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));

        let (events, generation, codex_limits, claude_limits, link, last_scan, claude_api) = {
            let s = self.snap.lock().unwrap();
            (
                s.events.clone(),
                s.generation,
                s.codex_limits.clone(),
                s.claude_limits.as_ref().map(|c| ClaudeLimits {
                    limits: c.limits.clone(),
                    updated_at: c.updated_at,
                }),
                s.link.clone(),
                s.last_scan,
                s.claude_api.clone(),
            )
        };
        let now = Local::now();
        let agg = self.cache.get(&events, generation, self.range, self.filter, &self.pricing, now);
        if self.prefs.overlay {
            island::show(ui.ctx(), &self.island);
        }
        let view = ui::View {
            events: &events,
            agg: &agg,
            codex_limits: &codex_limits,
            claude_limits: claude_limits.as_ref(),
            link,
            last_scan,
            now,
            claude_api: claude_api.as_ref(),
        };
        ui::draw(self, ui, &view);
    }
}

pub fn range_start(r: Range, now: DateTime<Local>, events: &[Event]) -> DateTime<Local> {
    let midnight = |d: NaiveDate| {
        Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
            .earliest()
            .unwrap_or(now)
    };
    let today = now.date_naive();
    match r {
        Range::Today => midnight(today),
        Range::Week => midnight(today - Duration::days(6)),
        Range::Month => midnight(today - Duration::days(29)),
        Range::All => events
            .first()
            .map(|e| midnight(e.ts.date_naive()))
            .unwrap_or_else(|| midnight(today)),
    }
}

/// Print per-model totals (use a debug build to see output in a console).
fn dump() {
    let t0 = std::time::Instant::now();
    let mut s = Scanner::default();
    s.scan();
    let mut pricing = Pricing::load();
    let mut by: std::collections::BTreeMap<(&str, String), Totals> = Default::default();
    for e in &s.events {
        let c = pricing.cost(e);
        by.entry((e.source.label(), e.model.clone())).or_default().add(e, c);
    }
    println!("{} events in {:?}", s.events.len(), t0.elapsed());
    for ((src, m), t) in by {
        println!(
            "{src:12} {m:32} n={:6} in={:>9} out={:>9} cw={:>9} cr={:>11} cost={}",
            t.count,
            t.input,
            t.output,
            t.cache_write,
            t.cache_read,
            ui::fmt_cost(&t)
        );
    }
    for l in &s.codex_limits {
        println!("codex limit {} {:.0}% resets {:?}", l.name, l.used_percent, l.resets_at);
    }
    if let Some(c) = claude_link::read_limits() {
        for l in c.limits {
            println!("claude limit {} {:.0}% resets {:?}", l.name, l.used_percent, l.resets_at);
        }
    }
}

/// Print the same text the "Copy summary" button produces (today, all tools).
fn print_summary() {
    let mut s = Scanner::default();
    s.scan();
    let pricing = Mutex::new(Some(Pricing::load()));
    let now = Local::now();
    let agg = AggCache::default().get(&s.events, 1, Range::Today, Filter::Both, &pricing, now);
    let claude = if Prefs::load().claude_api {
        // Use the app's last saved values rather than spending a request.
        match claude_usage::load_state().filter(|s| !s.limits.is_empty()) {
            Some(s) => Some(ClaudeLimits { limits: s.limits, updated_at: s.fetched_at }),
            None => {
                let f = claude_usage::fetch();
                Some(ClaudeLimits { limits: f.limits, updated_at: Some(f.fetched_at) })
            }
        }
    } else {
        claude_link::read_limits()
    };
    let view = ui::View {
        events: &s.events,
        agg: &agg,
        codex_limits: &s.codex_limits,
        claude_limits: claude.as_ref(),
        link: None,
        last_scan: None,
        now,
        claude_api: None,
    };
    println!("{}", ui::summary(Range::Today, Filter::Both, &view));
}
