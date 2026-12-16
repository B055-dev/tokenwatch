//! All drawing code.

use crate::claude_link::{ClaudeLimits, LinkState};
use crate::theme::*;
use crate::usage::{Event, Limit, Source};
use crate::{Agg, App, Filter, Range, Totals};
use chrono::{DateTime, Duration, Local};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Layout, Margin, Pos2, Rect, Response, RichText,
    Sense, Stroke, StrokeKind, Ui, Vec2,
};

pub struct View<'a> {
    pub events: &'a [Event],
    pub agg: &'a Agg,
    pub codex_limits: &'a [Limit],
    pub claude_limits: Option<&'a ClaudeLimits>,
    pub link: Option<LinkState>,
    pub last_scan: Option<DateTime<Local>>,
    pub now: DateTime<Local>,
}

const GAP: f32 = 14.0;

// ---- formatting ------------------------------------------------------------------

pub fn fmt_tokens(n: u64) -> String {
    let f = n as f64;
    if f >= 1e9 {
        format!("{:.2}B", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1}M", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.1}K", f / 1e3)
    } else {
        n.to_string()
    }
}

pub fn fmt_cost(t: &Totals) -> String {
    let suffix = if t.priced_count < t.count { "+" } else { "" };
    if !t.priced {
        "—".into()
    } else if t.cost >= 1000.0 {
        format!("${}{suffix}", group(t.cost.round() as u64))
    } else {
        format!("${:.2}{suffix}", t.cost)
    }
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn ago(ts: DateTime<Local>, now: DateTime<Local>) -> String {
    let s = (now - ts).num_seconds().max(0);
    match s {
        0..=4 => "just now".into(),
        5..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

fn countdown(to: DateTime<Local>, now: DateTime<Local>) -> String {
    let d = to - now;
    if d.num_seconds() <= 0 {
        return "resetting".into();
    }
    if d.num_days() >= 1 {
        format!("resets in {}d {}h", d.num_days(), d.num_hours() % 24)
    } else if d.num_hours() >= 1 {
        format!("resets in {}h {}m", d.num_hours(), d.num_minutes() % 60)
    } else {
        format!("resets in {}m", d.num_minutes().max(1))
    }
}

pub fn countdown_short(to: DateTime<Local>, now: DateTime<Local>) -> String {
    countdown(to, now).replace("resets in ", "resets ")
}

fn range_name(r: Range) -> &'static str {
    match r {
        Range::Today => "Today",
        Range::Week => "Last 7 days",
        Range::Month => "Last 30 days",
        Range::All => "All time",
        Range::Custom(..) => "Custom",
    }
}

/// Plain-text summary for pasting into chat (Discord-flavoured markdown).
pub fn summary(range: Range, filter: Filter, v: &View) -> String {
    let a = v.agg;
    let mut out = String::new();
    let date = match range {
        Range::Custom(a, b) => format!(" ({a} to {b})"),
        Range::Today => v.now.format(" (%a, %b %-d)").to_string(),
        _ => String::new(),
    };
    out.push_str(&format!(
        "**AI coding usage · {}**{date}\n",
        range_name(range)
    ));
    out.push_str("```\n");
    out.push_str(&format!(
        "{:<13}{:>9}{:>11}{:>9}\n",
        "Tool", "Tokens", "Cost", "Reqs"
    ));
    let mut rows = Vec::new();
    for (src, t) in tools(a) {
        if filter.allows(src) {
            rows.push((src.label(), t));
        }
    }
    for (name, t) in &rows {
        out.push_str(&format!(
            "{:<13}{:>9}{:>11}{:>9}\n",
            name,
            fmt_tokens(t.total()),
            fmt_cost(t),
            group(t.count as u64)
        ));
    }
    if rows.len() > 1 {
        out.push_str(&format!("{}\n", "─".repeat(42)));
        out.push_str(&format!(
            "{:<13}{:>9}{:>11}{:>9}\n",
            "Total",
            fmt_tokens(a.total.total()),
            fmt_cost(&a.total),
            group(a.total.count as u64)
        ));
    }
    out.push_str("```\n");

    let mut limits = Vec::new();
    if filter.allows(Source::Claude)
        && let Some(c) = v.claude_limits
    {
        limits.extend(c.limits.iter());
    }
    if filter.allows(Source::Codex) {
        limits.extend(v.codex_limits.iter());
    }
    let limits: Vec<String> = limits
        .into_iter()
        .filter(|l| l.resets_at.is_none_or(|r| r > v.now))
        .map(|l| {
            let tag = if l.source == Source::Claude {
                "Claude"
            } else {
                "Codex"
            };
            format!("{tag} {} {:.0}%", l.name.to_lowercase(), l.used_percent)
        })
        .collect();
    if !limits.is_empty() {
        out.push_str(&format!("**Limits:** {}\n", limits.join(" · ")));
    }
    let top: Vec<String> = a
        .models
        .iter()
        .take(3)
        .map(|(_, m, t)| format!("{m} {}", fmt_tokens(t.total())))
        .collect();
    if !top.is_empty() {
        out.push_str(&format!("**Top models:** {}\n", top.join(" · ")));
    }
    out.push_str("-# costs are API list-price estimates · tracked with tokenwatch");
    out
}

fn tools(a: &Agg) -> Vec<(Source, &Totals)> {
    let mut v = vec![(Source::Claude, &a.claude), (Source::Codex, &a.codex)];
    if a.gemini.count > 0 {
        v.push((Source::Gemini, &a.gemini));
    }
    if a.open.count > 0 {
        v.push((Source::OpenCode, &a.open));
    }
    v
}
pub fn source_color(s: Source) -> Color32 {
    match s {
        Source::Claude => CLAUDE,
        Source::Codex => CODEX,
        Source::Gemini => GREEN,
        Source::OpenCode => AMBER,
    }
}

// ---- primitives --------------------------------------------------------------------

fn card<R>(ui: &mut Ui, min_h: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(18, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(min_h);
            add(ui)
        })
        .inner
}

fn card_title(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(semibold(14.0)).color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
    ui.add_space(8.0);
}

fn dot(ui: &mut Ui, c: Color32, r: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(r * 2.0 + 2.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), r, c);
}

fn muted(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text.into()).font(regular(size)).color(MUTED)
}

fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, opts: &[(T, &str)]) {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (v, name) in opts {
                    let on = *value == *v;
                    let galley = ui.painter().layout_no_wrap(
                        name.to_string(),
                        if on { semibold(12.5) } else { regular(12.5) },
                        if on { TEXT } else { MUTED },
                    );
                    let size = Vec2::new(galley.size().x + 22.0, 26.0);
                    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if on {
                        ui.painter().rect_filled(rect, 6, SURFACE_HI);
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, 6, Color32::from_white_alpha(4));
                    }
                    let pos = rect.center() - galley.size() / 2.0;
                    ui.painter().galley(pos, galley, TEXT);
                    if resp.clicked() {
                        *value = *v;
                    }
                }
            });
        });
}

fn button(ui: &mut Ui, text: &str, primary: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        semibold(12.5),
        if primary { BG } else { TEXT },
    );
    let size = galley.size() + Vec2::new(24.0, 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = match (primary, resp.hovered()) {
        (true, false) => TEXT,
        (true, true) => Color32::WHITE,
        (false, false) => SURFACE_HI,
        (false, true) => TRACK,
    };
    ui.painter().rect_filled(rect, 7, fill);
    if !primary {
        ui.painter()
            .rect_stroke(rect, 7, Stroke::new(1.0, BORDER), StrokeKind::Inside);
    }
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, TEXT);
    resp
}

/// "Copy summary" button that briefly turns into a drawn checkmark + "Copied".
/// Keeps a fixed width so the header doesn't shift when the label changes.
fn copy_button(ui: &mut Ui, copied: bool) -> Response {
    let idle = ui
        .painter()
        .layout_no_wrap("Copy summary".into(), semibold(12.5), TEXT);
    let size = idle.size() + Vec2::new(24.0, 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    p.rect_filled(rect, 7, if resp.hovered() { TRACK } else { SURFACE_HI });
    p.rect_stroke(rect, 7, Stroke::new(1.0, BORDER), StrokeKind::Inside);
    if copied {
        let text = p.layout_no_wrap("Copied".into(), semibold(12.5), GREEN);
        let check_w = 11.0;
        let gap = 6.0;
        let x0 = rect.center().x - (check_w + gap + text.size().x) / 2.0;
        let cy = rect.center().y;
        let stroke = Stroke::new(1.8, GREEN);
        p.line_segment([Pos2::new(x0, cy), Pos2::new(x0 + 3.8, cy + 3.8)], stroke);
        p.line_segment(
            [
                Pos2::new(x0 + 3.8, cy + 3.8),
                Pos2::new(x0 + check_w, cy - 4.0),
            ],
            stroke,
        );
        p.galley(
            Pos2::new(x0 + check_w + gap, cy - text.size().y / 2.0),
            text,
            GREEN,
        );
    } else {
        p.galley(rect.center() - idle.size() / 2.0, idle, TEXT);
    }
    resp
}

fn toggle_button(ui: &mut Ui, text: &str, on: bool) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), semibold(12.5), TEXT);
    let size = Vec2::new(galley.size().x + 38.0, galley.size().y + 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if resp.hovered() { TRACK } else { SURFACE_HI };
    ui.painter().rect_filled(rect, 7, fill);
    ui.painter()
        .rect_stroke(rect, 7, Stroke::new(1.0, BORDER), StrokeKind::Inside);
    let c = Pos2::new(rect.left() + 15.0, rect.center().y);
    if on {
        ui.painter().circle_filled(c, 4.0, GREEN);
    } else {
        ui.painter().circle_stroke(c, 3.5, Stroke::new(1.2, MUTED));
    }
    ui.painter().galley(
        Pos2::new(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0),
        galley,
        TEXT,
    );
    resp
}

fn link_button(ui: &mut Ui, text: &str) -> Response {
    let resp = ui
        .add(egui::Label::new(muted(text, 12.0)).sense(Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        let r = resp.rect;
        ui.painter().line_segment(
            [
                Pos2::new(r.left(), r.bottom()),
                Pos2::new(r.right(), r.bottom()),
            ],
            Stroke::new(1.0, MUTED),
        );
    }
    resp
}

fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, (size * 0.25) as u8, SURFACE_HI);
    let w = size * 0.2;
    let b = rect.bottom() - size * 0.22;
    let x1 = rect.left() + size * 0.25;
    let x2 = rect.left() + size * 0.56;
    p.rect_filled(
        Rect::from_min_max(Pos2::new(x1, b - size * 0.36), Pos2::new(x1 + w, b)),
        2,
        CLAUDE,
    );
    p.rect_filled(
        Rect::from_min_max(Pos2::new(x2, b - size * 0.56), Pos2::new(x2 + w, b)),
        2,
        CODEX,
    );
}

fn grid<F: FnMut(&mut Ui, usize)>(ui: &mut Ui, n: usize, per_row: usize, mut f: F) {
    let per_row = per_row.max(1);
    let mut i = 0;
    while i < n {
        let k = per_row.min(n - i);
        let w = (ui.available_width() - GAP * (per_row as f32 - 1.0)) / per_row as f32;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for j in 0..k {
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    f(ui, i + j);
                });
            }
        });
        ui.add_space(GAP - ui.spacing().item_spacing.y);
        i += k;
    }
}

// ---- page ------------------------------------------------------------------------

pub fn draw(app: &mut App, root: &mut Ui, v: &View) {
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(BG)
                .inner_margin(Margin::symmetric(28, 20)),
        )
        .show(root, |ui| {
            header(app, ui, v);
            ui.add_space(10.);
            report_controls(app, ui, v);
            ui.add_space(16.0);
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = GAP;
                    kpis(app, ui, v);
                    if app.filter.allows(Source::Claude) || app.filter.allows(Source::Codex) {
                        limits(app, ui, v);
                    }
                    comparison(app, ui, v);
                    activity(app, ui, v);
                    let wide = ui.available_width() >= 820.0;
                    grid(ui, 2, if wide { 2 } else { 1 }, |ui, i| {
                        if i == 0 {
                            models(ui, v);
                        } else {
                            recent(app, ui, v);
                        }
                    });
                    projects(ui, v);
                    footer(app, ui, v);
                });
        });
    connect_modal(app, root.ctx());
    settings_modal(app, root.ctx(), v);
}

