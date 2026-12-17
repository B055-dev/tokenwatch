//! Always-on-top "island" overlay: a black pill at the top-center of the
//! screen showing today's usage, which expands on hover.
//!
//! The OS window is kept as small as the pill (so it never blocks clicks on
//! what's underneath) and is only enlarged while the pointer is over it; the
//! pill itself animates smoothly inside the transparent window.

use crate::pricing::Pricing;
use crate::theme::*;
use crate::ui::{countdown_short, fmt_cost, fmt_tokens};
use crate::usage::{Limit, Source};
use crate::{AggCache, Filter, Range, Snapshot};
use chrono::{Duration, Local};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId, emath::easing,
};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

const MARGIN: f32 = 2.0;
const COLLAPSED: Vec2 = Vec2::new(250.0, 38.0);
const EXPANDED: Vec2 = Vec2::new(400.0, 178.0);
const TOP_OFFSET: f32 = 8.0;

pub struct Island {
    snap: Arc<Mutex<Snapshot>>,
    pricing: Arc<Mutex<Option<Pricing>>>,
    cache: Mutex<AggCache>,
    placed: AtomicBool,
    styled: AtomicBool,
    hwnd: AtomicIsize,
    region: Mutex<Option<[i32; 5]>>,
    last_pill: Mutex<Option<Rect>>,
    close: AtomicBool,
    /// Bumped on every reset so a reopened overlay starts collapsed.
    epoch: AtomicU32,
    /// Limit chosen for the gauge (`Limit::key`), None = auto.
    chosen: Mutex<Option<String>>,
    chosen_changed: AtomicBool,
}

/// The native window is looked up by title, so a demo copy needs its own.
fn title() -> &'static str {
    if crate::demo::on() {
        "tokenwatch overlay (demo)"
    } else {
        "tokenwatch overlay"
    }
}

fn id() -> ViewportId {
    ViewportId::from_hash_of("tokenwatch-island")
}

/// The overlay window is a fixed, invisible canvas; only the pill inside it
/// (and the matching window region) changes size.
const WINDOW: Vec2 = Vec2::new(520.0, 222.0);

fn win_size(_expanded: bool) -> Vec2 {
    WINDOW + Vec2::splat(MARGIN * 2.0)
}

impl Island {
    pub fn new(snap: Arc<Mutex<Snapshot>>, pricing: Arc<Mutex<Option<Pricing>>>) -> Self {
        Island {
            snap,
            pricing,
            cache: Mutex::new(AggCache::default()),
            placed: AtomicBool::new(false),
            styled: AtomicBool::new(false),
            hwnd: AtomicIsize::new(0),
            region: Mutex::new(None),
            last_pill: Mutex::new(None),
            close: AtomicBool::new(false),
            epoch: AtomicU32::new(0),
            chosen: Mutex::new(None),
            chosen_changed: AtomicBool::new(false),
        }
    }

    /// Set from the app (prefs, main window, settings).
    pub fn set_chosen(&self, key: Option<String>) {
        *self.chosen.lock().unwrap() = key;
    }

    /// A limit was clicked in the overlay itself: returns the new choice.
    pub fn take_chosen_change(&self) -> Option<Option<String>> {
        self.chosen_changed
            .swap(false, Ordering::SeqCst)
            .then(|| self.chosen.lock().unwrap().clone())
    }

    pub fn take_close_request(&self) -> bool {
        self.close.swap(false, Ordering::SeqCst)
    }

    /// Forget everything tied to the current OS window. Each time the overlay
    /// is turned on it gets a new window, which must be placed, styled and
    /// clipped from scratch.
    pub fn reset(&self) {
        self.placed.store(false, Ordering::SeqCst);
        self.styled.store(false, Ordering::SeqCst);
        self.hwnd.store(0, Ordering::SeqCst);
        *self.region.lock().unwrap() = None;
        *self.last_pill.lock().unwrap() = None;
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }
}

