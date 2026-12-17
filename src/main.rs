#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod claude_link;
mod demo;
mod insights;
mod island;
mod notifications;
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
    if std::env::args()
        .skip(1)
        .any(|a| a.starts_with("--") && a != autostart::MINIMIZED_FLAG)
    {
        attach_console();
    }
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("tokenwatch {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--test-notification") {
        if let Err(e) = notifications::send(notifications::TEST_BODY) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if claude_link::is_statusline_invocation() {
        claude_link::run_statusline();
        return Ok(());
    }
    for (flag, connect) in [("--connect-claude", true), ("--disconnect-claude", false)] {
        if std::env::args().any(|a| a == flag) {
            let r = if connect {
                claude_link::connect()
            } else {
                claude_link::disconnect()
            };
            match r {
                Ok(()) => println!("ok: {:?}", claude_link::link_state()),
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1)
                }
            }
            return Ok(());
        }
    }
    // `--autostart on|off`: handy for installers and scripts.
    if let Some(i) = std::env::args().position(|a| a == "--autostart") {
        let on = match std::env::args().nth(i + 1).as_deref() {
            Some("on") => true,
            Some("off") => false,
            _ => {
                eprintln!("Expected --autostart on or off");
                std::process::exit(2)
            }
        };
        match autostart::set(on) {
            Ok(()) => println!(
                "autostart: {}",
                if autostart::is_enabled() { "on" } else { "off" }
            ),
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1)
            }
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
    if let Some(flag) = std::env::args()
        .skip(1)
        .find(|arg| arg.starts_with("--") && arg != autostart::MINIMIZED_FLAG)
    {
        eprintln!("Unknown option {flag}");
        std::process::exit(2);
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
            // Glow shares the root GL config with the overlay. macOS needs
            // transparency enabled here as well as on the child viewport.
            .with_transparent(cfg!(target_os = "macos"))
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
                cc.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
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
    desktop_enabled: bool,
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
    Custom(NaiveDate, NaiveDate),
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
    pub priced_count: usize,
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
            self.priced_count += 1;
        }
    }
}

pub struct Bucket {
    pub label: String,
    pub long_label: String,
    pub claude: u64,
    pub codex: u64,
    pub gemini: u64,
    pub open: u64,
}

/// Everything derived from the event list for one (range, filter) view.
pub struct Agg {
    pub total: Totals,
    pub claude: Totals,
    pub codex: Totals,
    pub gemini: Totals,
    pub open: Totals,
    pub previous: Totals,
    pub projects: Vec<(String, Totals)>,
    pub models: Vec<(Source, String, Totals)>,
    pub buckets: Vec<Bucket>,
    pub hourly: bool,
}

/// Small persisted UI preferences.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub overlay: bool,
    pub options: insights::Options,
    pub claude_desktop: bool,
    /// Show a tray icon; closing or minimizing the window hides it there.
    pub tray: bool,
    /// Limit shown in the overlay gauge (`Limit::key`); None = closest to running out.
    pub overlay_limit: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            options: Default::default(),
            claude_desktop: false,
            overlay: false,
            tray: true,
            overlay_limit: None,
        }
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
    fn save(&self) -> std::io::Result<()> {
        if demo::on() {
            return Ok(());
        }
        let path = Self::path().ok_or_else(|| std::io::Error::other("No local data directory"))?;
        claude_link::write_atomic(&path, &serde_json::to_vec(self)?)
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
    pub insights: insights::Insights,
}