fn header(app: &mut App, ui: &mut Ui, v: &View) {
    let last = v
        .events
        .iter()
        .rev()
        .find(|e| app.filter.allows(e.source))
        .map(|e| e.ts);
    let live = last.is_some_and(|t| v.now - t < Duration::seconds(90));
    ui.horizontal(|ui| {
        logo(ui, 26.0);
        ui.add_space(2.0);
        ui.label(RichText::new("tokenwatch").font(semibold(18.0)));
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.horizontal(|ui| {
                    dot(ui, if live { GREEN } else { SUBTLE }, 3.5);
                    let text = match (live, last, v.last_scan) {
                        (true, _, _) => "Live".to_string(),
                        (false, Some(t), _) => format!("Idle · {}", ago(t, v.now)),
                        (false, None, None) => "Scanning…".to_string(),
                        (false, None, Some(_)) => "No activity".to_string(),
                    };
                    ui.label(RichText::new(text).font(regular(12.0)).color(if live {
                        TEXT
                    } else {
                        MUTED
                    }));
                });
            });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if gear_button(ui).on_hover_text("Settings").clicked() {
                app.settings_open = true;
            }
            ui.add_space(6.0);
            let copied = app
                .copied_at
                .is_some_and(|t| ui.input(|i| i.time) - t < 1.8)
                || std::env::var_os("TOKENWATCH_SHOW_COPIED").is_some();
            if copy_button(ui, copied)
                .on_hover_text("Copy this view as text, ready to paste into Discord or Slack")
                .clicked()
            {
                ui.ctx().copy_text(summary(app.range, app.filter, v));
                app.copied_at = Some(ui.input(|i| i.time));
            }
            if copied {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(300));
            }
            let overlay_label = if app.prefs.overlay {
                "Overlay on"
            } else {
                "Overlay"
            };
            if toggle_button(ui, overlay_label, app.prefs.overlay)
                .on_hover_text("Always-on-top usage pill at the top of your screen")
                .clicked()
            {
                app.set_overlay(!app.prefs.overlay);
            }
        });
    });
}

fn kpis(app: &App, ui: &mut Ui, v: &View) {
    let a = v.agg;
    let (loading, _) = app.pricing_state();
    let window = v.now - Duration::minutes(5);
    let recent: u64 = v
        .events
        .iter()
        .rev()
        .take_while(|e| e.ts >= window)
        .filter(|e| app.filter.allows(e.source))
        .map(|e| e.total())
        .sum();
    let recent_out: u64 = v
        .events
        .iter()
        .rev()
        .take_while(|e| e.ts >= window)
        .filter(|e| app.filter.allows(e.source))
        .map(|e| e.output)
        .sum();

    let split = match app.filter {
        Filter::Both if a.gemini.count + a.open.count > 0 => format!(
            "{} active tools",
            tools(a).iter().filter(|(_, t)| t.count > 0).count()
        ),
        Filter::Both => format!(
            "Claude {}  ·  Codex {}",
            fmt_tokens(a.claude.total()),
            fmt_tokens(a.codex.total())
        ),
        _ => format!(
            "{} out  ·  {} cached",
            fmt_tokens(a.total.output),
            fmt_tokens(a.total.cache_read + a.total.cache_write)
        ),
    };
    let avg = if a.total.count > 0 {
        a.total.total() / a.total.count as u64
    } else {
        0
    };
    let tiles = [
        ("Tokens", fmt_tokens(a.total.total()), split),
        (
            "Estimated cost",
            if loading {
                "…".into()
            } else {
                fmt_cost(&a.total)
            },
            if a.total.priced_count < a.total.count {
                format!(
                    "{} of {} requests priced",
                    a.total.priced_count, a.total.count
                )
            } else {
                "at API list prices".into()
            },
        ),
        (
            "Requests",
            group(a.total.count as u64),
            format!("{} tokens on average", fmt_tokens(avg)),
        ),
        (
            "Burn rate",
            format!("{}/min", fmt_tokens(recent / 5)),
            format!("{} output tokens / min", fmt_tokens(recent_out / 5)),
        ),
    ];
    let per_row = if ui.available_width() >= 860.0 { 4 } else { 2 };
    grid(ui, tiles.len(), per_row, |ui, i| {
        let (name, value, sub) = &tiles[i];
        card(ui, 0.0, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(muted(*name, 12.5));
            ui.label(RichText::new(value).font(semibold(28.0)));
            ui.add(egui::Label::new(muted(sub.clone(), 12.0)).truncate());
        });
    });
}

fn limits(app: &mut App, ui: &mut Ui, v: &View) {
    card(ui, 0.0, |ui| {
        let link = v.link.clone();
        card_title(ui, "Usage limits", |ui| {
            if app.filter.allows(Source::Claude) {
                if link == Some(LinkState::Connected) {
                    if link_button(ui, "Disconnect status line").clicked() {
                        app.do_connect(false);
                    }
                } else if app.prefs.claude_desktop
                    && link_button(ui, "Connect status line").clicked()
                {
                    app.confirm_connect = true;
                }
                if let Some(at) = v.claude_limits.and_then(|c| c.updated_at) {
                    let label = if v.claude_limits.is_some_and(|c| c.desktop) {
                        "Claude Desktop snapshot"
                    } else {
                        "Claude Code updated"
                    };
                    ui.label(muted(format!("{label} {}", ago(at, v.now)), 12.0));
                    ui.add_space(10.0);
                }
            }
        });
        ui.spacing_mut().item_spacing.y = 10.0;

        if app.filter.allows(Source::Claude) {
            let claude = v.claude_limits.filter(|c| !c.limits.is_empty());
            if let Some(c) = claude {
                for l in &c.limits {
                    limit_row(app, ui, l, v.now);
                }
            } else if link == Some(LinkState::Connected) || app.prefs.claude_desktop {
                let message = match (link == Some(LinkState::Connected), app.prefs.claude_desktop) {
                    (true, true) => {
                        "No recent limits. Check Usage in Claude Desktop or use Claude Code in a terminal."
                    }
                    (true, false) => {
                        "No terminal limits yet. Use Claude Code in a terminal or enable Claude Desktop in Settings."
                    }
                    _ => "No recent Desktop snapshot. Check Usage in Claude Desktop.",
                };
                placeholder_row(ui, Source::Claude, message, None);
            } else {
                let resp = placeholder_row(
                    ui,
                    Source::Claude,
                    "Not connected: show your 5-hour and weekly limits",
                    Some("Connect"),
                );
                if resp.is_some_and(|r| r.clicked()) {
                    app.confirm_connect = true;
                }
            }
        }
        if app.filter.allows(Source::Codex) {
            if v.codex_limits.is_empty() {
                placeholder_row(ui, Source::Codex, "No limit data yet", None);
            }
            for l in v.codex_limits {
                limit_row(app, ui, l, v.now);
            }
        }
        for l in all_limits(v) {
            if app.filter.allows(l.source)
                && let Some(eta) = app.insights.forecasts.get(&l.key())
            {
                ui.label(muted(
                    format!(
                        "{} could reach 100% in {} at the recent pace",
                        l.short_label(),
                        countdown(*eta, v.now)
                    ),
                    12.,
                ));
            }
        }
        if app.prefs.overlay && (!v.codex_limits.is_empty() || v.claude_limits.is_some()) {
            let all = all_limits(v);
            let shown = crate::usage::overlay_limit(&all, app.prefs.overlay_limit.as_deref());
            let text = match (shown, app.prefs.overlay_limit.is_some()) {
                (Some(l), true) => format!(
                    "Overlay shows {}. Click a limit to change it.",
                    l.short_label()
                ),
                (Some(l), false) => format!(
                    "Overlay shows the limit closest to running out ({}). Click a limit to pin it.",
                    l.short_label()
                ),
                (None, _) => String::new(),
            };
            ui.label(muted(text, 12.0));
        }
        if let Some((msg, err)) = &app.notice {
            ui.label(
                RichText::new(msg)
                    .font(regular(12.0))
                    .color(if *err { RED } else { MUTED }),
            );
        }
    });
}