pub fn show(ctx: &egui::Context, island: &Arc<Island>) {
    let builder = ViewportBuilder::default()
        .with_title(title())
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_transparent(cfg!(target_os = "macos"))
        .with_inner_size(win_size(true));
    let isl = island.clone();
    ctx.show_viewport_deferred(id(), builder, move |ui, _| isl.ui(ui));
}

/// Returns false if the monitor isn't known yet (try again next frame).
fn place(ctx: &egui::Context) -> bool {
    let size = win_size(true);
    ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    // On Windows `anchor` positions the window.
    if cfg!(windows) {
        return true;
    }
    let Some(mon) = ctx.input(|i| i.viewport().monitor_size) else {
        return false;
    };
    let x = ((mon.x - size.x) / 2.0).round();
    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(Pos2::new(x, TOP_OFFSET)));
    true
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Island {
    fn ui(&self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(std::time::Duration::from_secs(1));

        // The window can also be replaced without a toggle; never keep using a
        // handle that no longer exists.
        let h = self.hwnd.load(Ordering::SeqCst);
        if h != 0 && !window_exists(h) {
            self.reset();
        }
        if !self.placed.load(Ordering::SeqCst) && place(&ctx) {
            self.placed.store(true, Ordering::SeqCst);
        }
        if !self.styled.load(Ordering::SeqCst) {
            let h = native_style();
            if h != 0 {
                self.hwnd.store(h, Ordering::SeqCst);
                self.styled.store(true, Ordering::SeqCst);
            }
        }

        anchor(self.hwnd.load(Ordering::SeqCst), ctx.pixels_per_point());

        // ---- data ----
        let (events, generation, mut limits) = {
            let s = self.snap.lock().unwrap();
            let mut l: Vec<Limit> = s
                .claude_limits
                .as_ref()
                .map(|c| c.limits.clone())
                .unwrap_or_default();
            l.extend(s.codex_limits.iter().cloned());
            (s.events.clone(), s.generation, l)
        };
        let now = Local::now();
        limits.retain(|l| l.resets_at.is_none_or(|r| r > now));
        let agg = self.cache.lock().unwrap().get(
            &events,
            generation,
            Range::Today,
            Filter::Both,
            &self.pricing,
            now,
        );
        let live = events
            .last()
            .is_some_and(|e| now - e.ts < Duration::seconds(90));
        let burn: u64 = events
            .iter()
            .rev()
            .take_while(|e| e.ts >= now - Duration::minutes(5))
            .map(|e| e.total())
            .sum::<u64>()
            / 5;
        let chosen = self.chosen.lock().unwrap().clone();
        let gauge = crate::usage::overlay_limit(&limits, chosen.as_deref()).cloned();

        // ---- hover / animation / window size ----
        // Hover = the real cursor is over the pill drawn last frame. Window
        // pointer events are unreliable for a shaped, non-activating window,
        // so poll the OS cursor instead (cheap; ~16 checks a second).
        ctx.request_repaint_after(std::time::Duration::from_millis(
            if cfg!(target_os = "macos") { 16 } else { 60 },
        ));
        let last_pill = *self.last_pill.lock().unwrap();
        let over_pill = match (
            cursor_in_window(self.hwnd.load(Ordering::SeqCst)),
            last_pill,
        ) {
            (Some((x, y)), Some(r)) => {
                let ppp = ctx.pixels_per_point();
                r.expand(1.0).contains(Pos2::new(x / ppp, y / ppp))
            }
            // No cursor polling on this platform. (On Windows egui's pointer can
            // be left over from a previous overlay window, so don't trust it.)
            (None, Some(r)) if !cfg!(windows) => ctx
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| r.contains(p)),
            _ => false,
        };
        let hovered = over_pill
            || std::env::var_os("TOKENWATCH_ISLAND_EXPANDED").is_some()
            || (std::env::var_os("TOKENWATCH_ISLAND_CYCLE").is_some()
                && ctx.input(|i| i.time) % 1.6 < 0.8);
        if std::env::var_os("TOKENWATCH_ISLAND_CYCLE").is_some() {
            ctx.request_repaint();
        }
        let t = ctx.animate_bool_with_time_and_easing(
            egui::Id::unique(("island-t", self.epoch.load(Ordering::SeqCst))),
            hovered,
            if cfg!(target_os = "macos") {
                0.22
            } else {
                0.32
            },
            easing::cubic_out,
        );

        // ---- collapsed content, measured first so the pill hugs it ----
        let painter = ui.painter();
        let g_total = painter.layout_no_wrap(fmt_tokens(agg.total.total()), semibold(14.5), TEXT);
        let g_today = painter.layout_no_wrap("today".into(), regular(12.5), MUTED);
        let g_claude = painter.layout_no_wrap(fmt_tokens(agg.claude.total()), semibold(13.0), TEXT);
        let g_codex = painter.layout_no_wrap(fmt_tokens(agg.codex.total()), semibold(13.0), TEXT);
        let g_cost = painter.layout_no_wrap(fmt_cost(&agg.total), regular(13.0), MUTED);
        const PAD: f32 = 16.0;
        const DOT: f32 = 8.0; // dot diameter
        const DOT_GAP: f32 = 6.0;
        // Gauge: ring, then "Fable week 75%".
        let g_gauge = gauge.as_ref().map(|l| {
            (
                painter.layout_no_wrap(l.short_label(), regular(12.5), MUTED),
                painter.layout_no_wrap(format!("{:.0}%", l.used_percent), semibold(13.0), TEXT),
            )
        });
        let ring_w = match &g_gauge {
            Some((name, pct)) => 16.0 + 18.0 + 7.0 + name.size().x + 5.0 + pct.size().x,
            None => 0.0,
        };
        let collapsed_w = PAD
            + DOT
            + 8.0
            + g_total.size().x
            + 5.0
            + g_today.size().x
            + 16.0
            + DOT
            + DOT_GAP
            + g_claude.size().x
            + 12.0
            + DOT
            + DOT_GAP
            + g_codex.size().x
            + 16.0
            + g_cost.size().x
            + ring_w
            + PAD;
        let collapsed = Vec2::new(collapsed_w.ceil(), COLLAPSED.y);
        let collapsed = Vec2::new(collapsed.x.min(WINDOW.x), collapsed.y);
        let expanded = Vec2::new(
            EXPANDED.x.max(collapsed.x),
            EXPANDED.y + 22. * ((agg.gemini.count > 0) as u8 + (agg.open.count > 0) as u8) as f32,
        );

        // ---- pill ----
        let size = Vec2::new(
            lerp(collapsed.x, expanded.x, t),
            lerp(collapsed.y, expanded.y, t),
        );
        // Linux lacks clipping or native hit testing, so resize its canvas.
        // macOS uses a fixed transparent canvas to avoid AppKit resize stalls.
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let window_size = size.ceil() + Vec2::splat(MARGIN * 2.0);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(window_size));
            if let Some(mon) = ctx.input(|i| i.viewport().monitor_size) {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(Pos2::new(
                    ((mon.x - window_size.x) / 2.0).round(),
                    TOP_OFFSET,
                )));
            }
        }
        #[cfg(any(windows, target_os = "macos"))]
        let left = (ui.max_rect().center().x - size.x / 2.0).round();
        #[cfg(not(any(windows, target_os = "macos")))]
        let left = ui.max_rect().left() + MARGIN;
        let pill = Rect::from_min_size(Pos2::new(left, ui.max_rect().top() + MARGIN), size);
        let radius = lerp(collapsed.y / 2.0, 26.0, t);
        #[cfg(target_os = "macos")]
        macos_hit_test(pill, radius, ctx.pixels_per_point());
        *self.last_pill.lock().unwrap() = Some(pill);
        let p = ui.painter().with_clip_rect(pill);
        p.rect_filled(pill, CornerRadius::same(radius as u8), Color32::BLACK);

        // Clip the OS window to the pill: nothing around it is visible, and
        // clicks outside it go to whatever is underneath. The window itself
        // never moves or resizes, so the animation stays smooth.
        let ppp = ctx.pixels_per_point();
        let px = |v: f32| (v * ppp).round() as i32;
        let shape = [
            px(pill.left()),
            px(pill.top()),
            px(pill.right()),
            px(pill.bottom()),
            px(radius * 2.0),
        ];
        let mut last = self.region.lock().unwrap();
        if *last != Some(shape) && set_region(self.hwnd.load(Ordering::SeqCst), shape) {
            *last = Some(shape);
        }
        drop(last);

        let a_small = (1.0 - t * 2.5).clamp(0.0, 1.0);
        let a_big = ((t - 0.45) / 0.55).clamp(0.0, 1.0);

        // Collapsed content: live dot, total, then each tool, cost, limit gauge.
        if a_small > 0.0 {
            let a = |c: Color32| c.gamma_multiply(a_small);
            let cy = pill.center().y;
            let mut x = pill.left() + PAD;
            let text = |x: &mut f32, g: Arc<egui::Galley>, col: Color32| {
                let w = g.size().x;
                p.galley_with_override_text_color(Pos2::new(*x, cy - g.size().y / 2.0), g, a(col));
                *x += w;
            };
            p.circle_filled(
                Pos2::new(x + DOT / 2.0, cy),
                4.0,
                a(if live { GREEN } else { SUBTLE }),
            );
            x += DOT + 8.0;
            text(&mut x, g_total, TEXT);
            x += 5.0;
            text(&mut x, g_today, MUTED);
            for (i, (g, col)) in [(g_claude, CLAUDE), (g_codex, CODEX)]
                .into_iter()
                .enumerate()
            {
                x += if i == 0 { 16.0 } else { 12.0 };
                p.circle_filled(Pos2::new(x + DOT / 2.0, cy), 3.5, a(col));
                x += DOT + DOT_GAP;
                text(&mut x, g, Color32::from_gray(200));
            }
            x += 16.0;
            text(&mut x, g_cost, MUTED);
            if let (Some(l), Some((name, pct))) = (&gauge, g_gauge) {
                x += 16.0;
                ring(&p, Pos2::new(x + 9.0, cy), 9.0, l, a_small);
                x += 18.0 + 7.0;
                text(&mut x, name, MUTED);
                x += 5.0;
                text(&mut x, pct, TEXT);
            }
        }

        // Expanded content
        if a_big > 0.0 {
            let c = |col: Color32| col.gamma_multiply(a_big);
            let left = pill.left() + 22.0;
            let right = pill.right() - 22.0;
            let mut y = pill.top() + 24.0;

            p.circle_filled(
                Pos2::new(left + 3.0, y),
                4.0,
                c(if live { GREEN } else { SUBTLE }),
            );
            p.text(
                Pos2::new(left + 14.0, y),
                Align2::LEFT_CENTER,
                "Today",
                semibold(14.0),
                c(TEXT),
            );
            p.text(
                Pos2::new(right, y),
                Align2::RIGHT_CENTER,
                format!(
                    "{}  ·  {}",
                    fmt_tokens(agg.total.total()),
                    fmt_cost(&agg.total)
                ),
                semibold(14.0),
                c(TEXT),
            );
            y += 28.0;

            for (src, tot) in [
                (Source::Claude, &agg.claude),
                (Source::Codex, &agg.codex),
                (Source::Gemini, &agg.gemini),
                (Source::OpenCode, &agg.open),
            ] {
                if matches!(src, Source::Gemini | Source::OpenCode) && tot.count == 0 {
                    continue;
                }
                let col = crate::ui::source_color(src);
                p.circle_filled(Pos2::new(left + 3.0, y), 3.5, c(col));
                p.text(
                    Pos2::new(left + 14.0, y),
                    Align2::LEFT_CENTER,
                    src.label(),
                    regular(13.0),
                    c(MUTED),
                );
                p.text(
                    Pos2::new(right, y),
                    Align2::RIGHT_CENTER,
                    fmt_cost(tot),
                    regular(13.0),
                    c(MUTED),
                );
                p.text(
                    Pos2::new(right - 70.0, y),
                    Align2::RIGHT_CENTER,
                    fmt_tokens(tot.total()),
                    semibold(13.0),
                    c(TEXT),
                );
                y += 22.0;
            }
            y += 8.0;

            // Limit gauges
            // Room for three: Claude's 5-hour window, Claude's tightest weekly
            // limit, and Codex's tightest limit.
            let max_of = |f: &dyn Fn(&&Limit) -> bool| {
                limits
                    .iter()
                    .filter(f)
                    .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
            };
            let mut shown: Vec<&Limit> = [
                max_of(&|l| l.source == Source::Claude && l.window_minutes == 300),
                max_of(&|l| l.source == Source::Claude && l.window_minutes != 300),
                max_of(&|l| l.source == Source::Codex),
            ]
            .into_iter()
            .flatten()
            .collect();
            // Make sure the chosen limit is visible, in its usual slot if possible.
            if let Some(g) = limits.iter().find(|l| Some(l.key()) == chosen)
                && !shown.iter().any(|l| l.key() == g.key())
            {
                match shown.iter().position(|l| {
                    l.source == g.source && (l.window_minutes == 300) == (g.window_minutes == 300)
                }) {
                    Some(i) => shown[i] = g,
                    None if shown.len() < 3 => shown.push(g),
                    None => shown[2] = g,
                }
            }
            if shown.is_empty() {
                p.text(
                    Pos2::new(left, y + 8.0),
                    Align2::LEFT_CENTER,
                    "No limit data yet",
                    regular(12.0),
                    c(SUBTLE),
                );
            } else {
                let gap = 14.0;
                let w = (right - left - gap * (shown.len() as f32 - 1.0)) / shown.len() as f32;
                for (i, l) in shown.iter().enumerate() {
                    let x0 = left + i as f32 * (w + gap);
                    // Click a limit to show it in the collapsed gauge; click
                    // the chosen one again to go back to auto.
                    let is_chosen = chosen.as_deref() == Some(l.key().as_str());
                    let cell = Rect::from_min_size(
                        Pos2::new(x0 - 6.0, y - 10.0),
                        Vec2::new(w + 12.0, 44.0),
                    );
                    if a_big > 0.9 {
                        let r = ui.interact(
                            cell,
                            egui::Id::unique(("island-limit", i)),
                            Sense::click(),
                        );
                        if r.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            p.rect_filled(cell, 6, c(Color32::from_white_alpha(10)));
                        }
                        if r.clicked() {
                            *self.chosen.lock().unwrap() = (!is_chosen).then(|| l.key());
                            self.chosen_changed.store(true, Ordering::SeqCst);
                            ctx.request_repaint_of(ViewportId::ROOT);
                        }
                    }
                    if is_chosen {
                        p.rect_stroke(
                            cell,
                            6,
                            Stroke::new(1.0, c(BORDER)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    p.text(
                        Pos2::new(x0, y),
                        Align2::LEFT_CENTER,
                        l.short_label(),
                        regular(11.5),
                        c(if is_chosen { TEXT } else { MUTED }),
                    );
                    p.text(
                        Pos2::new(x0 + w, y),
                        Align2::RIGHT_CENTER,
                        format!("{:.0}%", l.used_percent),
                        semibold(11.5),
                        c(TEXT),
                    );
                    let track = Rect::from_min_size(Pos2::new(x0, y + 10.0), Vec2::new(w, 4.0));
                    p.rect_filled(track, 2, c(TRACK));
                    let mut fill = track;
                    fill.set_width(w * (l.used_percent as f32 / 100.0).clamp(0.0, 1.0));
                    if fill.width() > 0.5 {
                        p.rect_filled(fill, 2, c(limit_color(l)));
                    }
                    if let Some(r) = l.resets_at {
                        p.text(
                            Pos2::new(x0, y + 24.0),
                            Align2::LEFT_CENTER,
                            countdown_short(r, now),
                            regular(10.5),
                            c(SUBTLE),
                        );
                    }
                }
            }

            // Footer actions
            let fy = pill.bottom() - 18.0;
            p.text(
                Pos2::new(left, fy),
                Align2::LEFT_CENTER,
                format!("{}/min", fmt_tokens(burn)),
                regular(12.0),
                c(SUBTLE),
            );
            let hide = p.text(
                Pos2::new(right, fy),
                Align2::RIGHT_CENTER,
                "Hide",
                regular(12.0),
                c(MUTED),
            );
            let open = p.text(
                Pos2::new(hide.left() - 16.0, fy),
                Align2::RIGHT_CENTER,
                "Open tokenwatch",
                regular(12.0),
                c(MUTED),
            );
            if a_big > 0.9 {
                let r_open = ui.interact(
                    open.expand(4.0),
                    egui::Id::unique("island-open"),
                    Sense::click(),
                );
                let r_hide = ui.interact(
                    hide.expand(4.0),
                    egui::Id::unique("island-hide"),
                    Sense::click(),
                );
                for r in [&r_open, &r_hide] {
                    if r.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        let rr = r.rect.shrink(4.0);
                        p.line_segment(
                            [
                                Pos2::new(rr.left(), rr.bottom() + 1.0),
                                Pos2::new(rr.right(), rr.bottom() + 1.0),
                            ],
                            Stroke::new(1.0, MUTED),
                        );
                    }
                }
                if r_open.clicked() {
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
                }
                if r_hide.clicked() {
                    self.close.store(true, Ordering::SeqCst);
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
        }
    }
}

fn limit_color(l: &Limit) -> Color32 {
    if l.used_percent >= 90.0 {
        RED
    } else if l.used_percent >= 70.0 {
        AMBER
    } else if l.source == Source::Claude {
        CLAUDE
    } else {
        CODEX
    }
}

/// Small circular gauge for the most-used limit.
fn ring(p: &egui::Painter, c: Pos2, r: f32, l: &Limit, alpha: f32) {
    p.circle_stroke(c, r, Stroke::new(2.5, TRACK.gamma_multiply(alpha)));
    let frac = (l.used_percent as f32 / 100.0).clamp(0.0, 1.0);
    if frac > 0.0 {
        let n = (48.0 * frac).ceil().max(2.0) as usize;
        let start = -std::f32::consts::FRAC_PI_2;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = start + std::f32::consts::TAU * frac * i as f32 / n as f32;
                Pos2::new(c.x + r * a.cos(), c.y + r * a.sin())
            })
            .collect();
        p.add(Shape::line(
            pts,
            Stroke::new(2.5, limit_color(l).gamma_multiply(alpha)),
        ));
    }
}