impl App {
    fn new(ctx: &egui::Context, prefs: Prefs, start_hidden: bool) -> Self {
        #[cfg(target_os = "macos")]
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            // The shared GL configuration needs alpha for the overlay, but
            // the dashboard and its native title bar remain opaque.
            for window in objc2_app_kit::NSApplication::sharedApplication(mtm).windows() {
                window.setOpaque(true);
                window.setBackgroundColor(Some(
                    &objc2_app_kit::NSColor::colorWithSRGBRed_green_blue_alpha(
                        0.15, 0.15, 0.17, 1.0,
                    ),
                ));
            }
        }
        theme::apply(ctx);
        let start = if demo::on() {
            demo::snapshot()
        } else {
            Snapshot {
                desktop_enabled: prefs.claude_desktop,
                ..Default::default()
            }
        };
        let snap = Arc::new(Mutex::new(start));
        let pricing = Arc::new(Mutex::new(demo::on().then(Pricing::sample)));
        let offline = prefs.options.offline || demo::on();
        if !demo::on() {
            let snap = snap.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let mut scanner = Scanner::cached();
                loop {
                    let changed = scanner.scan();
                    let link = claude_link::link_state();
                    let desktop = snap.lock().unwrap().desktop_enabled;
                    let file = claude_link::read_limits(&link, desktop);
                    {
                        let mut s = snap.lock().unwrap();
                        if changed || s.generation == 0 {
                            if scanner.rebuild {
                                s.events = Arc::new(std::mem::take(&mut scanner.events));
                            } else {
                                let dest = Arc::make_mut(&mut s.events);
                                if scanner.replace_open {
                                    dest.retain(|e| e.source != Source::OpenCode);
                                }
                                let resort = dest
                                    .last()
                                    .zip(scanner.events.first())
                                    .is_some_and(|(a, b)| a.ts > b.ts);
                                dest.append(&mut scanner.events);
                                if resort {
                                    dest.sort_by_key(|e| e.ts);
                                }
                            }
                            s.generation += 1;
                        }
                        s.codex_limits = scanner.codex_limits.clone();
                        // Discard a Desktop read that finished after the user opted out.
                        s.claude_limits = file.filter(|c| !c.desktop || s.desktop_enabled);
                        s.link = Some(link);
                        s.last_scan = Some(Local::now());
                    }
                    ctx.request_repaint();
                    std::thread::sleep(POLL);
                }
            });
        }
        if !demo::on() {
            let pricing = pricing.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let p = Pricing::load(offline);
                *pricing.lock().unwrap() = Some(p);
                ctx.request_repaint();
            });
        }

        let mut app = App {
            insights: insights::Insights::new(&prefs.options),
            range: if demo::on() {
                Range::Month
            } else {
                Range::Today
            },
            filter: Filter::Both,
            cache: AggCache::default(),
            confirm_connect: false,
            notice: None,
            prefs,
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
            settings_open: demo::on() && std::env::var_os("TOKENWATCH_DEMO_SETTINGS").is_some(),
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
        if demo::on() {
            self.autostart = on;
            return;
        }
        match autostart::set(on) {
            Ok(()) => self.autostart = autostart::is_enabled(),
            Err(e) => self.notice = Some((format!("Couldn't change startup setting: {e}"), true)),
        }
    }

    /// Choose the limit the overlay gauge shows (None = automatic).
    pub fn set_overlay_limit(&mut self, key: Option<String>) {
        self.island.set_chosen(key.clone());
        self.prefs.overlay_limit = key;
        self.save_preferences();
    }

    pub fn set_overlay(&mut self, on: bool) {
        self.prefs.overlay = on;
        self.island.reset();
        self.save_preferences();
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
        let key = AggKey {
            generation,
            range,
            filter,
            priced: pricing.is_some(),
            day: now.date_naive(),
        };
        if let Some((k, a)) = &self.0
            && *k == key
        {
            return a.clone();
        }
        let start = range_start(range, now, events);
        let mut total = Totals::default();
        let mut claude = Totals::default();
        let mut codex = Totals::default();
        let mut gemini = Totals::default();
        let mut open = Totals::default();
        let mut previous = Totals::default();
        let mut projects = std::collections::HashMap::<&str, Totals>::new();
        let mut models: std::collections::HashMap<(Source, &str), Totals> = Default::default();

        let hourly = range == Range::Today;
        let end = range.end(now);
        let days = ((end - start.date_naive()).num_days() + 1).max(1);
        let step = if hourly {
            0
        } else if days > 120 {
            7
        } else {
            1
        };
        let n = if hourly {
            24
        } else {
            (days as usize).div_ceil(step as usize)
        };
        let mut buckets: Vec<Bucket> = (0..n)
            .map(|i| {
                let (label, long_label) = if hourly {
                    (
                        format!("{i:02}:00"),
                        format!("{i:02}:00 – {:02}:00", (i + 1) % 24),
                    )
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
                Bucket {
                    label,
                    long_label,
                    claude: 0,
                    codex: 0,
                    gemini: 0,
                    open: 0,
                }
            })
            .collect();

        let prior = start
            .date_naive()
            .checked_sub_signed(Duration::days(days))
            .unwrap_or(start.date_naive());
        let lo = events.partition_point(|e| e.ts.date_naive() < prior);
        for e in events[lo..]
            .iter()
            .take_while(|e| e.ts.date_naive() <= end)
            .filter(|e| filter.allows(e.source))
        {
            let c = pricing.as_mut().and_then(|p| p.cost(e));
            if e.ts < start {
                previous.add(e, c);
                continue;
            }
            projects
                .entry(if e.project.is_empty() {
                    "Unassigned"
                } else {
                    &e.project
                })
                .or_default()
                .add(e, c);
            total.add(e, c);
            match e.source {
                Source::Claude => claude.add(e, c),
                Source::Codex => codex.add(e, c),
                Source::Gemini => gemini.add(e, c),
                Source::OpenCode => open.add(e, c),
            }
            models
                .entry((e.source, e.model.as_str()))
                .or_default()
                .add(e, c);
            let i = if hourly {
                e.ts.hour() as usize
            } else {
                ((e.ts.date_naive() - start.date_naive()).num_days() / step) as usize
            };
            if let Some(b) = buckets.get_mut(i) {
                match e.source {
                    Source::Claude => b.claude += e.total(),
                    Source::Codex => b.codex += e.total(),
                    Source::Gemini => b.gemini += e.total(),
                    Source::OpenCode => b.open += e.total(),
                }
            }
        }
        let mut models: Vec<_> = models
            .into_iter()
            .map(|((s, m), t)| (s, m.to_string(), t))
            .collect();
        models.sort_by_key(|m| std::cmp::Reverse(m.2.total()));

        let mut projects: Vec<_> = projects
            .into_iter()
            .map(|(p, t)| (p.to_owned(), t))
            .collect();
        projects.sort_by(|a, b| b.1.total().cmp(&a.1.total()).then(a.0.cmp(&b.0)));
        let agg = Arc::new(Agg {
            projects,
            previous,
            gemini,
            open,
            total,
            claude,
            codex,
            models,
            buckets,
            hourly,
        });
        self.0 = Some((key, agg.clone()));
        agg
    }
}