/// Every current limit, Claude first.
fn all_limits(v: &View) -> Vec<Limit> {
    let mut all: Vec<Limit> = v
        .claude_limits
        .map(|c| c.limits.clone())
        .unwrap_or_default();
    all.extend(v.codex_limits.iter().cloned());
    all
}

fn row_label(ui: &mut Ui, src: Source, name: &str) {
    ui.allocate_ui_with_layout(
        Vec2::new(210.0, 20.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(210.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            dot(ui, source_color(src), 3.5);
            ui.label(RichText::new(src.label()).font(semibold(13.0)));
            ui.label(muted(name, 13.0));
        },
    );
}

/// A limit row. Clicking it chooses it for the overlay gauge (again: auto).
fn limit_row(app: &mut App, ui: &mut Ui, l: &Limit, now: DateTime<Local>) {
    let key = l.key();
    let chosen = app.prefs.overlay_limit.as_deref() == Some(key.as_str());
    let bg = ui.painter().add(egui::Shape::Noop);
    let row = ui.scope(|ui| limit_row_inner(ui, l, now)).response;
    let cell = row.rect.expand2(Vec2::new(8.0, 3.0));
    let resp = ui
        .interact(cell, egui::Id::unique(("limit-row", &key)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if chosen {
            "Shown in the overlay. Click to go back to automatic (the limit closest to running out)."
        } else {
            "Click to show this limit in the overlay"
        });
    if chosen || resp.hovered() {
        let fill = if resp.hovered() {
            SURFACE_HI
        } else {
            SURFACE_HI.gamma_multiply(0.7)
        };
        ui.painter()
            .set(bg, egui::Shape::rect_filled(cell, 6, fill));
    }
    if chosen {
        // Small marker on the left edge.
        let m = Rect::from_min_size(
            cell.left_top() + Vec2::new(0.0, 5.0),
            Vec2::new(2.5, cell.height() - 10.0),
        );
        ui.painter().rect_filled(m, 1, TEXT);
    }
    if resp.clicked() {
        app.set_overlay_limit((!chosen).then_some(key));
    }
}

fn limit_row_inner(ui: &mut Ui, l: &Limit, now: DateTime<Local>) {
    let expired = l.resets_at.is_some_and(|r| r <= now);
    let pct = if expired { 0.0 } else { l.used_percent };
    let color = if pct >= 90.0 {
        RED
    } else if pct >= 70.0 {
        AMBER
    } else {
        source_color(l.source)
    };
    ui.horizontal(|ui| {
        row_label(ui, l.source, &l.name);
        let right_w = 210.0;
        let bar_w = (ui.available_width() - right_w).max(60.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(bar_w, 20.0), Sense::hover());
        let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 6.0));
        ui.painter().rect_filled(track, 3, TRACK);
        let mut fill = track;
        fill.set_width(track.width() * (pct as f32 / 100.0).clamp(0.0, 1.0));
        if fill.width() > 0.5 {
            ui.painter().rect_filled(fill, 3, color);
        }
        if let Some(seen) = l.seen_at {
            resp.on_hover_text(format!("Last reported {}", ago(seen, now)));
        }
        ui.allocate_ui_with_layout(
            Vec2::new(right_w - 8.0, 20.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                let reset = match l.resets_at {
                    Some(r) if !expired => countdown(r, now),
                    None if l.source == Source::Claude => "Reset unavailable".into(),
                    _ => String::new(),
                };
                ui.add_sized([140.0, 20.0], egui::Label::new(muted(reset, 12.5)));
                ui.label(RichText::new(format!("{pct:.0}%")).font(semibold(13.5)));
            },
        );
    });
}

fn placeholder_row(ui: &mut Ui, src: Source, text: &str, action: Option<&str>) -> Option<Response> {
    ui.horizontal(|ui| {
        row_label(ui, src, "");
        ui.add(egui::Label::new(muted(text, 12.5)).truncate());
        action.map(|a| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                button(ui, a, true)
            })
            .inner
        })
    })
    .inner
}

fn activity(app: &App, ui: &mut Ui, v: &View) {
    let a = v.agg;
    card(ui, 0.0, |ui| {
        card_title(ui, "Activity", |ui| {
            for (src, t) in tools(a).into_iter().rev() {
                if app.filter.allows(src) {
                    ui.label(muted(fmt_tokens(t.total()), 12.5));
                    ui.label(RichText::new(src.label()).font(regular(12.5)));
                    dot(ui, source_color(src), 3.5);
                    ui.add_space(10.0);
                }
            }
        });
        chart(ui, a);
        ui.add_space(12.0);
        token_mix(ui, &a.total);
    });
}