/// Windows 11 draws rounded corners and a 1px border on every top-level
/// window; turn those off so only our pill is visible, and make the overlay
/// non-activating so clicking it never steals focus from what you're doing.
#[cfg(windows)]
fn native_style() -> isize {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE,
    };
    let title: Vec<u16> = title().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return 0;
        }
        let corner = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        let none = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &none as *const _ as *const _,
            std::mem::size_of_val(&none) as u32,
        );
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE as isize);
        hwnd as isize
    }
}

#[cfg(not(windows))]
fn native_style() -> isize {
    1
}

/// Restrict the window's visible/clickable area to a rounded rectangle
/// (left, top, right, bottom, corner diameter) in physical pixels.
#[cfg(windows)]
fn set_region(hwnd: isize, [l, t, r, b, d]: [i32; 5]) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    if hwnd == 0 {
        return false;
    }
    unsafe {
        // +1: the right/bottom edges of a GDI region are exclusive.
        let rgn = CreateRoundRectRgn(l, t, r + 1, b + 1, d, d);
        if rgn.is_null() {
            return false;
        }
        // The system takes ownership of the region on success. No redraw:
        // letting Windows repaint would flash its default (white) background
        // in the newly exposed strip before our next frame is presented.
        SetWindowRgn(hwnd as _, rgn, 0) != 0
    }
}