impl App {
    pub fn pricing_state(&self) -> (bool, bool) {
        let p = self.pricing.lock().unwrap();
        (p.is_none(), p.as_ref().is_some_and(|p| p.available()))
    }

    pub fn save_preferences(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.insights.feedback =
                format!("Settings apply only to this session. Could not save preferences ({e}).");
        }
    }

    pub fn set_claude_desktop(&mut self, on: bool) {
        self.prefs.claude_desktop = on;
        {
            let mut s = self.snap.lock().unwrap();
            s.desktop_enabled = on;
            if !on && s.claude_limits.as_ref().is_some_and(|c| c.desktop) {
                s.claude_limits = None;
            }
        }
        self.save_preferences();
    }

    pub fn do_connect(&mut self, connect: bool) {
        if demo::on() {
            return;
        }
        let r = if connect {
            claude_link::connect()
        } else {
            claude_link::disconnect()
        };
        self.notice = Some(match r {
            Ok(()) if connect => ("Claude Code status line connected.".into(), false),
            Ok(()) => (
                "Claude Code’s previous status line was restored.".into(),
                false,
            ),
            Err(e) => (format!("Couldn't update Claude settings: {e}"), true),
        });
        let link = claude_link::link_state();
        let mut s = self.snap.lock().unwrap();
        if link != LinkState::Connected && s.claude_limits.as_ref().is_some_and(|c| !c.desktop) {
            s.claude_limits = None;
        }
        s.link = Some(link);
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        #[cfg(target_os = "macos")]
        return [0.0, 0.0, 0.0, 0.0];
        // Opaque black: the overlay is shaped by its window region, so any
        // pixel exposed mid-animation matches the pill instead of flashing.
        #[cfg(not(target_os = "macos"))]
        [0.0, 0.0, 0.0, 1.0]
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.monitor();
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
            self.save_preferences();
        }
        if self.island.take_close_request() {
            self.set_overlay(false);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Keeps "updated 3s ago" and reset countdowns current. Data changes
        // trigger their own repaint from the scanner thread.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));

        let (events, generation, codex_limits, claude_limits, link, last_scan) = {
            let s = self.snap.lock().unwrap();
            (
                s.events.clone(),
                s.generation,
                s.codex_limits.clone(),
                s.claude_limits.clone(),
                s.link.clone(),
                s.last_scan,
            )
        };
        let now = Local::now();
        let agg = self.cache.get(
            &events,
            generation,
            self.range,
            self.filter,
            &self.pricing,
            now,
        );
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
        };
        ui::draw(self, ui, &view);
    }
}