fn chart(ui: &mut Ui, a: &Agg) {
    let n = a.buckets.len().max(1);
    let max = a
        .buckets
        .iter()
        .map(|b| b.claude + b.codex + b.gemini + b.open)
        .max()
        .unwrap_or(0);
    let nice = nice_ceiling(max.max(1));

    let axis_w = 44.0;
    let h = 170.0;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), h + 22.0), Sense::hover());
    let p = ui.painter();
    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + axis_w, rect.top() + 6.0),
        Pos2::new(rect.right(), rect.top() + h),
    );
    for k in 0..=3 {
        let f = k as f32 / 3.0;
        let y = plot.bottom() - plot.height() * f;
        let stroke = if k == 0 {
            Stroke::new(1.0, BORDER)
        } else {
            Stroke::new(1.0, TRACK.gamma_multiply(0.6))
        };
        p.line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            stroke,
        );
        if k > 0 {
            p.text(
                Pos2::new(rect.left(), y),
                Align2::LEFT_CENTER,
                fmt_tokens((nice as f64 * f as f64) as u64),
                regular(11.0),
                SUBTLE,
            );
        }
    }

    let slot = plot.width() / n as f32;
    let bw = (slot * 0.62).clamp(1.0, 28.0);
    let hover = resp.hover_pos();
    let mut tip = None;
    let every = (n as f32 / 8.0).ceil().max(1.0) as usize;
    for (i, b) in a.buckets.iter().enumerate() {
        let col = Rect::from_min_max(
            Pos2::new(plot.left() + slot * i as f32, plot.top()),
            Pos2::new(plot.left() + slot * (i + 1) as f32, plot.bottom()),
        );
        let hovered = hover.is_some_and(|h| col.contains(h));
        if hovered {
            p.rect_filled(
                col.shrink2(Vec2::new(1.0, 0.0)),
                4,
                Color32::from_white_alpha(5),
            );
            tip = Some(i);
        }
        let x = col.center().x - bw / 2.0;
        let mut bottom = plot.bottom();
        for (src, n) in [
            (Source::Claude, b.claude),
            (Source::Codex, b.codex),
            (Source::Gemini, b.gemini),
            (Source::OpenCode, b.open),
        ] {
            if n == 0 {
                continue;
            }
            let top = bottom - plot.height() * n as f32 / nice as f32;
            p.rect_filled(
                Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + bw, bottom)),
                1,
                source_color(src),
            );
            bottom = top;
        }
        if i % every == 0 {
            p.text(
                Pos2::new(col.center().x, plot.bottom() + 7.0),
                Align2::CENTER_TOP,
                &b.label,
                regular(11.0),
                if hovered { TEXT } else { SUBTLE },
            );
        }
    }
    if let Some(i) = tip {
        let b = &a.buckets[i];
        resp.on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(&b.long_label).font(semibold(13.0)));
            for (src, val) in [
                (Source::Claude, b.claude),
                (Source::Codex, b.codex),
                (Source::Gemini, b.gemini),
                (Source::OpenCode, b.open),
            ] {
                if val == 0 {
                    continue;
                }
                ui.horizontal(|ui| {
                    dot(ui, source_color(src), 3.5);
                    ui.label(muted(src.label(), 12.5));
                    ui.label(RichText::new(fmt_tokens(val)).font(semibold(12.5)));
                });
            }
        });
    }
}

/// Round an axis maximum up to 1, 2, 2.5 or 5 × 10^k.
fn nice_ceiling(v: u64) -> u64 {
    let v = v as f64;
    let mag = 10f64.powf(v.log10().floor());
    let step = [1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0]
        .into_iter()
        .find(|m| m * mag >= v)
        .unwrap_or(10.0);
    (step * mag).max(1.0) as u64
}

fn token_mix(ui: &mut Ui, t: &Totals) {
    let parts = [
        ("Input", t.input, Color32::from_rgb(170, 175, 185)),
        ("Output", t.output, AMBER),
        (
            "Cache write",
            t.cache_write,
            Color32::from_rgb(160, 130, 220),
        ),
        ("Cache read", t.cache_read, Color32::from_rgb(64, 70, 84)),
    ];
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3, TRACK);
    let total = t.total() as f32;
    if total > 0.0 {
        let mut x = rect.left();
        for (_, val, c) in parts {
            let w = rect.width() * val as f32 / total;
            if w > 0.0 {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(x, rect.top()),
                        Vec2::new(w.max(2.0), rect.height()),
                    ),
                    0,
                    c,
                );
            }
            x += w;
        }
    }
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (name, val, c) in parts {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
            ui.painter().rect_filled(r.shrink(1.0), 2, c);
            ui.label(muted(name, 12.0));
            ui.label(RichText::new(fmt_tokens(val)).font(regular(12.0)));
            let share = if total > 0.0 {
                val as f32 / total * 100.0
            } else {
                0.0
            };
            ui.label(
                RichText::new(format!("{share:.1}%"))
                    .font(regular(12.0))
                    .color(SUBTLE),
            );
            ui.add_space(12.0);
        }
    });
}

const LIST_ROWS: usize = 8;
const ROW_H: f32 = 34.0;

fn list_height() -> f32 {
    44.0 + LIST_ROWS as f32 * (ROW_H + 2.0)
}

fn models(ui: &mut Ui, v: &View) {
    card(ui, list_height(), |ui| {
        card_title(ui, "Models", |ui| {
            ui.label(muted(format!("{} in range", v.agg.models.len()), 12.0));
        });
        ui.spacing_mut().item_spacing.y = 2.0;
        if v.agg.models.is_empty() {
            ui.label(muted("No usage in this range", 12.5));
        }
        let total = v.agg.total.total().max(1);
        for (src, model, t) in v.agg.models.iter().take(LIST_ROWS) {
            let share = t.total() as f32 / total as f32;
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(rect, 6, Color32::from_white_alpha(4));
            }
            let track = Rect::from_min_max(
                Pos2::new(rect.left() + 24.0, rect.bottom() - 3.0),
                Pos2::new(rect.right() - 10.0, rect.bottom() - 1.0),
            );
            p.rect_filled(track, 1, TRACK);
            let mut bar = track;
            bar.set_width((track.width() * share).max(2.0));
            p.rect_filled(bar, 1, source_color(*src));
            p.circle_filled(
                Pos2::new(rect.left() + 12.0, rect.center().y),
                3.5,
                source_color(*src),
            );
            let cost_x = rect.right() - 10.0;
            let tok_x = cost_x - 78.0;
            let pct_x = tok_x - 70.0;
            let name_max = (pct_x - 50.0 - (rect.left() + 24.0)).max(40.0);
            let galley = ui
                .painter()
                .layout(model.clone(), regular(13.0), TEXT, name_max);
            let name_galley = if galley.rows.len() > 1 {
                ui.painter()
                    .layout_no_wrap(truncate(model, 28), regular(13.0), TEXT)
            } else {
                galley
            };
            p.galley(
                Pos2::new(
                    rect.left() + 24.0,
                    rect.center().y - name_galley.size().y / 2.0,
                ),
                name_galley,
                TEXT,
            );
            p.text(
                Pos2::new(pct_x, rect.center().y),
                Align2::RIGHT_CENTER,
                format!("{:.1}%", share * 100.0),
                regular(12.0),
                SUBTLE,
            );
            p.text(
                Pos2::new(tok_x, rect.center().y),
                Align2::RIGHT_CENTER,
                fmt_tokens(t.total()),
                semibold(13.0),
                TEXT,
            );
            p.text(
                Pos2::new(cost_x, rect.center().y),
                Align2::RIGHT_CENTER,
                fmt_cost(t),
                regular(12.5),
                MUTED,
            );
        }
    });
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