#[cfg(not(windows))]
fn set_region(_: isize, _: [i32; 5]) -> bool {
    true
}

#[cfg(windows)]
fn window_exists(hwnd: isize) -> bool {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd as _) != 0 }
}

#[cfg(not(windows))]
fn window_exists(_: isize) -> bool {
    true
}

/// Keep the window at the top-center of the primary monitor, whichever
/// monitor Windows opened it on and even if the resolution changes.
#[cfg(windows)]
fn anchor(hwnd: isize, ppp: f32) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowRect, SM_CXSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
        SetWindowPos,
    };
    if hwnd == 0 {
        return;
    }
    unsafe {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd as _, &mut rc) == 0 {
            return;
        }
        let x = (GetSystemMetrics(SM_CXSCREEN) - (rc.right - rc.left)) / 2;
        let y = (TOP_OFFSET * ppp).round() as i32;
        if (rc.left, rc.top) != (x, y) {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(hwnd as _, std::ptr::null_mut(), x, y, 0, 0, flags);
        }
    }
}

#[cfg(not(windows))]
fn anchor(_: isize, _: f32) {}

/// Cursor position relative to the window's top-left, in physical pixels.
#[cfg(windows)]
fn cursor_in_window(hwnd: isize) -> Option<(f32, f32)> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    if hwnd == 0 {
        return None;
    }
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetCursorPos(&mut pt) == 0 || GetWindowRect(hwnd as _, &mut rc) == 0 {
            return None;
        }
        Some(((pt.x - rc.left) as f32, (pt.y - rc.top) as f32))
    }
}