impl Range {
    fn end(self, now: DateTime<Local>) -> NaiveDate {
        if let Self::Custom(_, end) = self {
            end
        } else {
            now.date_naive()
        }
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
        Range::Custom(start, _) => midnight(start),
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
    let mut s = Scanner::cached();
    s.scan();
    let mut pricing = Pricing::load(Prefs::load().options.offline);
    let mut by: std::collections::BTreeMap<(&str, String), Totals> = Default::default();
    for e in &s.events {
        let c = pricing.cost(e);
        by.entry((e.source.label(), e.model.clone()))
            .or_default()
            .add(e, c);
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
        println!(
            "codex limit {} {:.0}% resets {:?}",
            l.name, l.used_percent, l.resets_at
        );
    }
    if let Some(c) =
        claude_link::read_limits(&claude_link::link_state(), Prefs::load().claude_desktop)
    {
        for l in c.limits {
            println!(
                "claude limit {} {:.0}% resets {:?}",
                l.name, l.used_percent, l.resets_at
            );
        }
    }
}

/// Print the same text the "Copy summary" button produces (today, all tools).
fn print_summary() {
    let mut s = Scanner::cached();
    s.scan();
    let pricing = Mutex::new(Some(Pricing::load(Prefs::load().options.offline)));
    let now = Local::now();
    let agg = AggCache::default().get(&s.events, 1, Range::Today, Filter::Both, &pricing, now);
    let claude = claude_link::read_limits(&claude_link::link_state(), Prefs::load().claude_desktop);
    let view = ui::View {
        events: &s.events,
        agg: &agg,
        codex_limits: &s.codex_limits,
        claude_limits: claude.as_ref(),
        link: None,
        last_scan: None,
        now,
    };
    println!("{}", ui::summary(Range::Today, Filter::Both, &view));
}

#[test]
fn range_projects_and_partial_prices() {
    let now = Local::now();
    let day = now.date_naive() - Duration::days(2);
    let events: Vec<_> = (0..4)
        .map(|n| Event {
            ts: (day + Duration::days(n - 1))
                .and_hms_opt(12, 0, 0)
                .unwrap()
                .and_local_timezone(Local)
                .earliest()
                .unwrap(),
            model: "test".into(),
            source: Source::Claude,
            project: "Atlas".into(),
            input: 10,
            output: 1,
            cache_write: 0,
            cache_read: 0,
        })
        .collect();
    let a = AggCache::default().get(
        &events,
        1,
        Range::Custom(day, day + Duration::days(1)),
        Filter::Both,
        &Mutex::new(None),
        now,
    );
    assert_eq!(a.total.total(), 22);
    assert_eq!(a.previous.total(), 11);
    assert_eq!(a.projects[0].1.count, 2);
    assert_eq!(a.buckets.len(), 2);
    let mut t = Totals::default();
    t.add(&events[0], Some(2.));
    t.add(&events[1], None);
    assert_eq!(ui::fmt_cost(&t), "$2.00+");
}

#[test]
fn legacy_preferences_discard_removed_login_option() {
    let p: Prefs = serde_json::from_str(r#"{"claude_api":true,"overlay":true}"#).unwrap();
    assert!(p.overlay);
    assert!(!p.claude_desktop);
    assert!(
        serde_json::to_value(&p)
            .unwrap()
            .get("claude_api")
            .is_none()
    );
    assert!(!p.options.offline && !p.options.alerts && !p.options.updates);
}

#[test]
fn desktop_preference_defaults_off_and_round_trips() {
    assert!(!Prefs::default().claude_desktop);
    let p = Prefs {
        claude_desktop: true,
        ..Default::default()
    };
    let stored = serde_json::to_vec(&p).unwrap();
    assert!(
        serde_json::from_slice::<Prefs>(&stored)
            .unwrap()
            .claude_desktop
    );
}