fn recent(app: &App, ui: &mut Ui, v: &View) {
    card(ui, list_height(), |ui| {
        card_title(ui, "Recent requests", |_| {});
        ui.spacing_mut().item_spacing.y = 2.0;
        let start = crate::range_start(app.range, v.now, v.events);
        let rows: Vec<&Event> = v
            .events
            .iter()
            .rev()
            .filter(|e| {
                app.filter.allows(e.source)
                    && e.ts >= start
                    && e.ts.date_naive() <= app.range.end(v.now)
            })
            .take(LIST_ROWS)
            .collect();
        if rows.is_empty() {
            ui.label(muted("Nothing yet", 12.5));
        }
        for e in rows {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(rect, 6, Color32::from_white_alpha(4));
            }
            let cy = rect.center().y;
            p.circle_filled(
                Pos2::new(rect.left() + 12.0, cy),
                3.5,
                source_color(e.source),
            );
            p.text(
                Pos2::new(rect.left() + 24.0, cy),
                Align2::LEFT_CENTER,
                e.ts.format("%H:%M:%S").to_string(),
                mono(12.0),
                SUBTLE,
            );
            p.text(
                Pos2::new(rect.left() + 96.0, cy),
                Align2::LEFT_CENTER,
                truncate(&e.model, 24),
                regular(13.0),
                TEXT,
            );
            p.text(
                Pos2::new(rect.right() - 10.0, cy),
                Align2::RIGHT_CENTER,
                ago(e.ts, v.now),
                regular(12.0),
                SUBTLE,
            );
            p.text(
                Pos2::new(rect.right() - 84.0, cy),
                Align2::RIGHT_CENTER,
                fmt_tokens(e.total()),
                semibold(13.0),
                TEXT,
            );
            resp.on_hover_ui(|ui| {
                ui.label(RichText::new(&e.model).font(semibold(13.0)));
                for (k, val) in [
                    ("Input", e.input),
                    ("Output", e.output),
                    ("Cache write", e.cache_write),
                    ("Cache read", e.cache_read),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(muted(k, 12.0));
                        ui.label(RichText::new(group(val)).font(regular(12.0)));
                    });
                }
            });
        }
    });
}

fn footer(app: &App, ui: &mut Ui, v: &View) {
    let (loading, ready) = app.pricing_state();
    let prices = if crate::demo::on() {
        "sample prices"
    } else if loading {
        "loading prices…"
    } else if ready {
        "prices from LiteLLM"
    } else {
        "prices unavailable offline"
    };
    let scanned = v
        .last_scan
        .map(|t| format!("updated {}", ago(t, v.now)))
        .unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Local usage history  ·  {prices}  ·  {scanned}"))
                .font(regular(11.5))
                .color(SUBTLE),
        );
    });
    ui.add_space(4.0);
}

fn connect_modal(app: &mut App, ctx: &egui::Context) {
    if !app.confirm_connect {
        return;
    }
    let has_other = crate::claude_link::link_state() == LinkState::HasOther;
    let resp = egui::Modal::new(egui::Id::unique("connect"))
        .backdrop_color(Color32::from_black_alpha(160))
        .frame(
            egui::Frame::new()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(22)),
        )
        .show(ctx, |ui| {
            ui.set_width(460.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(RichText::new("Show Claude plan limits").font(semibold(17.0)));
            ui.label(RichText::new("Claude Code status line").font(semibold(14.)));
            ui.label(muted("Receive limits and reset times when using Claude Code in a terminal. This backs up settings.json and registers tokenwatch as the status line command.",13.));
            if has_other {ui.label(muted("Your current status line will still run and display its output.",13.));}
            if !app.prefs.claude_desktop {
                ui.separator();
                ui.label(RichText::new("Claude Desktop · Experimental").font(semibold(14.)));
                ui.label(muted("Read local percentages from plan-usage-history.json without changing Claude Code settings. Reset times are unavailable. Turn this off in Settings.",13.));
            }
            ui.add_space(8.);
            ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                if button(ui,"Use status line",true).clicked(){
                    app.confirm_connect=false;
                    app.do_connect(true);
                }
                if !app.prefs.claude_desktop && button(ui,"Enable Desktop",false).clicked(){
                    app.set_claude_desktop(true);
                    app.confirm_connect=false;
                }
                if link_button(ui,"Cancel").clicked(){app.confirm_connect=false;}
            });
        });
    if resp.should_close() {
        app.confirm_connect = false;
    }
}

/// Square icon button with a painted gear (no font glyph needed).
fn gear_button(ui: &mut Ui) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    p.rect_filled(rect, 7, if resp.hovered() { TRACK } else { SURFACE_HI });
    p.rect_stroke(rect, 7, Stroke::new(1.0, BORDER), StrokeKind::Inside);
    let c = rect.center();
    let color = if resp.hovered() { TEXT } else { MUTED };
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::TAU / 8.0;
        let d = Vec2::new(a.cos(), a.sin());
        p.line_segment([c + d * 4.5, c + d * 7.5], Stroke::new(2.6, color));
    }
    p.circle_stroke(c, 5.0, Stroke::new(2.0, color));
    resp
}