#[cfg(target_os = "macos")]
fn macos_window() -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    let mtm = objc2::MainThreadMarker::new()?;
    objc2_app_kit::NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .find(|window| window.title().to_string() == title())
}

// Poll AppKit even while the transparent canvas ignores mouse events. This
// lets hovering the pill reactivate input without intercepting the desktop.
#[cfg(target_os = "macos")]
fn macos_hit_test(pill: Rect, radius: f32, ppp: f32) {
    if let Some(window) = macos_window() {
        let point = window.mouseLocationOutsideOfEventStream();
        let scale = window.backingScaleFactor() as f32 / ppp;
        let pos = Pos2::new(
            point.x as f32 * scale,
            (window.frame().size.height - point.y) as f32 * scale,
        );
        let inner = pill.shrink(radius);
        let nearest = inner.clamp(pos);
        let inside = pill.contains(pos) && nearest.distance_sq(pos) <= radius * radius;
        if window.ignoresMouseEvents() == inside {
            window.setIgnoresMouseEvents(!inside);
        }
    }
}

#[cfg(target_os = "macos")]
fn cursor_in_window(_: isize) -> Option<(f32, f32)> {
    let window = macos_window()?;
    let point = window.mouseLocationOutsideOfEventStream();
    let scale = window.backingScaleFactor() as f32;
    Some((
        point.x as f32 * scale,
        (window.frame().size.height - point.y) as f32 * scale,
    ))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn cursor_in_window(_: isize) -> Option<(f32, f32)> {
    None
}