/// iOS-style switch. Returns true when clicked.
fn switch(ui: &mut Ui, on: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let t = ui.ctx().animate_bool_with_time(resp.id, on, 0.12);
    let track = if on { GREEN } else { TRACK };
    let p = ui.painter();
    p.rect_filled(
        rect,
        10,
        track.gamma_multiply(if resp.hovered() { 1.0 } else { 0.9 }),
    );
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    p.circle_filled(Pos2::new(x, rect.center().y), 7.5, TEXT);
    resp.clicked()
}

fn setting_row(ui: &mut Ui, title: &str, body: &str, on: bool, enabled: bool) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - 52.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            let color = if enabled { TEXT } else { MUTED };
            ui.label(RichText::new(title).font(semibold(13.5)).color(color));
            ui.label(muted(body, 12.0));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(enabled, |ui| clicked = switch(ui, on));
        });
    });
    clicked && enabled
}

fn settings_modal(app: &mut App, ctx: &egui::Context, v: &View) {
    if !app.settings_open {
        return;
    }
    let resp = egui::Modal::new(egui::Id::unique("settings"))
        .backdrop_color(Color32::from_black_alpha(160))
        .frame(
            egui::Frame::new()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(22)),
        )
        .show(ctx, |ui| {
            ui.set_width(440.0);
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.label(RichText::new("Settings").font(semibold(17.0)));

            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 175.).max(170.))
                .show(ui, |ui| {
                    ui.set_width(420.);
                    if setting_row(ui,"Claude Desktop · Experimental",
                        "Read plan-usage-history.json for local limit snapshots. No reset times. Independent of the terminal status line.",
                        app.prefs.claude_desktop,true){
                        app.set_claude_desktop(!app.prefs.claude_desktop);
                    }
                    ui.separator();
                    let tray_ok = crate::tray::supported();
                    if setting_row(
                        ui,
                        crate::autostart::label(),
                        if app.prefs.tray && tray_ok {
                            "Opens quietly in the tray when you sign in."
                        } else {
                            "Opens minimized when you sign in."
                        },
                        app.autostart,
                        true,
                    ) {
                        app.set_autostart(!app.autostart);
                    }
                    if setting_row(
                        ui,
                        "Keep running in the tray",
                        if tray_ok {
                            "Closing or minimizing hides the window to the system tray. \
                     Quit from the tray icon's menu."
                        } else {
                            "The tray isn't supported on this platform yet."
                        },
                        app.prefs.tray && tray_ok,
                        tray_ok,
                    ) {
                        let on = !app.prefs.tray;
                        app.set_tray(ctx, on);
                        app.save_preferences();
                    }
                    if setting_row(
                        ui,
                        "Overlay",
                        "Always-on-top usage pill at the top of your screen.",
                        app.prefs.overlay,
                        true,
                    ) {
                        app.set_overlay(!app.prefs.overlay);
                    }
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width() - 190.0);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new("Overlay gauge").font(semibold(13.5)));
                            ui.label(muted("Which limit the collapsed overlay shows.", 12.0));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let all = all_limits(v);
                            let mut pick = app.prefs.overlay_limit.clone();
                            let current = match &pick {
                                None => "Closest to running out".to_string(),
                                Some(k) => all
                                    .iter()
                                    .find(|l| &l.key() == k)
                                    .map(|l| l.short_label())
                                    .unwrap_or_else(|| "Not available now".into()),
                            };
                            egui::ComboBox::from_id_salt("overlay-gauge")
                                .width(180.0)
                                .selected_text(current)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut pick, None, "Closest to running out");
                                    for l in &all {
                                        let label = format!(
                                            "{}  ({:.0}%)",
                                            l.short_label(),
                                            l.used_percent
                                        );
                                        ui.selectable_value(&mut pick, Some(l.key()), label);
                                    }
                                });
                            if pick != app.prefs.overlay_limit {
                                app.set_overlay_limit(pick);
                            }
                        });
                    });

                    preferences(app, ui);
                });
            ui.separator();
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(muted(
                    format!("tokenwatch {}", env!("CARGO_PKG_VERSION")),
                    12.0,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Done", true).clicked() {
                        close = true;
                    }
                    if link_button(ui, "Quit tokenwatch").clicked() {
                        app.quit(ui.ctx());
                    }
                });
            });
            close
        });
    if resp.inner || resp.should_close() {
        app.settings_open = false;
    }
}

fn report_controls(app: &mut App, ui: &mut Ui, v: &View) {
    ui.horizontal_wrapped(|ui| {
        let mut options = vec![
            (Filter::Both, "All tools"),
            (Filter::Only(Source::Claude), "Claude"),
            (Filter::Only(Source::Codex), "Codex"),
        ];
        for (src, label) in [(Source::Gemini, "Gemini"), (Source::OpenCode, "OpenCode")] {
            if app.filter == Filter::Only(src) || v.events.iter().any(|e| e.source == src) {
                options.push((Filter::Only(src), label));
            }
        }
        segmented(ui, &mut app.filter, &options);
        segmented(
            ui,
            &mut app.range,
            &[
                (Range::Today, "Today"),
                (Range::Week, "7 days"),
                (Range::Month, "30 days"),
                (Range::All, "All"),
            ],
        );
        if toggle_button(
            ui,
            "Custom",
            matches!(app.range, Range::Custom(..)) || app.insights.dates_open,
        )
        .clicked()
        {
            app.insights.dates_open = !app.insights.dates_open;
        }
        ui.label(muted("Export", 12.));
        for (label, json) in [("CSV", false), ("JSON", true)] {
            if link_button(ui, label)
                .on_hover_text("Save filtered requests including project names to Downloads")
                .clicked()
            {
                app.insights.feedback = match app.export(v.events, v.now, json) {
                    Ok(p) => format!("Saved {}", p.display()),
                    Err(e) => format!("Export failed · {e}"),
                };
            }
        }
    });
    if app.insights.dates_open {
        ui.horizontal(|ui| {
            for (label, value) in ["From", "Through"].into_iter().zip(&mut app.insights.dates) {
                ui.label(muted(label, 12.));
                ui.add(egui::TextEdit::singleline(value).desired_width(95.));
            }
            let dates = app
                .insights
                .dates
                .each_ref()
                .map(|s| s.parse::<chrono::NaiveDate>());
            if let [Ok(a), Ok(b)] = dates
                && a <= b
                && b <= v.now.date_naive()
                && (b - a).num_days() <= 36525
            {
                if button(ui, "Apply", true).clicked() {
                    app.range = Range::Custom(a, b);
                    app.insights.dates_open = false;
                }
            } else {
                ui.label(muted("Use YYYY-MM-DD, up to today, within 100 years.", 12.));
            }
        });
    }
    if !app.insights.feedback.is_empty() {
        ui.horizontal(|ui| {
            ui.label(muted(&app.insights.feedback, 12.));
            if link_button(ui, "Dismiss").clicked() {
                app.insights.feedback.clear();
            }
        });
    }
    let status = app.insights.update.lock().unwrap().clone();
    if status.starts_with("Version ") && !app.prefs.options.offline {
        ui.hyperlink_to(
            status,
            "https://github.com/B055-dev/tokenwatch/releases/latest",
        );
    }
    if app.prefs.options.offline {
        ui.label(muted("Offline · using cached prices and local logs", 12.));
    }
}

fn comparison(app: &App, ui: &mut Ui, v: &View) {
    if app.range == Range::All && app.prefs.options.budget == 0. {
        return;
    }
    card(ui, 0., |ui| {
        if app.range != Range::All {
            let start = crate::range_start(app.range, v.now, v.events).date_naive();
            let end = app.range.end(v.now);
            let prev = &v.agg.previous;
            let delta = if prev.priced
                && v.agg.total.priced
                && prev.priced_count == prev.count
                && v.agg.total.priced_count == v.agg.total.count
            {
                format!("   ·   {:+.2} USD", v.agg.total.cost - prev.cost)
            } else {
                String::new()
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} – {}",
                        start.format("%b %-d, %Y"),
                        end.format("%b %-d, %Y")
                    ))
                    .font(semibold(13.)),
                );
                let label = if start == end {
                    "Previous day".into()
                } else {
                    format!("Previous {} days", (end - start).num_days() + 1)
                };
                ui.label(muted(
                    format!(
                        "{label}   ·   {} tokens   ·   {}{}",
                        fmt_tokens(prev.total()),
                        fmt_cost(prev),
                        delta
                    ),
                    12.5,
                ));
            });
        }
        let budget = app.prefs.options.budget;
        if budget > 0. {
            let month = &app.insights.month;
            ui.label(muted(
                format!(
                    "{} budget · all tools     {} of {budget:.2} USD",
                    v.now.format("%B"),
                    fmt_cost(month)
                ),
                13.,
            ));
            ui.add(
                egui::ProgressBar::new((month.cost / budget).min(1.) as f32)
                    .fill(if month.cost >= budget { AMBER } else { CODEX })
                    .desired_height(5.),
            );
        }
    });
}

fn projects(ui: &mut Ui, v: &View) {
    card(ui, 0., |ui| {
        card_title(ui, "Projects", |ui| {
            ui.label(muted("Grouped by directory name", 12.));
        });
        egui::ScrollArea::vertical()
            .id_salt("project-list")
            .max_height(220.)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 5.;
                for (name, t) in &v.agg.projects {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [230., 21.],
                            egui::Label::new(RichText::new(truncate(name, 28)).font(regular(13.)))
                                .truncate(),
                        )
                        .on_hover_text(name);
                        ui.add(
                            egui::ProgressBar::new(
                                t.total() as f32 / v.agg.total.total().max(1) as f32,
                            )
                            .desired_width((ui.available_width() - 315.).max(50.))
                            .desired_height(5.)
                            .fill(CODEX),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_sized([95., 20.], egui::Label::new(fmt_cost(t)));
                            ui.add_sized([90., 20.], egui::Label::new(fmt_tokens(t.total())));
                            ui.label(muted(format!("{} requests", group(t.count as u64)), 12.));
                        });
                    });
                }
                if v.agg.projects.is_empty() {
                    ui.label(muted("No requests in this period", 12.));
                }
            });
    });
}

fn preferences(app: &mut App, ui: &mut Ui) {
    let old = app.prefs.options.clone();
    let opts = &mut app.prefs.options;
    ui.separator();
    ui.label(RichText::new("Budgets and alerts").font(semibold(14.)));
    ui.horizontal(|ui| {
        ui.label("Monthly budget");
        ui.add(
            egui::DragValue::new(&mut opts.budget)
                .range(0.0..=1e9)
                .prefix("$")
                .fixed_decimals(2),
        );
        ui.label(muted("API estimates · 0 disables", 12.));
    });
    if setting_row(
        ui,
        "Desktop notifications",
        "Alert on limits, budget and high burn.",
        opts.alerts,
        true,
    ) {
        opts.alerts = !opts.alerts;
    }
    if opts.alerts {
        if !crate::demo::on() {
            if link_button(ui, "Send test notification").clicked() {
                app.insights
                    .notify(crate::notifications::TEST_BODY.into(), true);
            }
            let status = app.insights.notification_status.lock().unwrap().clone();
            if !status.is_empty() {
                ui.label(muted(status, 12.));
            }
        }
        ui.horizontal(|ui| {
            ui.label("Usage thresholds");
            for pct in &mut opts.thresholds {
                ui.add(egui::DragValue::new(pct).range(1..=100).suffix("%"));
            }
        });
        ui.checkbox(&mut opts.resets, "Notify when a plan window resets");
        ui.horizontal(|ui| {
            ui.label("High burn");
            ui.add(
                egui::DragValue::new(&mut opts.burn)
                    .range(0..=1_000_000_000)
                    .speed(1000)
                    .suffix(" tokens/min"),
            );
            ui.label(muted("0 disables", 12.));
        });
    }
    ui.separator();
    ui.label(RichText::new("Network").font(semibold(14.)));
    if setting_row(
        ui,
        "Offline mode",
        "Pauses price downloads and release checks. Existing requests may finish.",
        opts.offline,
        true,
    ) {
        opts.offline = !opts.offline;
    }
    ui.add_enabled_ui(!opts.offline && !crate::demo::on(), |ui| {
        if setting_row(
            ui,
            "Check GitHub on startup",
            "Notify me of new releases.",
            opts.updates,
            true,
        ) {
            opts.updates = !opts.updates;
        }
        ui.horizontal(|ui| {
            if link_button(ui, "Check now").clicked() {
                app.insights.check_update();
            }
            ui.label(muted(app.insights.update.lock().unwrap().clone(), 12.));
        });
    });
    if old != *opts {
        app.save_preferences();
    }
}
