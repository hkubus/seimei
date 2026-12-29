//! Native renderer for all 10 seimei chart types, SVG artifact preview, 2x PNG clipboard copy, and fullscreen zoom.
//! Geometry, interaction, and visual tokens mirror web/chart.js, web/table-ui.js, and web/style.css.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Div, Element, ElementId, FocusHandle, FontWeight,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, KeyDownEvent, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, RenderImage, SharedString, Stateful, Styled, Window, div,
    hsla_to_rgba, img, px, swap_rgba_pa_to_bgra,
};
use image::{Frame, RgbaImage};
use seimei_client::chart::{
    CalendarDay, ChartKind, ChartSpec, DAY_MS, MONTHS, MeterRow, RangeRow, ScatterSeries, SeriesData, Tile,
    TimelineEvent, TreemapItem, civil_from_days, date_text, fmt_num, iso_day, nice_ticks, parse_chart, squarify,
    utc_ms, weeks_of,
};
use seimei_client::markdown::Inline;
use seimei_client::tex::{esc_xml, format_latex};

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon, icon_inherited};
use crate::components::markdown::render_styled_segment;
use crate::components::widgets::{focus_ring_style, modal_sheet, tooltip_view};
use crate::motion::{effects_fast, is_reduced_motion};
use crate::state::ActiveSheet;
use crate::theme::{AlphaExt, M3Shape, SeimeiTheme, mono_font, state_layer_press};

const CHAR_W: f64 = 6.6;
const PLOT_H: f64 = 150.0;
const TOP: f64 = 8.0;
const AXIS_H: f64 = 22.0;
const HEIGHT: f64 = TOP + PLOT_H + AXIS_H;
const ROW_GAP: f64 = 10.0;
const REF_H: f64 = 16.0;
const SCATTER_H: f64 = 190.0;
const NAME_H: f64 = 16.0;
const LABEL_MAX: usize = 12;
const REACH: f64 = 24.0;
const SPAN_H: f64 = 14.0;
const TRACK: f64 = 22.0;
const LANE_H: f64 = 20.0;
const EVENT_H: f64 = 8.0;
const CAL_TOP: f64 = 16.0;
const CAL_LEFT: f64 = 30.0;
const TREE_H: f64 = 240.0;
const TILE_PAD: f64 = 6.0;
const FAINT: f64 = 8.0;
const STRONG: f64 = 50.0;
const MAX_TABLE_COL_W: f64 = 340.0;
const SVG_CACHE_CAP: usize = 24;
const PLOT_CACHE_CAP: usize = 24;
const CHART_UI_CAP: usize = 128;

static FONT_DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
type ChartSpecCache = HashMap<(u64, usize), Result<Arc<ChartSpec>, String>>;

static CHART_SPEC_CACHE: OnceLock<Mutex<ChartSpecCache>> = OnceLock::new();
static SVG_CACHE: OnceLock<Mutex<SvgLruCache>> = OnceLock::new();
static PLOT_CACHE: OnceLock<Mutex<HashMap<u64, CachedPlot>>> = OnceLock::new();
static FLASH_STATES: OnceLock<Mutex<HashMap<String, ToolFlash>>> = OnceLock::new();
static CHART_UI_STATE: OnceLock<Mutex<HashMap<String, ChartUiState>>> = OnceLock::new();
static RICH_TABLE_OVERLAY: OnceLock<Mutex<Option<(u64, RichTableData)>>> = OnceLock::new();

#[derive(Clone)]
struct CachedPlot {
    image: Arc<RenderImage>,
    w: f32,
    h: f32,
    plot_h: f64,
    hit: Arc<ChartHitModel>,
}

#[derive(Clone)]
struct CachedImage {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
}

#[derive(Default)]
struct SvgLruCache {
    clock: u64,
    entries: HashMap<u64, (u64, CachedImage)>,
}

impl SvgLruCache {
    fn get(&mut self, key: u64) -> Option<CachedImage> {
        let entry = self.entries.get_mut(&key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.0 = self.clock;
        Some(entry.1.clone())
    }

    fn insert(&mut self, key: u64, val: CachedImage, cap: usize) -> Option<Arc<RenderImage>> {
        self.clock = self.clock.wrapping_add(1);
        let mut evicted = None;
        if !self.entries.contains_key(&key)
            && self.entries.len() >= cap.max(1)
            && let Some(oldest_key) = self.entries.iter().min_by_key(|(_, (stamp, _))| *stamp).map(|(k, _)| *k)
            && let Some((_, old)) = self.entries.remove(&oldest_key)
        {
            evicted = Some(old.image);
        }
        if let Some((_, prev)) = self.entries.insert(key, (self.clock, val)) {
            evicted = Some(prev.image);
        }
        evicted
    }
}

/// Clears all chart and SVG caches and returns any retained `RenderImage`s so their GPU atlas tiles can be dropped.
pub(crate) fn clear_caches() -> Vec<Arc<RenderImage>> {
    let mut images = Vec::new();
    if let Some(cache) = SVG_CACHE.get()
        && let Ok(mut g) = cache.lock()
    {
        for (_, (_, cached)) in std::mem::take(&mut g.entries) {
            images.push(cached.image);
        }
    }
    if let Some(cache) = PLOT_CACHE.get()
        && let Ok(mut g) = cache.lock()
    {
        for (_, plot) in std::mem::take(&mut *g) {
            images.push(plot.image);
        }
    }
    if let Some(cache) = CHART_SPEC_CACHE.get()
        && let Ok(mut g) = cache.lock()
    {
        g.clear();
    }
    if let Some(cache) = CHART_UI_STATE.get()
        && let Ok(mut g) = cache.lock()
    {
        g.clear();
    }
    if let Some(slot) = RICH_TABLE_OVERLAY.get()
        && let Ok(mut g) = slot.lock()
    {
        *g = None;
    }
    if let Some(slot) = FLASH_STATES.get()
        && let Ok(mut g) = slot.lock()
    {
        g.clear();
    }
    images
}

#[derive(Clone)]
struct ToolFlash {
    text: &'static str,
    ok: bool,
    expires_at: Instant,
}

#[derive(Clone, Default)]
struct ChartUiState {
    active_idx: Option<usize>,
    measured_width: Option<f64>,
    keyboard_locked: bool,
    focus: Option<FocusHandle>,
}

#[derive(Clone)]
struct RichTableData {
    headers: Arc<[Vec<Inline>]>,
    rows: Arc<[Vec<Vec<Inline>>]>,
}

fn font_db() -> Arc<usvg::fontdb::Database> {
    FONT_DB
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_font_data(crate::assets::FONT_GOOGLE_SANS_LATIN.to_vec());
            db.load_font_data(crate::assets::FONT_ROBOTO_FLEX_CYR.to_vec());
            db.load_font_data(crate::assets::FONT_ROBOTO_MONO_LATIN.to_vec());
            db.load_font_data(crate::assets::FONT_ROBOTO_MONO_CYR.to_vec());
            db.set_sans_serif_family("Google Sans Flex");
            db.set_monospace_family("Roboto Mono");
            Arc::new(db)
        })
        .clone()
}

fn hash_key(svg: &str, scale: f32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    svg.hash(&mut h);
    scale.to_bits().hash(&mut h);
    h.finish()
}

fn table_fingerprint(headers: &[String], rows: &[Vec<String>]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    headers.hash(&mut h);
    rows.hash(&mut h);
    h.finish()
}

/// Registers structured Markdown table cells so `render_table_overlay` preserves inline formatting.
pub fn store_rich_table(
    plain_headers: &[String],
    plain_rows: &[Vec<String>],
    rich_headers: Arc<[Vec<Inline>]>,
    rich_rows: Arc<[Vec<Vec<Inline>>]>,
) {
    let fp = table_fingerprint(plain_headers, plain_rows);
    let slot = RICH_TABLE_OVERLAY.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = slot.lock() {
        *g = Some((fp, RichTableData { headers: rich_headers, rows: rich_rows }));
    }
}

fn lookup_rich_table(plain_headers: &[String], plain_rows: &[Vec<String>]) -> Option<RichTableData> {
    let fp = table_fingerprint(plain_headers, plain_rows);
    let slot = RICH_TABLE_OVERLAY.get_or_init(|| Mutex::new(None));
    let g = slot.lock().ok()?;
    g.as_ref().and_then(|(stored_fp, data)| (*stored_fp == fp).then(|| data.clone()))
}

fn active_flash(flash_key: &str) -> Option<(&'static str, bool)> {
    let map = FLASH_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = map.lock().ok()?;
    let now = Instant::now();
    if let Some(f) = g.get(flash_key) {
        if f.expires_at > now {
            return Some((f.text, f.ok));
        }
        g.remove(flash_key);
    }
    None
}

/// Returns true while a toolbar button is flashing its inline confirmation state.
pub fn is_tool_flashing(flash_key: &str) -> bool {
    active_flash(flash_key).is_some()
}

/// Flashes an inline checkmark/error confirmation on a card tool button for 1.6s (matching web/table-ui.js).
pub fn trigger_tool_flash(flash_key: String, text: &'static str, ok: bool, cx: &mut Context<SeimeiApp>) {
    let map = FLASH_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut g) = map.lock() {
        g.insert(flash_key, ToolFlash { text, ok, expires_at: Instant::now() + Duration::from_millis(1600) });
    }
    cx.notify();
    cx.spawn(async move |weak, cx| {
        cx.background_executor().timer(Duration::from_millis(1600)).await;
        if let Ok(mut g) = FLASH_STATES.get_or_init(|| Mutex::new(HashMap::new())).lock() {
            let now = Instant::now();
            g.retain(|_, v| v.expires_at > now);
        }
        let _ = weak.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

#[cfg(test)]
static TEST_TOOL_BTN_BOUNDS: OnceLock<Mutex<HashMap<String, Bounds<Pixels>>>> = OnceLock::new();

#[cfg(test)]
pub(crate) fn test_tool_btn_bounds(id: &str) -> Option<Bounds<Pixels>> {
    TEST_TOOL_BTN_BOUNDS.get()?.lock().ok()?.get(id).copied()
}

/// Renders a 28px rounded-8px `container_high` toolbar pill button matching `.card-tool-btn` in web/style.css.
pub fn card_tool_btn(
    id: impl Into<ElementId>,
    icon_kind: Icon,
    title: impl Into<SharedString>,
    flash_key: Option<&str>,
    t: &SeimeiTheme,
) -> Stateful<Div> {
    let elem_id = id.into();
    #[cfg(test)]
    let test_key = match &elem_id {
        ElementId::Name(name) => name.to_string(),
        other => format!("{other:?}"),
    };
    let flash = flash_key.and_then(active_flash);
    let hover_bg = t.container_highest;
    let press_bg = state_layer_press(t.text, hover_bg);
    let hover_fg = t.text;
    let reduced = is_reduced_motion();
    let mut btn = div()
        .id(elem_id)
        .min_w(px(28.0))
        .h(px(28.0))
        .px(px(6.0))
        .rounded(px(M3Shape::SM))
        .bg(t.container_high)
        .text_color(t.text_2)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(|s| focus_ring_style(s, t))
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .active(move |s| s.bg(press_bg).text_color(hover_fg))
        .tooltip(tooltip_view(title, t));
    if !reduced {
        btn = btn.transitions(|tr| tr.bg(effects_fast()).text_color(effects_fast()));
    }

    if let Some((label, ok)) = flash {
        let fg = if ok { t.ok } else { t.error };
        let ic = if ok { Icon::Check } else { Icon::Close };
        btn = btn.text_color(fg).child(icon(ic, 14.0, fg)).child(div().whitespace_nowrap().text_color(fg).child(label));
    } else {
        btn = btn.child(icon_inherited(icon_kind, 15.0));
    }
    #[cfg(test)]
    {
        btn = btn.on_prepaint(move |prepaint, _, _| {
            if let Ok(mut map) = TEST_TOOL_BTN_BOUNDS.get_or_init(|| Mutex::new(HashMap::new())).lock() {
                map.insert(test_key.clone(), prepaint.bounds);
            }
        });
    }
    btn
}

/// Rasterizes an SVG string into a GPUI RenderImage at the given scale factor using a bounded LRU cache.
pub fn rasterize_svg(svg: &str, scale: f32) -> Option<(Arc<RenderImage>, f32, f32)> {
    let cache = SVG_CACHE.get_or_init(|| Mutex::new(SvgLruCache::default()));
    let key = hash_key(svg, scale);
    if let Ok(mut guard) = cache.lock()
        && let Some(hit) = guard.get(key)
    {
        return Some((hit.image, hit.width, hit.height));
    }

    let opts =
        usvg::Options { fontdb: font_db(), font_family: "Google Sans Flex".to_string(), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(svg, &opts).ok()?;
    let size = tree.size();
    let max_dim = size.width().max(size.height()).max(1.0);
    let eff_scale = scale.min(4096.0 / max_dim);
    let w_px = (size.width() * eff_scale).ceil().max(1.0) as u32;
    let h_px = (size.height() * eff_scale).ceil().max(1.0) as u32;

    let mut pixmap = tiny_skia::Pixmap::new(w_px, h_px)?;
    let tf = tiny_skia::Transform::from_scale(eff_scale, eff_scale);
    resvg::render(&tree, tf, &mut pixmap.as_mut());

    let mut bytes = pixmap.take();
    for px_bytes in bytes.as_chunks_mut::<4>().0 {
        swap_rgba_pa_to_bgra(px_bytes);
    }
    let buf = RgbaImage::from_raw(w_px, h_px, bytes)?;
    let image = Arc::new(RenderImage::new(vec![Frame::new(buf)]));

    if let Ok(mut guard) = cache.lock()
        && let Some(evicted) = guard.insert(
            key,
            CachedImage { image: image.clone(), width: size.width(), height: size.height() },
            SVG_CACHE_CAP,
        )
    {
        crate::memory::queue_drop_render_image(evicted);
    }
    Some((image, size.width(), size.height()))
}

/// Copies an SVG rendered at 2x PNG to clipboard (or saves PNG on fallback) and returns inline flash copy `(label, ok)`.
pub fn copy_svg_as_png_2x_outcome(svg: &str, title: Option<&str>) -> (&'static str, bool) {
    let opts =
        usvg::Options { fontdb: font_db(), font_family: "Google Sans Flex".to_string(), ..usvg::Options::default() };
    let Ok(tree) = usvg::Tree::from_str(svg, &opts) else {
        return ("Failed", false);
    };
    let size = tree.size();
    let max_dim = size.width().max(size.height()).max(1.0);
    let scale = 2.0_f32.min(4096.0 / max_dim);
    let w_px = (size.width() * scale).ceil().max(1.0) as u32;
    let h_px = (size.height() * scale).ceil().max(1.0) as u32;
    let Some(mut pixmap) = tiny_skia::Pixmap::new(w_px, h_px) else {
        return ("Failed", false);
    };
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());

    // Unpremultiply RGBA for arboard and PNG encoding.
    let mut rgba = pixmap.take();
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = p[3];
        if a > 0 && a < 255 {
            let af = a as f32 / 255.0;
            p[0] = ((p[0] as f32 / af).min(255.0)) as u8;
            p[1] = ((p[1] as f32 / af).min(255.0)) as u8;
            p[2] = ((p[2] as f32 / af).min(255.0)) as u8;
        }
    }

    if let Ok(mut clip) = arboard::Clipboard::new() {
        let img_data = arboard::ImageData { width: w_px as usize, height: h_px as usize, bytes: Cow::Borrowed(&rgba) };
        if clip.set_image(img_data).is_ok() {
            return ("Copied", true);
        }
    }

    let slug = slug_name(title);
    let out_dir = seimei_client::cache::default_data_dir().join("exports");
    let _ = std::fs::create_dir_all(&out_dir);
    let out_path = out_dir.join(format!("{slug}.png"));
    let Some(img_buf) = RgbaImage::from_raw(w_px, h_px, rgba) else {
        return ("Failed", false);
    };
    if img_buf.save(&out_path).is_ok() { ("Saved", true) } else { ("Failed", false) }
}

fn slug_name(title: Option<&str>) -> String {
    let raw = title.unwrap_or("chart").trim().to_lowercase();
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let clean = out.trim_matches('-');
    if clean.is_empty() { "chart".to_string() } else { clean.to_string() }
}

pub fn hsla_hex(c: Hsla) -> String {
    let ra = hsla_to_rgba(c);
    let r = (ra.color.red.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (ra.color.green.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (ra.color.blue.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn cut_to(s: &str, cut: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > cut {
        let keep = cut.saturating_sub(1).max(1);
        let prefix: String = chars[..keep].iter().collect();
        format!("{prefix}\u{2026}")
    } else {
        s.to_string()
    }
}

/// Wraps text into lines fitting `max_w` pixels (matching `wrapLines` in web/table-ui.js).
pub fn wrap_svg_lines(text: &str, max_w: f64, char_w: f64) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let max_chars = ((max_w / char_w).floor() as usize).max(4);
    if text.chars().count() <= max_chars {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let next_len =
            if line.is_empty() { word.chars().count() } else { line.chars().count() + 1 + word.chars().count() };
        if next_len <= max_chars {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        } else if line.is_empty() {
            let mut chunk = String::new();
            for ch in word.chars() {
                if !chunk.is_empty() && chunk.chars().count() >= max_chars {
                    lines.push(std::mem::take(&mut chunk));
                }
                chunk.push(ch);
            }
            line = chunk;
        } else {
            lines.push(std::mem::take(&mut line));
            if word.chars().count() <= max_chars {
                line.push_str(word);
            } else {
                let mut chunk = String::new();
                for ch in word.chars() {
                    if !chunk.is_empty() && chunk.chars().count() >= max_chars {
                        lines.push(std::mem::take(&mut chunk));
                    }
                    chunk.push(ch);
                }
                line = chunk;
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() { vec![String::new()] } else { lines }
}

fn series_color(t: &SeimeiTheme, i: usize) -> Hsla {
    match i % 3 {
        0 => t.chart_1,
        1 => t.chart_2,
        _ => t.chart_3,
    }
}

fn chart_ui_snapshot(key: &str) -> ChartUiState {
    let map = CHART_UI_STATE.get_or_init(|| Mutex::new(HashMap::new()));
    map.lock().ok().and_then(|g| g.get(key).cloned()).unwrap_or_default()
}

fn update_chart_ui(key: &str, f: impl FnOnce(&mut ChartUiState)) {
    let map = CHART_UI_STATE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut g) = map.lock() {
        if let Some(st) = g.get_mut(key) {
            f(st);
            return;
        }
        if g.len() >= CHART_UI_CAP
            && let Some(drop_key) = g.keys().next().cloned()
        {
            g.remove(&drop_key);
        }
        f(g.entry(key.to_string()).or_default());
    }
}

// ---------- Interactive chart hit-testing & tooltips (web/chart.js parity) ----------

#[derive(Clone, Debug)]
struct ScatterHitPt {
    x_px: f64,
    y_px: f64,
    x: f64,
    y: f64,
    label: Option<String>,
    si: usize,
}

#[derive(Clone, Debug)]
struct TimelineHitEv {
    x0: f64,
    x1: f64,
    room: (f64, f64),
    row_y: f64,
    under: bool,
    span: bool,
    label: String,
    lane: String,
    when_text: String,
}

#[derive(Clone, Debug)]
enum ChartHitModel {
    Line {
        left: f64,
        plot_w: f64,
        n: usize,
        x_coords: Vec<f64>,
        labels: Vec<String>,
        series_names: Vec<String>,
        series_vals: Vec<Vec<Option<f64>>>,
        unit: Option<String>,
    },
    Bar {
        left: f64,
        band: f64,
        n: usize,
        x_coords: Vec<f64>,
        labels: Vec<String>,
        series_names: Vec<String>,
        series_vals: Vec<Vec<Option<f64>>>,
        stacked_totals: Option<Vec<Option<f64>>>,
        unit: Option<String>,
    },
    Hbar {
        ref_top: f64,
        row_h: f64,
        left: f64,
        n: usize,
        labels: Vec<String>,
        series_names: Vec<String>,
        series_vals: Vec<Vec<Option<f64>>>,
        stacked_totals: Option<Vec<Option<f64>>>,
        unit: Option<String>,
    },
    Scatter {
        top: f64,
        pts: Vec<ScatterHitPt>,
        x_name: String,
        y_name: String,
        x_unit: Option<String>,
        y_unit: Option<String>,
        series_names: Vec<String>,
        multi: bool,
    },
    Range {
        row_h: f64,
        left: f64,
        plot_h: f64,
        narrow: bool,
        rows: Vec<RangeRow>,
        unit: Option<String>,
        mark_name: String,
    },
    Timeline {
        plot_h: f64,
        named: bool,
        events: Vec<TimelineHitEv>,
    },
    Calendar {
        start_ms: i64,
        weeks: i64,
        pitch: f64,
        cell: f64,
        days: Vec<CalendarDay>,
        index: HashMap<String, usize>,
        unit: Option<String>,
    },
    Treemap {
        items: Vec<TreemapItem>,
        tiles: Vec<Tile>,
        total: f64,
        unit: Option<String>,
    },
}

#[derive(Clone, Debug)]
struct TooltipRow {
    value: String,
    label: Option<String>,
    color: Option<Hsla>,
    indented: bool,
}

#[derive(Clone, Debug)]
struct ChartTooltip {
    header: Option<String>,
    rows: Vec<TooltipRow>,
    left: Option<f32>,
    right: Option<f32>,
    top: Option<f32>,
    bottom: Option<f32>,
}

impl ChartHitModel {
    fn datum_count(&self) -> usize {
        match self {
            ChartHitModel::Line { n, .. } | ChartHitModel::Bar { n, .. } | ChartHitModel::Hbar { n, .. } => *n,
            ChartHitModel::Scatter { pts, .. } => pts.len(),
            ChartHitModel::Range { rows, .. } => rows.len(),
            ChartHitModel::Timeline { events, .. } => events.len(),
            ChartHitModel::Calendar { days, .. } => days.len(),
            ChartHitModel::Treemap { items, .. } => items.len(),
        }
    }

    fn is_vertical_nav(&self) -> bool {
        matches!(self, ChartHitModel::Hbar { .. } | ChartHitModel::Range { .. })
    }

    fn pick(&self, px_x: f64, px_y: f64) -> Option<usize> {
        match self {
            ChartHitModel::Line { left, plot_w, n, .. } => {
                if *n == 0 {
                    return None;
                }
                if *n == 1 {
                    return Some(0);
                }
                let raw = (((px_x - *left) / (*plot_w).max(1.0)) * (*n - 1) as f64).round() as isize;
                Some(raw.clamp(0, (*n - 1) as isize) as usize)
            }
            ChartHitModel::Bar { left, band, n, .. } => {
                if *n == 0 {
                    return None;
                }
                let raw = ((px_x - *left) / (*band).max(1.0)).floor() as isize;
                Some(raw.clamp(0, (*n - 1) as isize) as usize)
            }
            ChartHitModel::Hbar { ref_top, row_h, n, .. } => {
                if *n == 0 {
                    return None;
                }
                let raw = ((px_y - *ref_top) / (*row_h).max(1.0)).floor() as isize;
                Some(raw.clamp(0, (*n - 1) as isize) as usize)
            }
            ChartHitModel::Scatter { pts, .. } => {
                let mut best = None;
                let mut best_d = REACH;
                for (i, p) in pts.iter().enumerate() {
                    let d = (p.x_px - px_x).hypot(p.y_px - px_y);
                    if d < best_d {
                        best = Some(i);
                        best_d = d;
                    }
                }
                best
            }
            ChartHitModel::Range { row_h, rows, .. } => {
                if rows.is_empty() {
                    return None;
                }
                let raw = (px_y / (*row_h).max(1.0)).floor() as isize;
                Some(raw.clamp(0, (rows.len() - 1) as isize) as usize)
            }
            ChartHitModel::Timeline { events, .. } => {
                let mut best = None;
                let mut best_d = REACH;
                for (i, e) in events.iter().enumerate() {
                    let dy = px_y - e.row_y;
                    let max_dy = if e.under { 1.5 } else { 0.5 } * TRACK;
                    if dy < -TRACK / 2.0 || dy > max_dy {
                        continue;
                    }
                    let d = if px_x < e.room.0 {
                        e.room.0 - px_x
                    } else if px_x > e.room.1 {
                        px_x - e.room.1
                    } else {
                        0.0
                    };
                    if d < best_d {
                        best = Some(i);
                        best_d = d;
                    }
                }
                best
            }
            ChartHitModel::Calendar { start_ms, weeks, pitch, index, .. } => {
                let w = ((px_x - CAL_LEFT) / (*pitch).max(1.0)).floor() as i64;
                let d = ((px_y - CAL_TOP) / (*pitch).max(1.0)).floor() as i64;
                if w < 0 || w >= *weeks || !(0..=6).contains(&d) {
                    return None;
                }
                let key = iso_day(*start_ms + (w * 7 + d) * DAY_MS);
                index.get(&key).copied()
            }
            ChartHitModel::Treemap { tiles, .. } => tiles
                .iter()
                .find(|t| px_x >= t.x && px_x < t.x + t.w && px_y >= t.y && px_y < t.y + t.h)
                .map(|t| t.index),
        }
    }

    fn build_tooltip(&self, at: usize, width: f64, height: f64, t: &SeimeiTheme) -> Option<ChartTooltip> {
        match self {
            ChartHitModel::Line { x_coords, labels, series_names, series_vals, unit, .. } => {
                let lbl = labels.get(at)?;
                let single = series_vals.len() == 1;
                let mut rows = Vec::new();
                for (si, vals) in series_vals.iter().enumerate() {
                    let v = match vals.get(at).copied().flatten() {
                        Some(n) => fmt_num(n, unit.as_deref(), false),
                        None => "\u{2013}".to_string(),
                    };
                    rows.push(TooltipRow {
                        value: v,
                        label: (!single).then(|| series_names[si].clone()),
                        color: Some(series_color(t, si)),
                        indented: false,
                    });
                }
                let cx = *x_coords.get(at).unwrap_or(&0.0);
                let (left, right) = if cx < width / 2.0 {
                    (Some((cx + 12.0) as f32), None)
                } else {
                    (None, Some((width - cx + 12.0).max(0.0) as f32))
                };
                Some(ChartTooltip { header: Some(lbl.clone()), rows, left, right, top: Some(0.0), bottom: None })
            }
            ChartHitModel::Bar { x_coords, labels, series_names, series_vals, stacked_totals, unit, .. } => {
                let lbl = labels.get(at)?;
                let single = series_vals.len() == 1;
                let mut rows = Vec::new();
                for (si, vals) in series_vals.iter().enumerate() {
                    let v = match vals.get(at).copied().flatten() {
                        Some(n) => fmt_num(n, unit.as_deref(), false),
                        None => "\u{2013}".to_string(),
                    };
                    rows.push(TooltipRow {
                        value: v,
                        label: (!single).then(|| series_names[si].clone()),
                        color: Some(series_color(t, si)),
                        indented: false,
                    });
                }
                if let Some(totals) = stacked_totals
                    && let Some(tot) = totals.get(at).copied().flatten()
                {
                    rows.push(TooltipRow {
                        value: fmt_num(tot, unit.as_deref(), false),
                        label: Some("total".to_string()),
                        color: None,
                        indented: true,
                    });
                }
                let cx = *x_coords.get(at).unwrap_or(&0.0);
                let (left, right) = if cx < width / 2.0 {
                    (Some((cx + 12.0) as f32), None)
                } else {
                    (None, Some((width - cx + 12.0).max(0.0) as f32))
                };
                Some(ChartTooltip { header: Some(lbl.clone()), rows, left, right, top: Some(0.0), bottom: None })
            }
            ChartHitModel::Hbar {
                ref_top,
                row_h,
                left,
                n,
                labels,
                series_names,
                series_vals,
                stacked_totals,
                unit,
            } => {
                let lbl = labels.get(at)?;
                let single = series_vals.len() == 1;
                let mut rows = Vec::new();
                for (si, vals) in series_vals.iter().enumerate() {
                    let v = match vals.get(at).copied().flatten() {
                        Some(n) => fmt_num(n, unit.as_deref(), false),
                        None => "\u{2013}".to_string(),
                    };
                    rows.push(TooltipRow {
                        value: v,
                        label: (!single).then(|| series_names[si].clone()),
                        color: Some(series_color(t, si)),
                        indented: false,
                    });
                }
                if let Some(totals) = stacked_totals
                    && let Some(tot) = totals.get(at).copied().flatten()
                {
                    rows.push(TooltipRow {
                        value: fmt_num(tot, unit.as_deref(), false),
                        label: Some("total".to_string()),
                        color: None,
                        indented: true,
                    });
                }
                let rtop = *ref_top + at as f64 * *row_h + ROW_GAP / 2.0;
                let (top, bottom) = if rtop + *row_h < height / 2.0 || *n < 4 {
                    (Some((rtop + *row_h) as f32), None)
                } else {
                    (None, Some((height - rtop + 4.0).max(0.0) as f32))
                };
                Some(ChartTooltip {
                    header: Some(lbl.clone()),
                    rows,
                    left: Some(*left as f32),
                    right: None,
                    top,
                    bottom,
                })
            }
            ChartHitModel::Scatter { top: plot_top, pts, x_name, y_name, x_unit, y_unit, series_names, multi } => {
                let p = pts.get(at)?;
                let mut head_parts = Vec::new();
                if let Some(l) = &p.label {
                    head_parts.push(l.as_str());
                }
                if *multi {
                    head_parts.push(series_names[p.si].as_str());
                }
                let header = (!head_parts.is_empty()).then(|| head_parts.join(" \u{00b7} "));
                let rows = vec![
                    TooltipRow {
                        value: fmt_num(p.x, x_unit.as_deref(), false),
                        label: Some(x_name.clone()),
                        color: multi.then(|| series_color(t, p.si)),
                        indented: false,
                    },
                    TooltipRow {
                        value: fmt_num(p.y, y_unit.as_deref(), false),
                        label: Some(y_name.clone()),
                        color: None,
                        indented: *multi,
                    },
                ];
                let (left, right) = if p.x_px < width / 2.0 {
                    (Some((p.x_px + 12.0) as f32), None)
                } else {
                    (None, Some((width - p.x_px + 12.0).max(0.0) as f32))
                };
                let (top, bottom) = if p.y_px < *plot_top + SCATTER_H / 2.0 {
                    (Some((p.y_px + 8.0) as f32), None)
                } else {
                    (None, Some((height - p.y_px + 8.0).max(0.0) as f32))
                };
                Some(ChartTooltip { header, rows, left, right, top, bottom })
            }
            ChartHitModel::Range { row_h, left, plot_h, narrow, rows: rrows, unit, mark_name } => {
                let r = rrows.get(at)?;
                let mut tip_rows = vec![TooltipRow {
                    value: format!(
                        "{} \u{2013} {}",
                        fmt_num(r.low, unit.as_deref(), false),
                        fmt_num(r.high, unit.as_deref(), false)
                    ),
                    label: None,
                    color: None,
                    indented: false,
                }];
                if let Some(m) = r.mark {
                    tip_rows.push(TooltipRow {
                        value: fmt_num(m, unit.as_deref(), false),
                        label: Some(mark_name.clone()),
                        color: None,
                        indented: false,
                    });
                }
                let mid = at as f64 * *row_h + if *narrow { 27.0 } else { *row_h / 2.0 };
                let (top, bottom) = if mid < *plot_h / 2.0 || rrows.len() < 4 {
                    (Some(((at + 1) as f64 * *row_h) as f32), None)
                } else {
                    (None, Some((height - at as f64 * *row_h + 4.0).max(0.0) as f32))
                };
                Some(ChartTooltip {
                    header: Some(r.label.clone()),
                    rows: tip_rows,
                    left: Some(*left as f32),
                    right: None,
                    top,
                    bottom,
                })
            }
            ChartHitModel::Timeline { plot_h, named, events } => {
                let e = events.get(at)?;
                let rows = vec![TooltipRow {
                    value: e.label.clone(),
                    label: (*named && !e.lane.is_empty()).then(|| e.lane.clone()),
                    color: None,
                    indented: false,
                }];
                let anchor_x = if e.span { e.x0 } else { (e.x0 + e.x1) / 2.0 };
                let (left, right) = if anchor_x < width / 2.0 {
                    (Some((anchor_x + 12.0) as f32), None)
                } else {
                    (None, Some((width - anchor_x + 12.0).max(0.0) as f32))
                };
                let (top, bottom) = if e.row_y < *plot_h / 2.0 {
                    (Some((e.row_y + TRACK / 2.0) as f32), None)
                } else {
                    (None, Some((height - e.row_y + TRACK / 2.0).max(0.0) as f32))
                };
                Some(ChartTooltip { header: Some(e.when_text.clone()), rows, left, right, top, bottom })
            }
            ChartHitModel::Calendar { start_ms, pitch, cell, days, unit, .. } => {
                let d = days.get(at)?;
                let k = (d.ms - *start_ms).div_euclid(DAY_MS);
                let px_x = CAL_LEFT + (k / 7) as f64 * *pitch;
                let px_y = CAL_TOP + (k % 7) as f64 * *pitch;
                let (left, right) = if px_x < width / 2.0 {
                    (Some((px_x + *cell + 8.0) as f32), None)
                } else {
                    (None, Some((width - px_x + 8.0).max(0.0) as f32))
                };
                let (top, bottom) = if px_y < height / 2.0 {
                    (Some(px_y as f32), None)
                } else {
                    (None, Some((height - px_y - *cell).max(0.0) as f32))
                };
                Some(ChartTooltip {
                    header: Some(date_text(&d.date)),
                    rows: vec![TooltipRow {
                        value: fmt_num(d.value, unit.as_deref(), false),
                        label: None,
                        color: None,
                        indented: false,
                    }],
                    left,
                    right,
                    top,
                    bottom,
                })
            }
            ChartHitModel::Treemap { items, tiles, total, unit } => {
                let it = items.get(at)?;
                let tile = tiles.iter().find(|tl| tl.index == at)?;
                let share =
                    if *total > 0.0 { fmt_num((100.0 * it.value) / *total, Some("%"), false) } else { String::new() };
                let left = tile.x.min((width - 160.0).max(0.0)).max(0.0) as f32;
                let (top, bottom) = if tile.y + tile.h + 4.0 < TREE_H - 40.0 {
                    (Some((tile.y + tile.h + 4.0) as f32), None)
                } else {
                    (None, Some((TREE_H - tile.y + 4.0).max(0.0) as f32))
                };
                Some(ChartTooltip {
                    header: Some(it.label.clone()),
                    rows: vec![TooltipRow {
                        value: fmt_num(it.value, unit.as_deref(), false),
                        label: (!share.is_empty()).then_some(share),
                        color: None,
                        indented: false,
                    }],
                    left: Some(left),
                    right: None,
                    top,
                    bottom,
                })
            }
        }
    }
}

/// Interactive wrapper element that measures actual plot width (ResizeObserver parity) and handles hover/tap/arrow keys.
struct InteractiveChartPlot {
    key: String,
    rendered_width: f64,
    in_modal: bool,
    hit: Arc<ChartHitModel>,
    focus: FocusHandle,
    child: AnyElement,
}

impl IntoElement for InteractiveChartPlot {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for InteractiveChartPlot {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(SharedString::from(format!("chart-plot-{}", self.key))))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui::Style::default();
        if !self.in_modal {
            style.size.width = gpui::relative(1.0).into();
        }
        let child_id = self.child.request_layout(window, cx);
        (window.request_layout(style, [child_id], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _req: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.child.prepaint(window, cx);
        if !self.in_modal {
            let measured = f32::from(bounds.size.width) as f64;
            if measured >= 180.0 {
                let target = measured.clamp(220.0, 560.0);
                if (target - self.rendered_width).abs() > 4.0 {
                    update_chart_ui(&self.key, |st| {
                        st.measured_width = Some(target);
                    });
                    cx.notify(window.current_view());
                }
            }
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _req: &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        window.set_cursor_style(CursorStyle::PointingHand, hitbox);

        let current_view = window.current_view();

        // Pointer hover inspection + clear on mouse exit.
        let key_move = self.key.clone();
        let hit_move = self.hit.clone();
        let hitbox_move = hitbox.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if hitbox_move.is_hovered(window) {
                let rel_x = f32::from(event.position.x - bounds.origin.x) as f64;
                let rel_y = f32::from(event.position.y - bounds.origin.y) as f64;
                let picked = hit_move.pick(rel_x, rel_y);
                let mut changed = false;
                update_chart_ui(&key_move, |st| {
                    if st.active_idx != picked || st.keyboard_locked {
                        st.active_idx = picked;
                        st.keyboard_locked = false;
                        changed = true;
                    }
                });
                if changed {
                    cx.notify(current_view);
                }
            } else {
                let mut cleared = false;
                update_chart_ui(&key_move, |st| {
                    if st.active_idx.is_some() && !st.keyboard_locked {
                        st.active_idx = None;
                        cleared = true;
                    }
                });
                if cleared {
                    cx.notify(current_view);
                }
            }
        });

        // Click/tap inspection focuses this chart so arrow keys step through marks.
        let key_down = self.key.clone();
        let hit_down = self.hit.clone();
        let hitbox_down = hitbox.clone();
        let focus_down = self.focus.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            if hitbox_down.is_hovered(window) {
                window.focus(&focus_down, cx);
                let rel_x = f32::from(event.position.x - bounds.origin.x) as f64;
                let rel_y = f32::from(event.position.y - bounds.origin.y) as f64;
                let picked = hit_down.pick(rel_x, rel_y);
                update_chart_ui(&key_down, |st| {
                    st.active_idx = picked;
                    st.keyboard_locked = true;
                });
                cx.notify(current_view);
            } else {
                let mut cleared = false;
                update_chart_ui(&key_down, |st| {
                    if st.active_idx.is_some() {
                        st.active_idx = None;
                        st.keyboard_locked = false;
                        cleared = true;
                    }
                });
                if cleared {
                    cx.notify(current_view);
                }
            }
        });

        // Keyboard arrow navigation while this chart is focused or actively hovered.
        let is_focused = self.focus.is_focused(window);
        let is_active = chart_ui_snapshot(&self.key).active_idx.is_some();
        if is_focused || is_active {
            let key_kb = self.key.clone();
            let n = self.hit.datum_count();
            let vert = self.hit.is_vertical_nav();
            window.on_key_event(move |event: &KeyDownEvent, phase, _window, cx| {
                if phase != DispatchPhase::Capture || n == 0 {
                    return;
                }
                let k = event.keystroke.key.as_str();
                if k == "escape" {
                    let mut cleared = false;
                    update_chart_ui(&key_kb, |st| {
                        if st.active_idx.is_some() {
                            st.active_idx = None;
                            st.keyboard_locked = false;
                            cleared = true;
                        }
                    });
                    if cleared {
                        cx.notify(current_view);
                        cx.stop_propagation();
                    }
                    return;
                }
                let step = if vert {
                    match k {
                        "up" | "left" => -1isize,
                        "down" | "right" => 1isize,
                        _ => return,
                    }
                } else {
                    match k {
                        "left" => -1isize,
                        "right" => 1isize,
                        _ => return,
                    }
                };
                update_chart_ui(&key_kb, |st| {
                    let next = match st.active_idx {
                        None => {
                            if step > 0 {
                                0
                            } else {
                                n - 1
                            }
                        }
                        Some(cur) => (cur as isize + step).clamp(0, (n - 1) as isize) as usize,
                    };
                    st.active_idx = Some(next);
                    st.keyboard_locked = true;
                });
                cx.notify(current_view);
                cx.stop_propagation();
            });
        }
    }
}

fn render_chart_tip_overlay(tip: ChartTooltip, t: &SeimeiTheme) -> Div {
    let mut box_el = div()
        .absolute()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(M3Shape::MD))
        .bg(t.container_highest)
        .text_color(t.text)
        .text_size(px(12.0))
        .shadow_md()
        .flex()
        .flex_col()
        .gap(px(2.0));
    if let Some(l) = tip.left {
        box_el = box_el.left(px(l));
    }
    if let Some(r) = tip.right {
        box_el = box_el.right(px(r));
    }
    if let Some(tp) = tip.top {
        box_el = box_el.top(px(tp));
    }
    if let Some(bt) = tip.bottom {
        box_el = box_el.bottom(px(bt));
    }
    if let Some(hdr) = tip.header {
        box_el = box_el.child(div().text_color(t.text_3).whitespace_nowrap().child(hdr));
    }
    for row in tip.rows {
        let mut r = div().flex().items_center().gap(px(6.0)).whitespace_nowrap();
        if row.indented {
            r = r.pl(px(18.0));
        }
        if let Some(col) = row.color {
            r = r.child(div().w(px(12.0)).h(px(2.0)).rounded(px(1.0)).bg(col).flex_none());
        }
        r = r.child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(row.value));
        if let Some(lbl) = row.label {
            r = r.child(div().text_color(t.text_3).child(lbl));
        }
        box_el = box_el.child(r);
    }
    box_el
}

fn cached_parse_chart(src: &str) -> Result<Arc<ChartSpec>, String> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut h);
    let key = (h.finish(), src.len());
    let cache = CHART_SPEC_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&key)
    {
        return hit.clone();
    }
    let parsed = parse_chart(src).map(Arc::new);
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 64 {
            guard.clear();
        }
        guard.insert(key, parsed.clone());
    }
    parsed
}

/// Renders a ```chart markdown block: valid spec draws the chart, invalid spec shows code + problem note.
pub fn render_chart_block(
    src: &str,
    key: &str,
    width: f64,
    in_modal: bool,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> AnyElement {
    match cached_parse_chart(src) {
        Ok(spec) => render_chart_card(&spec, src, key, width, in_modal, t, cx).into_any_element(),
        Err(problem) => div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("chart-bad-{key}"))))
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(M3Shape::LG))
                    .bg(t.surface_lowest)
                    .overflow_x_scroll()
                    .child(
                        div()
                            .min_w_full()
                            .whitespace_nowrap()
                            .font(mono_font())
                            .text_size(px(13.0))
                            .line_height(px(21.0))
                            .text_color(t.text_2)
                            .child(src.to_string()),
                    ),
            )
            .child(div().text_size(px(13.0)).text_color(t.text_3).child(format!("This chart didn't draw: {problem}.")))
            .into_any_element(),
    }
}

fn render_chart_card(
    spec: &ChartSpec,
    src: &str,
    key: &str,
    width: f64,
    in_modal: bool,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let is_table_chart = matches!(spec.kind, ChartKind::Matrix { .. } | ChartKind::Compare { .. });
    let ui_state = chart_ui_snapshot(key);
    let eff_width =
        if in_modal || is_table_chart { width } else { ui_state.measured_width.unwrap_or(width).clamp(220.0, 560.0) };

    let mut card = div()
        .when(in_modal, |d| d.min_w_full().w(px(width as f32)))
        .when(!in_modal && !is_table_chart, |d| d.w_full().max_w(px(560.0)))
        .when(!in_modal && is_table_chart, |d| d.w_full())
        .flex()
        .flex_col()
        .gap(px(8.0));

    // Inline header (hidden inside fullscreen modal where `.tbl-head` renders the title + Copy button).
    if !in_modal {
        let title = spec.title.clone();
        let src_open = src.to_string();
        let spec_copy = spec.clone();
        let theme_copy = t.clone();
        let flash_key = format!("chart-cp-{key}");
        let flash_key_click = flash_key.clone();

        let tools = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .flex_none()
            .child(
                card_tool_btn(
                    ElementId::Name(SharedString::from(format!("chart-cp-{key}"))),
                    Icon::Copy,
                    "Copy chart",
                    Some(&flash_key),
                    t,
                )
                .on_click(cx.listener(move |_app, _, _, cx| {
                    cx.stop_propagation();
                    // Build export SVG lazily only when Copy is clicked (P3-D04).
                    let export_svg = build_export_svg(&spec_copy, eff_width.max(520.0), &theme_copy);
                    let (label, ok) = copy_svg_as_png_2x_outcome(&export_svg, spec_copy.title.as_deref());
                    trigger_tool_flash(flash_key_click.clone(), label, ok, cx);
                })),
            )
            .child(
                card_tool_btn(
                    ElementId::Name(SharedString::from(format!("chart-exp-{key}"))),
                    Icon::Expand,
                    "Expand chart",
                    None,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.state.sheet = Some(ActiveSheet::ChartOverlay { src: src_open.clone(), zoom_pct: 100 });
                    cx.notify();
                })),
            );

        let head = div()
            .w_full()
            .min_h(px(28.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .truncate()
                    .child(title.unwrap_or_default()),
            )
            .child(tools);
        card = card.child(head);
    }

    // Legend row matching web/style.css: gap 4px 16px, key 12x2, swatch 8x8, point 8x8.
    let legend = chart_legend(spec, t);
    if !legend.is_empty() {
        let mut lg = div().flex().flex_wrap().items_center().gap_x(px(16.0)).gap_y(px(4.0));
        for (name, color, shape) in legend {
            let mark = match shape {
                LegendShape::Key => div().w(px(12.0)).h(px(2.0)).rounded(px(1.0)).bg(color),
                LegendShape::Point => div().size(px(8.0)).rounded_full().bg(color),
                LegendShape::Swatch => div().size(px(8.0)).rounded(px(2.0)).bg(color),
            };
            lg = lg.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(mark)
                    .child(div().text_size(px(12.0)).text_color(t.text_2).child(name)),
            );
        }
        card = card.child(lg);
    }

    match &spec.kind {
        ChartKind::Meter { rows } => {
            card = card.child(render_meter_body(rows, spec.unit.as_deref(), t));
        }
        ChartKind::Matrix { rows, columns, values } => {
            card = card.child(render_matrix_body(rows, columns, values, key, t));
        }
        ChartKind::Compare { columns, rows } => {
            card = card.child(render_compare_body(columns, rows, key, t));
        }
        _ => {
            let plot_w = eff_width.max(220.0);
            let active_idx = ui_state.active_idx;
            let mut pk = std::collections::hash_map::DefaultHasher::new();
            src.hash(&mut pk);
            (plot_w.round() as u32).hash(&mut pk);
            active_idx.hash(&mut pk);
            t.is_dark.hash(&mut pk);
            t.primary.hue.into_inner().to_bits().hash(&mut pk);
            t.surface.lightness.to_bits().hash(&mut pk);
            let plot_key = pk.finish();

            let cached = PLOT_CACHE
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .ok()
                .and_then(|g| g.get(&plot_key).cloned());
            let built = cached.or_else(|| {
                let (svg, plot_h, hit_model) = build_plot_svg_with_hit(spec, plot_w, active_idx, t.surface, t);
                let (image, w, h) = rasterize_svg(&svg, 2.0)?;
                let entry = CachedPlot { image, w, h, plot_h, hit: Arc::new(hit_model) };
                if let Ok(mut g) = PLOT_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
                    if g.len() >= PLOT_CACHE_CAP {
                        let evicted: Vec<Arc<RenderImage>> = g.drain().map(|(_, p)| p.image).collect();
                        crate::memory::queue_drop_render_images(evicted);
                    }
                    g.insert(plot_key, entry.clone());
                }
                Some(entry)
            });

            if let Some(CachedPlot { image: render_img, w, h, plot_h, hit: hit_model }) = built {
                let focus = ui_state.focus.unwrap_or_else(|| {
                    let fh = cx.focus_handle();
                    update_chart_ui(key, |st| {
                        st.focus = Some(fh.clone());
                    });
                    fh
                });

                let mut plot_box = div().relative().child(img(render_img).w(px(w)).h(px(h)));
                if !in_modal {
                    plot_box = plot_box.w_full();
                }
                if let Some(at) = active_idx
                    && let Some(tip) = hit_model.build_tooltip(at, plot_w, plot_h, t)
                {
                    plot_box = plot_box.child(render_chart_tip_overlay(tip, t));
                }

                card = card.child(InteractiveChartPlot {
                    key: key.to_string(),
                    rendered_width: plot_w,
                    in_modal,
                    hit: hit_model,
                    focus,
                    child: plot_box.into_any_element(),
                });
            }
        }
    }

    card
}

fn zoom_pill(id: &'static str, label: impl Into<SharedString>, filled: bool, t: &SeimeiTheme) -> Stateful<Div> {
    let mut el = div()
        .id(id)
        .min_w(px(if filled { 28.0 } else { 44.0 }))
        .h(px(28.0))
        .px(px(6.0))
        .rounded(px(M3Shape::SM))
        .text_color(t.text_2)
        .text_size(px(if filled { 14.0 } else { 12.0 }))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer();
    el = if filled {
        el.bg(t.container_high).hover(|s| s.bg(t.container_highest).text_color(t.text))
    } else {
        el.hover(|s| s.bg(t.container_high).text_color(t.text))
    };
    el.child(label.into())
}

/// Fullscreen zoomable chart modal (`50%..300%`) with fixed title + Copy header and bidirectional scroll.
pub fn render_chart_overlay(src: &str, zoom_pct: u32, t: &SeimeiTheme, cx: &mut Context<SeimeiApp>) -> Div {
    let pct = zoom_pct.clamp(50, 300);
    let width = 760.0 * (pct as f64 / 100.0);
    let parsed_spec = parse_chart(src).ok();
    let modal_title = parsed_spec
        .as_ref()
        .and_then(|s| s.title.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Chart".to_string());

    let src_minus = src.to_string();
    let src_reset = src.to_string();
    let src_plus = src.to_string();
    let spec_copy = parsed_spec.clone();
    let theme_copy = t.clone();
    let flash_key = "modal-chart-cp".to_string();
    let flash_key_click = flash_key.clone();

    let zoom_lbl = zoom_pill("zoom-rst", format!("{pct}%"), false, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet = Some(ActiveSheet::ChartOverlay { src: src_reset.clone(), zoom_pct: 100 });
        cx.notify();
    }));
    let zoom_out = zoom_pill("zoom-out", "-", true, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet =
            Some(ActiveSheet::ChartOverlay { src: src_minus.clone(), zoom_pct: pct.saturating_sub(25).max(50) });
        cx.notify();
    }));
    let zoom_in = zoom_pill("zoom-in", "+", true, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet = Some(ActiveSheet::ChartOverlay { src: src_plus.clone(), zoom_pct: (pct + 25).min(300) });
        cx.notify();
    }));

    let copy_btn = card_tool_btn("modal-chart-cp-btn", Icon::Copy, "Copy chart", Some(&flash_key), t).on_click(
        cx.listener(move |_app, _, _, cx| {
            if let Some(ref sp) = spec_copy {
                let svg = build_export_svg(sp, 760.0, &theme_copy);
                let (label, ok) = copy_svg_as_png_2x_outcome(&svg, sp.title.as_deref());
                trigger_tool_flash(flash_key_click.clone(), label, ok, cx);
            } else {
                trigger_tool_flash(flash_key_click.clone(), "Failed", false, cx);
            }
        }),
    );

    let close_btn =
        card_tool_btn("zoom-close", Icon::Close, "Close", None, t).on_click(cx.listener(|app, _, _, cx| {
            app.state.sheet = None;
            cx.notify();
        }));

    let header = div()
        .w_full()
        .pb(px(10.0))
        .border_b_1()
        .border_color(t.container_highest)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .truncate()
                .child(modal_title),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(zoom_out)
                .child(zoom_lbl)
                .child(zoom_in)
                .child(copy_btn)
                .child(close_btn),
        );

    let chart_content = match parsed_spec.as_ref() {
        Some(sp) => render_chart_card(sp, src, "modal-chart", width, true, t, cx).into_any_element(),
        None => render_chart_block(src, "modal-chart", width, true, t, cx),
    };

    let body = div().w_full().flex().flex_col().gap(px(12.0)).child(header).child(
        div().id("chart-modal-scroll").w_full().max_h(px(640.0)).overflow_scroll().p(px(4.0)).child(chart_content),
    );

    modal_sheet(
        "chart-modal-scrim",
        1040.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.sheet = None;
            cx.notify();
        }),
        body.into_any_element(),
    )
}

/// Renders a fullscreen zoomable GFM Markdown table overlay (`50%..300%`) preserving structured Inline formatting.
pub fn render_table_overlay(
    headers: &Arc<[String]>,
    rows: &Arc<[Vec<String>]>,
    zoom_pct: u32,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let pct = zoom_pct.clamp(50, 300);
    let scale = pct as f32 / 100.0;
    let font_sz = 14.0 * scale;
    let line_h = 20.0 * scale;
    let pad_x = 12.0 * scale;
    let pad_y = 8.0 * scale;

    let rich = lookup_rich_table(headers, rows);
    let h_m = headers.clone();
    let r_m = rows.clone();
    let h_r = headers.clone();
    let r_r = rows.clone();
    let h_p = headers.clone();
    let r_p = rows.clone();
    let h_cp = headers.clone();
    let r_cp = rows.clone();
    let rich_cp = rich.clone();
    let theme_cp = t.clone();
    let flash_key = "modal-tbl-cp".to_string();
    let flash_key_click = flash_key.clone();

    let zoom_out = zoom_pill("tbl-zm-out", "-", true, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet = Some(ActiveSheet::TableOverlay {
            headers: h_m.clone(),
            rows: r_m.clone(),
            zoom_pct: pct.saturating_sub(25).max(50),
        });
        cx.notify();
    }));
    let zoom_lbl = zoom_pill("tbl-zm-rst", format!("{pct}%"), false, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet = Some(ActiveSheet::TableOverlay { headers: h_r.clone(), rows: r_r.clone(), zoom_pct: 100 });
        cx.notify();
    }));
    let zoom_in = zoom_pill("tbl-zm-in", "+", true, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet =
            Some(ActiveSheet::TableOverlay { headers: h_p.clone(), rows: r_p.clone(), zoom_pct: (pct + 25).min(300) });
        cx.notify();
    }));

    let copy_btn = card_tool_btn("tbl-cp-png", Icon::Copy, "Copy table", Some(&flash_key), t).on_click(cx.listener(
        move |_app, _, _, cx| {
            let svg = match &rich_cp {
                Some(r) => build_rich_table_svg(&r.headers, &r.rows, &theme_cp),
                None => build_plain_table_svg(&h_cp, &r_cp, &theme_cp),
            };
            let (label, ok) = copy_svg_as_png_2x_outcome(&svg, Some("table"));
            trigger_tool_flash(flash_key_click.clone(), label, ok, cx);
        },
    ));

    let close_btn =
        card_tool_btn("tbl-zm-close", Icon::Close, "Close", None, t).on_click(cx.listener(|app, _, _, cx| {
            app.state.sheet = None;
            cx.notify();
        }));

    let header = div()
        .w_full()
        .pb(px(10.0))
        .border_b_1()
        .border_color(t.container_highest)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child("Table"),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(zoom_out)
                .child(zoom_lbl)
                .child(zoom_in)
                .child(copy_btn)
                .child(close_btn),
        );

    let cols = headers.len().max(1);
    let col_widths = natural_table_column_widths(headers, rows, scale);
    let total_table_w: f32 = col_widths.iter().sum();

    let mut tbl = div()
        .min_w_full()
        .w(px(total_table_w))
        .rounded(px(M3Shape::LG))
        .bg(t.container_high)
        .overflow_hidden()
        .flex()
        .flex_col();

    let mut hr = div().w_full().flex();
    for (ci, &cell_w) in col_widths.iter().enumerate().take(cols) {
        let cell_el = if let Some(ref rd) = rich
            && let Some(cell_inlines) = rd.headers.get(ci)
        {
            render_styled_segment(
                cell_inlines,
                &format!("tbl-mod-th{ci}"),
                font_sz,
                line_h,
                FontWeight::SEMIBOLD,
                t.text_2,
                t,
                cx,
            )
            .whitespace_nowrap()
        } else {
            div()
                .text_size(px(font_sz))
                .line_height(px(line_h))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_2)
                .whitespace_nowrap()
                .child(headers.get(ci).cloned().unwrap_or_default())
        };
        hr = hr.child(div().flex_1().min_w(px(cell_w)).px(px(pad_x)).py(px(pad_y)).child(cell_el));
    }
    tbl = tbl.child(hr);

    for (ri, row) in rows.iter().enumerate() {
        let mut r = div().w_full().border_t_1().border_color(t.container_highest).flex();
        for (ci, &cell_w) in col_widths.iter().enumerate().take(cols) {
            let cell_el = if let Some(ref rd) = rich
                && let Some(cell_inlines) = rd.rows.get(ri).and_then(|rr| rr.get(ci))
            {
                render_styled_segment(
                    cell_inlines,
                    &format!("tbl-mod-r{ri}c{ci}"),
                    font_sz,
                    line_h,
                    FontWeight::NORMAL,
                    t.text,
                    t,
                    cx,
                )
            } else {
                div()
                    .text_size(px(font_sz))
                    .line_height(px(line_h))
                    .text_color(t.text)
                    .child(row.get(ci).cloned().unwrap_or_default())
            };
            r = r.child(div().flex_1().min_w(px(cell_w)).px(px(pad_x)).py(px(pad_y)).child(cell_el));
        }
        tbl = tbl.child(r);
    }

    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header)
        .child(div().id("tbl-modal-scroll").w_full().max_h(px(620.0)).overflow_scroll().child(tbl));

    modal_sheet(
        "tbl-modal-scrim",
        1040.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.sheet = None;
            cx.notify();
        }),
        body.into_any_element(),
    )
}

/// Computes natural minimum column widths for GFM Markdown tables (headers stay unwrapped; body wraps up to 340px).
pub fn natural_table_column_widths(headers: &[String], rows: &[Vec<String>], scale: f32) -> Vec<f32> {
    let cols = headers.len().max(1);
    let min_cell = 64.0 * scale;
    let max_cell = (MAX_TABLE_COL_W as f32) * scale;
    let pad = 24.0 * scale;
    let mut widths = vec![min_cell; cols];
    for (ci, h) in headers.iter().enumerate() {
        let hw = (h.chars().count() as f32 * 8.4 * scale + pad).clamp(min_cell, max_cell);
        widths[ci] = widths[ci].max(hw);
    }
    for row in rows {
        for (ci, cell) in row.iter().enumerate().take(cols) {
            let cw = (cell.chars().count() as f32 * 7.8 * scale + pad).clamp(min_cell, max_cell);
            widths[ci] = widths[ci].max(cw);
        }
    }
    widths
}

fn plain_cell_inlines(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for item in inlines {
        match item {
            Inline::Text(s) | Inline::Code(s) => out.push_str(s),
            Inline::Strong(v) | Inline::Em(v) | Inline::Strike(v) => out.push_str(&plain_cell_inlines(v)),
            Inline::Link { label, .. } => out.push_str(&plain_cell_inlines(label)),
            Inline::FileLink { label, .. } => out.push_str(label),
            Inline::LocalImage { alt, .. } => out.push_str(alt),
            Inline::Math(tex) => out.push_str(&format_latex(tex)),
        }
    }
    out
}

fn inlines_contain_code(inlines: &[Inline]) -> bool {
    inlines.iter().any(|item| match item {
        Inline::Code(_) | Inline::FileLink { .. } => true,
        Inline::Strong(v) | Inline::Em(v) | Inline::Strike(v) => inlines_contain_code(v),
        Inline::Link { label, .. } => inlines_contain_code(label),
        _ => false,
    })
}

/// Builds a wrapped 2x-PNG-ready SVG for a structured Markdown table, preserving monospace `<code>` cells up to 340px.
pub fn build_rich_table_svg(headers: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>], t: &SeimeiTheme) -> String {
    let cols = headers.len().max(1);
    let hdr_cells: Vec<(String, bool)> =
        headers.iter().map(|h| (plain_cell_inlines(h), inlines_contain_code(h))).collect();
    let row_cells: Vec<Vec<(String, bool)>> = rows
        .iter()
        .map(|r| {
            (0..cols)
                .map(|ci| {
                    r.get(ci)
                        .map(|c| (plain_cell_inlines(c), inlines_contain_code(c)))
                        .unwrap_or_else(|| (String::new(), false))
                })
                .collect()
        })
        .collect();
    build_wrapped_table_svg(&hdr_cells, &row_cells, t)
}

/// Builds a wrapped 2x-PNG-ready SVG for a plain-text GFM table (up to 340px column width).
pub fn build_plain_table_svg(headers: &[String], rows: &[Vec<String>], t: &SeimeiTheme) -> String {
    let cols = headers.len().max(1);
    let hdr_cells: Vec<(String, bool)> = headers.iter().map(|h| (h.clone(), false)).collect();
    let row_cells: Vec<Vec<(String, bool)>> =
        rows.iter().map(|r| (0..cols).map(|ci| (r.get(ci).cloned().unwrap_or_default(), false)).collect()).collect();
    build_wrapped_table_svg(&hdr_cells, &row_cells, t)
}

fn build_wrapped_table_svg(headers: &[(String, bool)], rows: &[Vec<(String, bool)>], t: &SeimeiTheme) -> String {
    let cols = headers.len().max(1);
    let cell_pad_x = 12.0;
    let cell_pad_y = 8.0;
    let line_h = 20.0;

    let mut col_w = vec![52.0_f64; cols];
    for (ci, (txt, is_mono)) in headers.iter().enumerate() {
        let cw = if *is_mono { 8.4 } else { 8.0 };
        col_w[ci] = col_w[ci].max((txt.chars().count() as f64 * cw + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
    }
    for row in rows {
        for (ci, (txt, is_mono)) in row.iter().enumerate().take(cols) {
            let cw = if *is_mono { 8.2 } else { 7.6 };
            col_w[ci] = col_w[ci].max((txt.chars().count() as f64 * cw + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
        }
    }

    let laid_head: Vec<(Vec<String>, bool)> = headers
        .iter()
        .enumerate()
        .map(|(ci, (txt, is_mono))| {
            let cw = if *is_mono { 8.4 } else { 8.0 };
            let avail = (col_w[ci] - cell_pad_x * 2.0).max(24.0);
            (wrap_svg_lines(txt, avail, cw), *is_mono)
        })
        .collect();
    let head_lines = laid_head.iter().map(|(l, _)| l.len()).max().unwrap_or(1);
    let head_h = head_lines as f64 * line_h + cell_pad_y * 2.0;

    type WrappedCell = (Vec<String>, bool);
    let mut laid_rows: Vec<(f64, Vec<WrappedCell>)> = Vec::with_capacity(rows.len());
    for row in rows {
        let mut max_l = 1usize;
        let mut cells = Vec::with_capacity(cols);
        for (ci, cw_px) in col_w.iter().enumerate() {
            let (txt, is_mono) = row.get(ci).map(|(s, m)| (s.as_str(), *m)).unwrap_or(("", false));
            let cw = if is_mono { 8.2 } else { 7.6 };
            let avail = (*cw_px - cell_pad_x * 2.0).max(24.0);
            let lines = wrap_svg_lines(txt, avail, cw);
            max_l = max_l.max(lines.len());
            cells.push((lines, is_mono));
        }
        laid_rows.push((max_l as f64 * line_h + cell_pad_y * 2.0, cells));
    }

    let total_w: f64 = col_w.iter().sum();
    let total_h: f64 = head_h + laid_rows.iter().map(|(h, _)| *h).sum::<f64>();

    let bg = hsla_hex(t.container);
    let border = hsla_hex(t.container_highest);
    let text = hsla_hex(t.text);
    let text2 = hsla_hex(t.text_2);

    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.0}" height="{total_h:.0}" viewBox="0 0 {total_w:.0} {total_h:.0}">"#,
    );
    let _ = write!(s, r#"<rect x="0" y="0" width="{total_w:.1}" height="{total_h:.1}" rx="16" fill="{bg}"/>"#);

    let mut x = 0.0;
    for (ci, (lines, is_mono)) in laid_head.iter().enumerate() {
        let fam = if *is_mono { "Roboto Mono, monospace" } else { "Google Sans Flex, sans-serif" };
        for (li, ln) in lines.iter().enumerate() {
            let _ = write!(
                s,
                r#"<text x="{:.1}" y="{:.1}" fill="{text2}" font-family="{fam}" font-size="14" font-weight="600">{}</text>"#,
                x + cell_pad_x,
                cell_pad_y + 14.0 + li as f64 * line_h,
                esc_xml(ln)
            );
        }
        x += col_w[ci];
    }

    let mut y = head_h;
    for (row_h, cells) in &laid_rows {
        let _ =
            write!(s, r#"<line x1="0" x2="{total_w:.1}" y1="{y:.1}" y2="{y:.1}" stroke="{border}" stroke-width="1"/>"#);
        let mut rx = 0.0;
        for (ci, (lines, is_mono)) in cells.iter().enumerate() {
            let fam = if *is_mono { "Roboto Mono, monospace" } else { "Google Sans Flex, sans-serif" };
            for (li, ln) in lines.iter().enumerate() {
                let _ = write!(
                    s,
                    r#"<text x="{:.1}" y="{:.1}" fill="{text}" font-family="{fam}" font-size="14">{}</text>"#,
                    rx + cell_pad_x,
                    y + cell_pad_y + 14.0 + li as f64 * line_h,
                    esc_xml(ln)
                );
            }
            rx += col_w[ci];
        }
        y += row_h;
    }

    s.push_str("</svg>");
    s
}

#[derive(Clone, Copy)]
enum LegendShape {
    Key,
    Swatch,
    Point,
}

fn chart_legend(spec: &ChartSpec, t: &SeimeiTheme) -> Vec<(String, Hsla, LegendShape)> {
    match &spec.kind {
        ChartKind::Series { is_bar, series, .. } if series.len() > 1 => {
            let sh = if *is_bar { LegendShape::Swatch } else { LegendShape::Key };
            series
                .iter()
                .enumerate()
                .map(|(i, s)| (s.name.clone().unwrap_or_else(|| format!("Series {}", i + 1)), series_color(t, i), sh))
                .collect()
        }
        ChartKind::Scatter { series, .. } if series.len() > 1 => series
            .iter()
            .enumerate()
            .map(|(i, s)| {
                (s.name.clone().unwrap_or_else(|| format!("Series {}", i + 1)), series_color(t, i), LegendShape::Point)
            })
            .collect(),
        ChartKind::Range { mark_name, rows } if rows.iter().any(|r| r.mark.is_some()) => {
            vec![(mark_name.clone().unwrap_or_else(|| "mark".into()), t.text, LegendShape::Point)]
        }
        _ => Vec::new(),
    }
}

// ---------- Native GPUI renderers for Meter, Matrix, Compare ----------

fn render_meter_body(rows: &[MeterRow], unit: Option<&str>, t: &SeimeiTheme) -> Div {
    let mut list = div().w_full().flex().flex_col().gap(px(12.0));
    for r in rows {
        let over = r.value > r.max || r.warn.is_some_and(|w| r.value >= w);
        let pct = ((r.value / r.max) * 100.0).clamp(0.0, 100.0) as f32;
        let fill = if over { t.error } else { t.primary };
        let val_text = format!("{} / {}", fmt_num(r.value, unit, false), fmt_num(r.max, unit, false));
        list = list.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(div().text_size(px(14.0)).text_color(t.text).truncate().child(r.label.clone()))
                        .child(div().text_size(px(14.0)).text_color(t.text_2).whitespace_nowrap().child(val_text)),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(8.0))
                        .rounded(px(4.0))
                        .bg(t.container_high)
                        .overflow_hidden()
                        .child(div().h_full().w(gpui::relative(pct / 100.0)).rounded(px(4.0)).bg(fill)),
                ),
        );
    }
    list
}

fn bare_num(v: f64, unit: Option<&str>) -> String {
    let text = fmt_num(v, unit, false);
    let Some(u) = unit else { return text };
    if let Some(stripped) = text.strip_suffix(&format!(" {u}")) {
        stripped.to_string()
    } else {
        text.replacen(u, "", 1)
    }
}

fn render_matrix_body(
    rows: &[String],
    columns: &[seimei_client::chart::MatrixCol],
    values: &[Vec<Option<f64>>],
    key: &str,
    t: &SeimeiTheme,
) -> Div {
    let ends: Vec<(f64, f64)> = (0..columns.len())
        .map(|ci| {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for r in values {
                if let Some(v) = r[ci] {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            (lo, hi)
        })
        .collect();

    let name_w = rows.iter().map(|r| r.chars().count()).max().unwrap_or(6).clamp(8, 22) as f32 * 8.0 + 24.0;
    let col_ws: Vec<f32> = columns
        .iter()
        .enumerate()
        .map(|(ci, c)| {
            let hdr_len = c.name.chars().count() + c.unit.as_ref().map_or(0, |u| u.chars().count() + 1);
            let max_val = values
                .iter()
                .filter_map(|r| r[ci])
                .map(|v| bare_num(v, c.unit.as_deref()).chars().count())
                .max()
                .unwrap_or(3);
            (hdr_len.max(max_val) as f32 * 8.2 + 24.0).clamp(72.0, 220.0)
        })
        .collect();
    let total_w: f32 = name_w + col_ws.iter().sum::<f32>();

    let mut tbl = div().min_w_full().w(px(total_w)).flex().flex_col();
    let mut head = div().w_full().flex();
    head = head.child(div().w(px(name_w)).flex_none().px(px(12.0)).py(px(8.0)));
    for (ci, c) in columns.iter().enumerate() {
        let mut cell = div()
            .flex_1()
            .min_w(px(col_ws[ci]))
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .items_baseline()
            .gap(px(4.0))
            .whitespace_nowrap()
            .child(
                div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_2).child(c.name.clone()),
            );
        if let Some(u) = &c.unit {
            cell = cell
                .child(div().text_size(px(14.0)).font_weight(FontWeight::NORMAL).text_color(t.text_3).child(u.clone()));
        }
        head = head.child(cell);
    }
    tbl = tbl.child(head);

    for (ri, rname) in rows.iter().enumerate() {
        let mut r_el = div().w_full().border_t_1().border_color(t.container_highest).flex();
        r_el = r_el.child(
            div()
                .w(px(name_w))
                .flex_none()
                .px(px(12.0))
                .py(px(8.0))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_2)
                .child(rname.clone()),
        );
        for (ci, col) in columns.iter().enumerate() {
            let val = values[ri][ci];
            let (lo, hi) = ends[ci];
            let rank = val.and_then(|v| {
                if hi > lo {
                    let frac = (v - lo) / (hi - lo);
                    Some(if col.better_low { 1.0 - frac } else { frac })
                } else {
                    None
                }
            });
            let strong = if t.is_dark { STRONG } else { 34.0 };
            let (bg, fg) = match rank {
                Some(rk) => {
                    let alpha = ((FAINT + (strong - FAINT) * rk) / 100.0) as f32;
                    let eff_bg = crate::theme::mix_hsla(t.chart_1, t.container, alpha);
                    let target = if t.is_dark { gpui::white() } else { gpui::black() };
                    let fg = crate::theme::ensure_contrast(t.text, eff_bg, target, 4.5);
                    (t.chart_1.with_alpha(alpha), fg)
                }
                None => (gpui::transparent_black(), if val.is_none() { t.text_3 } else { t.text }),
            };
            let is_best = rank.is_some_and(|rk| (rk - 1.0).abs() < 1e-9);
            let txt = match val {
                Some(v) => bare_num(v, col.unit.as_deref()),
                None => "\u{2013}".to_string(),
            };
            r_el = r_el.child(
                div()
                    .flex_1()
                    .min_w(px(col_ws[ci]))
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(bg)
                    .text_size(px(14.0))
                    .font_weight(if is_best { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(fg)
                    .child(txt),
            );
        }
        tbl = tbl.child(r_el);
    }

    let scroll_wrap = div()
        .id(ElementId::Name(SharedString::from(format!("matrix-scroll-{key}"))))
        .w_full()
        .rounded(px(M3Shape::LG))
        .bg(t.container)
        .overflow_x_scroll()
        .child(tbl);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(scroll_wrap)
        .child(div().text_size(px(12.0)).text_color(t.text_3).child("A stronger shade is better in each column."))
}

fn render_compare_body(
    columns: &[String],
    rows: &[seimei_client::chart::CompareRow],
    key: &str,
    t: &SeimeiTheme,
) -> Stateful<Div> {
    let name_w = rows.iter().map(|r| r.label.chars().count()).max().unwrap_or(6).clamp(8, 22) as f32 * 8.0 + 24.0;
    let col_ws: Vec<f32> = columns
        .iter()
        .enumerate()
        .map(|(ci, col)| {
            let max_c = rows
                .iter()
                .filter_map(|r| r.values.get(ci).and_then(|v| v.as_deref()))
                .map(|s| s.chars().count())
                .max()
                .unwrap_or(4);
            (col.chars().count().max(max_c) as f32 * 7.8 + 24.0).clamp(90.0, 280.0)
        })
        .collect();
    let total_w: f32 = name_w + col_ws.iter().sum::<f32>();

    let mut tbl = div().min_w_full().w(px(total_w)).flex().flex_col();
    let mut head = div().w_full().flex();
    head = head.child(div().w(px(name_w)).flex_none().px(px(12.0)).py(px(8.0)));
    for (ci, col) in columns.iter().enumerate() {
        head = head.child(
            div()
                .flex_1()
                .min_w(px(col_ws[ci]))
                .px(px(12.0))
                .py(px(8.0))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_2)
                .whitespace_nowrap()
                .child(col.clone()),
        );
    }
    tbl = tbl.child(head);

    for row in rows {
        let known: Vec<&String> = row.values.iter().filter_map(|v| v.as_ref()).collect();
        let same = known.len() > 1 && known.iter().all(|v| *v == known[0]);
        let mut r_el = div().w_full().border_t_1().border_color(t.container_highest).flex();
        r_el = r_el.child(
            div()
                .w(px(name_w))
                .flex_none()
                .px(px(12.0))
                .py(px(8.0))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if same { t.text_3 } else { t.text_2 })
                .child(row.label.clone()),
        );
        for (ci, val) in row.values.iter().enumerate() {
            let is_best = row.best == Some(ci);
            let txt = val.as_deref().unwrap_or("\u{2013}");
            r_el = r_el.child(
                div()
                    .flex_1()
                    .min_w(px(col_ws[ci]))
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(if is_best { t.chart_1.with_alpha(0.22) } else { gpui::transparent_black() })
                    .text_size(px(14.0))
                    .font_weight(if is_best { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(if val.is_none() || same { t.text_3 } else { t.text })
                    .child(txt.to_string()),
            );
        }
        tbl = tbl.child(r_el);
    }

    div()
        .id(ElementId::Name(SharedString::from(format!("compare-scroll-{key}"))))
        .w_full()
        .rounded(px(M3Shape::LG))
        .bg(t.container)
        .overflow_x_scroll()
        .child(tbl)
}

// ---------- SVG generators for all 10 chart types (matching web/chart.js & web/style.css) ----------

fn build_export_svg(spec: &ChartSpec, width: f64, t: &SeimeiTheme) -> String {
    let pad = 16.0;
    let inner_w = (width - pad * 2.0).max(240.0);
    let title_h = if spec.title.is_some() { 24.0 } else { 0.0 };
    let legend = chart_legend(spec, t);
    let legend_h = if !legend.is_empty() { 22.0 } else { 0.0 };
    let (plot_inner, plot_w, plot_h) = match &spec.kind {
        ChartKind::Meter { rows } => {
            let (s, h) = build_meter_svg_inner(rows, spec.unit.as_deref(), inner_w, t);
            (s, inner_w, h)
        }
        ChartKind::Matrix { rows, columns, values } => build_matrix_svg_inner(rows, columns, values, t),
        ChartKind::Compare { columns, rows } => build_compare_svg_inner(columns, rows, t),
        _ => {
            let (s, h, _) = build_plot_svg_inner(spec, inner_w, None, t.surface, t);
            (s, inner_w, h)
        }
    };

    let total_w = (plot_w + pad * 2.0).max(width);
    let total_h = pad + title_h + legend_h + plot_h + pad;
    let bg = hsla_hex(t.surface);
    let border = hsla_hex(t.container_highest);
    let text = hsla_hex(t.text);
    let text2 = hsla_hex(t.text_2);

    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.0}" height="{total_h:.0}" viewBox="0 0 {total_w:.0} {total_h:.0}">"#,
    );
    let _ = write!(
        s,
        r#"<rect x="0.5" y="0.5" width="{:.1}" height="{:.1}" rx="14" fill="{bg}" stroke="{border}"/>"#,
        total_w - 1.0,
        total_h - 1.0
    );
    let mut y = pad;
    if let Some(title) = &spec.title {
        let _ = write!(
            s,
            r#"<text x="{pad:.1}" y="{:.1}" fill="{text}" font-family="Google Sans Flex, sans-serif" font-size="14" font-weight="600">{}</text>"#,
            y + 13.0,
            esc_xml(title)
        );
        y += title_h;
    }
    if !legend.is_empty() {
        let mut lx = pad;
        let cy = y + 8.0;
        for (name, col, sh) in &legend {
            let ch = hsla_hex(*col);
            match sh {
                LegendShape::Key => {
                    let _ = write!(
                        s,
                        r#"<rect x="{lx:.1}" y="{:.1}" width="12" height="2" rx="1" fill="{ch}"/>"#,
                        cy - 1.0
                    );
                    lx += 18.0;
                }
                LegendShape::Point => {
                    let _ = write!(s, r#"<circle cx="{:.1}" cy="{cy:.1}" r="4" fill="{ch}"/>"#, lx + 4.0);
                    lx += 14.0;
                }
                LegendShape::Swatch => {
                    let _ =
                        write!(s, r#"<rect x="{lx:.1}" y="{:.1}" width="8" height="8" rx="2" fill="{ch}"/>"#, cy - 4.0);
                    lx += 14.0;
                }
            }
            let _ = write!(
                s,
                r#"<text x="{lx:.1}" y="{:.1}" fill="{text2}" font-family="Google Sans Flex, sans-serif" font-size="12">{}</text>"#,
                cy + 4.0,
                esc_xml(name)
            );
            lx += name.chars().count() as f64 * 6.8 + 16.0;
        }
        y += legend_h;
    }
    let _ = write!(s, r#"<g transform="translate({pad:.1},{y:.1})">{plot_inner}</g></svg>"#);
    s
}

fn build_plot_svg_with_hit(
    spec: &ChartSpec,
    width: f64,
    active: Option<usize>,
    dot_bg: Hsla,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let (inner, h, hit) = build_plot_svg_inner(spec, width, active, dot_bg, t);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width:.0}" height="{h:.0}" viewBox="0 0 {width:.0} {h:.0}">{inner}</svg>"#,
    );
    (svg, h, hit)
}

fn build_plot_svg_inner(
    spec: &ChartSpec,
    width: f64,
    active: Option<usize>,
    dot_bg: Hsla,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    match &spec.kind {
        ChartKind::Series { is_bar, stacked, horizontal, x, series, refs } => {
            if *is_bar && *horizontal {
                build_hbar_svg(x, series, refs, *stacked, spec.unit.as_deref(), width, active, t)
            } else {
                build_columns_svg(x, series, refs, *is_bar, *stacked, spec.unit.as_deref(), width, active, dot_bg, t)
            }
        }
        ChartKind::Scatter { x_name, y_name, x_unit, y_unit, series } => build_scatter_svg(
            x_name.as_deref(),
            y_name.as_deref(),
            x_unit.as_deref(),
            y_unit.as_deref(),
            series,
            width,
            active,
            dot_bg,
            t,
        ),
        ChartKind::Range { mark_name, rows } => {
            build_range_svg(rows, mark_name.as_deref(), spec.unit.as_deref(), width, active, dot_bg, t)
        }
        ChartKind::Timeline { events } => build_timeline_svg(events, width, active, dot_bg, t),
        ChartKind::Calendar { days } => build_calendar_svg(days, spec.unit.as_deref(), width, active, t),
        ChartKind::Treemap { items } => build_treemap_svg(items, spec.unit.as_deref(), width, active, t),
        _ => (
            String::new(),
            1.0,
            ChartHitModel::Line {
                left: 0.0,
                plot_w: 1.0,
                n: 0,
                x_coords: Vec::new(),
                labels: Vec::new(),
                series_names: Vec::new(),
                series_vals: Vec::new(),
                unit: None,
            },
        ),
    }
}

fn stack_spans(x_len: usize, series: &[SeriesData]) -> Vec<Vec<Option<(f64, f64)>>> {
    (0..x_len)
        .map(|i| {
            let (mut up, mut down) = (0.0, 0.0);
            series
                .iter()
                .map(|se| {
                    let v = se.data[i]?;
                    if v == 0.0 {
                        return None;
                    }
                    let from = if v > 0.0 { up } else { down };
                    if v > 0.0 {
                        up += v;
                    } else {
                        down += v;
                    }
                    Some((from, from + v))
                })
                .collect()
        })
        .collect()
}

fn stack_totals(x_len: usize, series: &[SeriesData]) -> Vec<Option<f64>> {
    (0..x_len)
        .map(|i| {
            let mut sum = 0.0;
            let mut any = false;
            for se in series {
                if let Some(v) = se.data[i] {
                    sum += v;
                    any = true;
                }
            }
            any.then_some(sum)
        })
        .collect()
}

struct Seg {
    si: usize,
    base: f64,
    end: f64,
    outer: bool,
}

fn stack_segments(stack: &[Option<(f64, f64)>], at: impl Fn(f64) -> f64) -> Vec<Seg> {
    let up = (at(1.0) - at(0.0)).signum();
    let (mut last_pos, mut last_neg) = (None, None);
    for (si, sp) in stack.iter().enumerate() {
        if let Some((_, to)) = *sp {
            if to > 0.0 {
                last_pos = Some(si);
            } else {
                last_neg = Some(si);
            }
        }
    }
    let mut out = Vec::new();
    for (si, sp) in stack.iter().enumerate() {
        let Some((from, to)) = *sp else { continue };
        let base = if from == 0.0 { at(0.0) } else { at(from) + (if to > 0.0 { 2.0 } else { -2.0 }) * up };
        let outer = if to > 0.0 { last_pos == Some(si) } else { last_neg == Some(si) };
        let end = at(to);
        if (base - end).abs() >= 1.0 {
            out.push(Seg { si, base, end, outer });
        }
    }
    out
}

fn bar_path(x: f64, w: f64, base: f64, end: f64, radius: f64) -> String {
    let r = radius.min(w / 2.0).min((base - end).abs());
    let e = if end < base { end + r } else { end - r };
    format!(
        "M{x:.1},{base:.1} V{e:.1} Q{x:.1},{end:.1} {:.1},{end:.1} H{:.1} Q{:.1},{end:.1} {:.1},{e:.1} V{base:.1} Z",
        x + r,
        x + w - r,
        x + w,
        x + w
    )
}

fn hbar_path(y: f64, h: f64, base: f64, end: f64, radius: f64) -> String {
    let r = radius.min(h / 2.0).min((base - end).abs());
    let e = if end > base { end - r } else { end + r };
    format!(
        "M{base:.1},{y:.1} H{e:.1} Q{end:.1},{y:.1} {end:.1},{:.1} V{:.1} Q{end:.1},{:.1} {e:.1},{:.1} H{base:.1} Z",
        y + r,
        y + h - r,
        y + h,
        y + h
    )
}

#[allow(clippy::too_many_arguments)]
fn build_columns_svg(
    labels: &[String],
    series: &[SeriesData],
    refs: &[seimei_client::chart::RefLine],
    is_bar: bool,
    stacked_flag: bool,
    unit: Option<&str>,
    width: f64,
    active: Option<usize>,
    dot_bg: Hsla,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let n = labels.len();
    let stacked = is_bar && stacked_flag && series.len() > 1;
    let single = series.len() == 1;
    let spans = if stacked { stack_spans(n, series) } else { Vec::new() };
    let totals = if stacked { Some(stack_totals(n, series)) } else { None };

    let mut all = Vec::new();
    if stacked {
        for st in &spans {
            for sp in st.iter().flatten() {
                all.push(sp.0);
                all.push(sp.1);
            }
        }
    } else {
        for se in series {
            for v in se.data.iter().flatten() {
                all.push(*v);
            }
        }
    }
    for r in refs {
        all.push(r.value);
    }

    let mut lo = all.iter().copied().fold(f64::INFINITY, f64::min);
    let mut hi = all.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if is_bar {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    let ticks = nice_ticks(lo, hi, 4);
    let bottom = ticks[0];
    let top = *ticks.last().unwrap_or(&bottom);
    let tick_text: Vec<String> = ticks.iter().map(|&v| fmt_num(v, unit, true)).collect();
    let left = tick_text.iter().map(|s| s.chars().count()).max().unwrap_or(1) as f64 * CHAR_W + 8.0;

    let end_idx = series[0].data.iter().rposition(|v| v.is_some());
    let end_label =
        if !is_bar && single { end_idx.and_then(|i| series[0].data[i]).map(|v| fmt_num(v, unit, false)) } else { None };
    let right = end_label.as_ref().map(|s| s.chars().count() as f64 * CHAR_W + 12.0).unwrap_or(6.0);
    let plot_w = (width - left - right).max(40.0);

    let denom = if (top - bottom).abs() > 0.0 { top - bottom } else { 1.0 };
    let y = |v: f64| TOP + PLOT_H - ((v - bottom) / denom) * PLOT_H;
    let band = plot_w / n.max(1) as f64;
    let x = |i: usize| {
        if is_bar {
            left + band * (i as f64 + 0.5)
        } else if n == 1 {
            left + plot_w / 2.0
        } else {
            left + (i as f64 * plot_w) / (n - 1) as f64
        }
    };

    let room = ((band - 8.0) / CHAR_W).floor() as isize;
    let every = is_bar && room >= 4;
    let cut = if every { 12.min(room as usize) } else { 12 };
    let max_lbl = labels.iter().map(|l| l.chars().count()).max().unwrap_or(1).min(cut);
    let label_w = max_lbl as f64 * CHAR_W + 10.0;
    let step = if every { 1 } else { (n as f64 / (plot_w / label_w).floor().max(1.0)).ceil().max(1.0) as usize };

    let grid = hsla_hex(t.container_high);
    let base_col = hsla_hex(t.outline);
    let tick_col = hsla_hex(t.text_3);
    let label_col = hsla_hex(t.text_2);
    let surface = hsla_hex(dot_bg);

    let mut s = String::new();
    for (i, &tk) in ticks.iter().enumerate() {
        let yy = y(tk);
        let stroke = if is_bar && tk == 0.0 { &base_col } else { &grid };
        let _ = write!(
            s,
            r#"<line x1="{left:.1}" x2="{:.1}" y1="{yy:.1}" y2="{yy:.1}" stroke="{stroke}" stroke-width="1"/>"#,
            left + plot_w
        );
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end" fill="{tick_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            left - 8.0,
            yy + 3.5,
            esc_xml(&tick_text[i])
        );
    }

    for r in refs {
        let yy = y(r.value);
        let _ = write!(
            s,
            r#"<line x1="{left:.1}" x2="{:.1}" y1="{yy:.1}" y2="{yy:.1}" stroke="{tick_col}" stroke-width="1" stroke-dasharray="4 3"/>"#,
            left + plot_w
        );
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            left + plot_w,
            yy - 5.0,
            esc_xml(&r.label)
        );
    }

    let mut i = 0;
    while i < n {
        let anchor = if is_bar || n == 1 {
            "middle"
        } else if i == 0 {
            "start"
        } else if i == n - 1 {
            "end"
        } else {
            "middle"
        };
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="{anchor}" fill="{tick_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            x(i),
            HEIGHT - 4.0,
            esc_xml(&cut_to(&labels[i], cut))
        );
        i += step;
    }

    let k = if stacked { 1 } else { series.len() };
    let group_w = (band * 0.72).min(24.0 * k as f64 + 2.0 * (k - 1) as f64);
    let bar_w = ((group_w - 2.0 * (k - 1) as f64) / k as f64).clamp(1.0, 24.0);

    if stacked {
        for (idx, stack) in spans.iter().enumerate() {
            let op = if active.is_none_or(|a| a == idx) { "1" } else { "0.45" };
            for sg in stack_segments(stack, y) {
                let c = hsla_hex(series_color(t, sg.si));
                let d = bar_path(x(idx) - bar_w / 2.0, bar_w, sg.base, sg.end, if sg.outer { 4.0 } else { 0.0 });
                let _ = write!(s, r#"<path d="{d}" fill="{c}" opacity="{op}"/>"#);
            }
        }
    } else if is_bar {
        for (si, se) in series.iter().enumerate() {
            let c = hsla_hex(series_color(t, si));
            for (idx, val) in se.data.iter().enumerate() {
                let Some(v) = *val else { continue };
                if v == 0.0 {
                    continue;
                }
                let op = if active.is_none_or(|a| a == idx) { "1" } else { "0.45" };
                let bx = x(idx) - group_w / 2.0
                    + si as f64 * (bar_w + 2.0)
                    + (group_w - k as f64 * bar_w - 2.0 * (k - 1) as f64) / 2.0;
                let d = bar_path(bx, bar_w, y(0.0), y(v), 4.0);
                let _ = write!(s, r#"<path d="{d}" fill="{c}" opacity="{op}"/>"#);
            }
        }
    } else {
        for (si, se) in series.iter().enumerate() {
            let c = hsla_hex(series_color(t, si));
            let mut path = String::new();
            let mut pen = false;
            for (idx, val) in se.data.iter().enumerate() {
                if let Some(v) = *val {
                    let cmd = if pen { 'L' } else { 'M' };
                    let _ = write!(path, "{cmd}{:.1},{:.1}", x(idx), y(v));
                    pen = true;
                } else {
                    pen = false;
                }
            }
            if !path.is_empty() {
                let _ = write!(
                    s,
                    r#"<path d="{path}" fill="none" stroke="{c}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
                );
            }
            for (idx, val) in se.data.iter().enumerate() {
                let Some(v) = *val else { continue };
                let prev_none = idx == 0 || se.data[idx - 1].is_none();
                let next_none = idx + 1 >= n || se.data[idx + 1].is_none();
                if prev_none && next_none {
                    let _ = write!(s, r#"<circle cx="{:.1}" cy="{:.1}" r="2.5" fill="{c}"/>"#, x(idx), y(v));
                }
            }
        }
        if let Some(at) = active
            && at < n
        {
            let cx = x(at);
            let _ = write!(
                s,
                r#"<line x1="{cx:.1}" x2="{cx:.1}" y1="{TOP:.1}" y2="{:.1}" stroke="{base_col}" stroke-width="1"/>"#,
                TOP + PLOT_H
            );
        }
        for (si, se) in series.iter().enumerate() {
            let c = hsla_hex(series_color(t, si));
            let dot_idx = active.filter(|&a| a < n).or_else(|| se.data.iter().rposition(|v| v.is_some()));
            if let Some(idx) = dot_idx
                && let Some(lv) = se.data[idx]
            {
                let _ = write!(
                    s,
                    r#"<circle cx="{:.1}" cy="{:.1}" r="4" fill="{c}" stroke="{surface}" stroke-width="2"/>"#,
                    x(idx),
                    y(lv)
                );
            }
        }
    }

    if let (Some(lbl), Some(idx)) = (end_label, end_idx)
        && let Some(v) = series[0].data[idx]
    {
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            x(idx) + 9.0,
            y(v) + 4.0,
            esc_xml(&lbl)
        );
    }

    let x_coords: Vec<f64> = (0..n).map(x).collect();
    let series_names: Vec<String> = series
        .iter()
        .enumerate()
        .map(|(i, se)| se.name.clone().unwrap_or_else(|| format!("Series {}", i + 1)))
        .collect();
    let series_vals: Vec<Vec<Option<f64>>> = series.iter().map(|se| se.data.clone()).collect();
    let hit = if is_bar {
        ChartHitModel::Bar {
            left,
            band,
            n,
            x_coords,
            labels: labels.to_vec(),
            series_names,
            series_vals,
            stacked_totals: totals,
            unit: unit.map(String::from),
        }
    } else {
        ChartHitModel::Line {
            left,
            plot_w,
            n,
            x_coords,
            labels: labels.to_vec(),
            series_names,
            series_vals,
            unit: unit.map(String::from),
        }
    };

    (s, HEIGHT, hit)
}

#[allow(clippy::too_many_arguments)]
fn build_hbar_svg(
    labels: &[String],
    series: &[SeriesData],
    refs: &[seimei_client::chart::RefLine],
    stacked_flag: bool,
    unit: Option<&str>,
    width: f64,
    active: Option<usize>,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let n = labels.len();
    let stacked = stacked_flag && series.len() > 1;
    let spans = if stacked { stack_spans(n, series) } else { Vec::new() };
    let totals = if stacked { stack_totals(n, series) } else { Vec::new() };

    let k = if stacked { 1 } else { series.len() };
    let thick = if k == 1 { 14.0 } else { 10.0 };
    let row_h = k as f64 * thick + 2.0 * (k - 1) as f64 + ROW_GAP;
    let ref_top = if refs.is_empty() { 0.0 } else { REF_H };
    let height = ref_top + n as f64 * row_h;

    let mut all = vec![0.0];
    if stacked {
        for st in &spans {
            for sp in st.iter().flatten() {
                all.push(sp.0);
                all.push(sp.1);
            }
        }
    } else {
        for se in series {
            for v in se.data.iter().flatten() {
                all.push(*v);
            }
        }
    }
    for r in refs {
        all.push(r.value);
    }
    let lo = all.iter().copied().fold(0.0_f64, f64::min);
    let hi = all.iter().copied().fold(0.0_f64, f64::max);

    let end_w = |neg: bool| -> f64 {
        let mut best = 0.0_f64;
        if stacked {
            for tval in totals.iter().flatten() {
                if (*tval < 0.0) == neg {
                    best = best.max(fmt_num(*tval, unit, false).chars().count() as f64 * CHAR_W + 8.0);
                }
            }
        } else {
            for se in series {
                for v in se.data.iter().flatten() {
                    if (*v < 0.0) == neg {
                        best = best.max(fmt_num(*v, unit, false).chars().count() as f64 * CHAR_W + 8.0);
                    }
                }
            }
        }
        best
    };

    let cut = (((width * 0.4 - 10.0) / CHAR_W).floor() as usize).clamp(4, 18);
    let max_lbl = labels.iter().map(|l| l.chars().count()).max().unwrap_or(1).min(cut);
    let left = max_lbl as f64 * CHAR_W + 10.0;
    let neg_room = if lo < 0.0 { end_w(true) } else { 0.0 };
    let plot_w = (width - left - neg_room - end_w(false)).max(40.0);
    let denom = if (hi - lo).abs() > 0.0 { hi - lo } else { 1.0 };
    let vx = |val: f64| left + neg_room + ((val - lo) / denom) * plot_w;
    let row_top = |i: usize| ref_top + i as f64 * row_h + ROW_GAP / 2.0;

    let base_col = hsla_hex(t.outline);
    let ref_col = hsla_hex(t.text_3);
    let label_col = hsla_hex(t.text_2);

    let mut s = String::new();
    for (i, l) in labels.iter().enumerate() {
        let cy = row_top(i) + (row_h - ROW_GAP) / 2.0;
        let _ = write!(
            s,
            r#"<text x="0" y="{:.1}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            cy + 4.0,
            esc_xml(&cut_to(l, cut))
        );
    }
    let _ = write!(
        s,
        r#"<line x1="{:.1}" x2="{:.1}" y1="{ref_top:.1}" y2="{height:.1}" stroke="{base_col}" stroke-width="1"/>"#,
        vx(0.0),
        vx(0.0)
    );
    for r in refs {
        let rx = vx(r.value);
        let _ = write!(
            s,
            r#"<line x1="{rx:.1}" x2="{rx:.1}" y1="{:.1}" y2="{height:.1}" stroke="{ref_col}" stroke-width="1" stroke-dasharray="4 3"/>"#,
            (ref_top - 2.0).max(0.0)
        );
        let _ = write!(
            s,
            r#"<text x="{rx:.1}" y="{:.1}" text-anchor="middle" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            REF_H / 2.0 + 2.0,
            esc_xml(&r.label)
        );
    }

    for i in 0..n {
        let op = if active.is_none_or(|a| a == i) { "1" } else { "0.45" };
        let _ = write!(s, r#"<g opacity="{op}">"#);
        if stacked {
            let stack = &spans[i];
            for sg in stack_segments(stack, vx) {
                let c = hsla_hex(series_color(t, sg.si));
                let d = hbar_path(row_top(i), thick, sg.base, sg.end, if sg.outer { 4.0 } else { 0.0 });
                let _ = write!(s, r#"<path d="{d}" fill="{c}"/>"#);
            }
            if let Some(total) = totals[i] {
                let tips: Vec<f64> = stack.iter().flatten().map(|sp| sp.1).collect();
                let tip_val = if total < 0.0 {
                    tips.iter().copied().fold(0.0_f64, f64::min)
                } else {
                    tips.iter().copied().fold(0.0_f64, f64::max)
                };
                let at = vx(tip_val);
                let (tx, anchor) = if total < 0.0 { (at - 6.0, "end") } else { (at + 6.0, "start") };
                let _ = write!(
                    s,
                    r#"<text x="{tx:.1}" y="{:.1}" text-anchor="{anchor}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
                    row_top(i) + thick / 2.0 + 4.0,
                    esc_xml(&fmt_num(total, unit, false))
                );
            }
        } else {
            for (si, se) in series.iter().enumerate() {
                let Some(val) = se.data[i] else { continue };
                let top = row_top(i) + si as f64 * (thick + 2.0);
                if val != 0.0 {
                    let c = hsla_hex(series_color(t, si));
                    let d = hbar_path(top, thick, vx(0.0), vx(val), 4.0);
                    let _ = write!(s, r#"<path d="{d}" fill="{c}"/>"#);
                }
                let at = vx(val);
                let (tx, anchor) = if val < 0.0 { (at - 6.0, "end") } else { (at + 6.0, "start") };
                let _ = write!(
                    s,
                    r#"<text x="{tx:.1}" y="{:.1}" text-anchor="{anchor}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
                    top + thick / 2.0 + 4.0,
                    esc_xml(&fmt_num(val, unit, false))
                );
            }
        }
        s.push_str("</g>");
    }

    let series_names: Vec<String> = series
        .iter()
        .enumerate()
        .map(|(i, se)| se.name.clone().unwrap_or_else(|| format!("Series {}", i + 1)))
        .collect();
    let series_vals: Vec<Vec<Option<f64>>> = series.iter().map(|se| se.data.clone()).collect();
    let hit = ChartHitModel::Hbar {
        ref_top,
        row_h,
        left,
        n,
        labels: labels.to_vec(),
        series_names,
        series_vals,
        stacked_totals: stacked.then_some(totals),
        unit: unit.map(String::from),
    };

    (s, height, hit)
}

#[allow(clippy::too_many_arguments)]
fn build_scatter_svg(
    x_name: Option<&str>,
    y_name: Option<&str>,
    x_unit: Option<&str>,
    y_unit: Option<&str>,
    series: &[ScatterSeries],
    width: f64,
    active: Option<usize>,
    dot_bg: Hsla,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let mut pts: Vec<(f64, f64, Option<&str>, usize)> = Vec::new();
    for (si, se) in series.iter().enumerate() {
        for p in &se.points {
            pts.push((p.x, p.y, p.label.as_deref(), si));
        }
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

    let top = if y_name.is_some() { NAME_H + 6.0 } else { 8.0 };
    let height = top + SCATTER_H + AXIS_H + if x_name.is_some() { NAME_H } else { 0.0 };
    let y_lo_raw = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let y_hi_raw = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let y_ticks = nice_ticks(y_lo_raw, y_hi_raw, 4);
    let y_text: Vec<String> = y_ticks.iter().map(|&v| fmt_num(v, y_unit, true)).collect();
    let left = y_text.iter().map(|s| s.chars().count()).max().unwrap_or(1) as f64 * CHAR_W + 8.0;

    let x_lo_raw = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let x_hi_raw = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let x_count = ((width - left) / 80.0).floor().max(2.0) as usize;
    let x_ticks = nice_ticks(x_lo_raw, x_hi_raw, x_count);
    let x_text: Vec<String> = x_ticks.iter().map(|&v| fmt_num(v, x_unit, true)).collect();
    let last_x_w = x_text.last().map(|s| s.chars().count() as f64 * CHAR_W).unwrap_or(0.0);
    let plot_w = (width - left - last_x_w / 2.0 - 2.0).max(40.0);

    let (x_lo, x_hi) = (x_ticks[0], *x_ticks.last().unwrap_or(&x_ticks[0]));
    let (y_lo, y_hi) = (y_ticks[0], *y_ticks.last().unwrap_or(&y_ticks[0]));
    let x = |v: f64| left + ((v - x_lo) / if (x_hi - x_lo).abs() > 0.0 { x_hi - x_lo } else { 1.0 }) * plot_w;
    let y =
        |v: f64| top + SCATTER_H - ((v - y_lo) / if (y_hi - y_lo).abs() > 0.0 { y_hi - y_lo } else { 1.0 }) * SCATTER_H;

    let grid = hsla_hex(t.container_high);
    let tick_col = hsla_hex(t.text_3);
    let label_col = hsla_hex(t.text_2);
    let surface = hsla_hex(dot_bg);

    let mut s = String::new();
    if let Some(yn) = y_name {
        let _ = write!(
            s,
            r#"<text x="0" y="{:.1}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            NAME_H / 2.0 + 4.0,
            esc_xml(yn)
        );
    }
    for (i, &tk) in y_ticks.iter().enumerate() {
        let yy = y(tk);
        let _ = write!(
            s,
            r#"<line x1="{left:.1}" x2="{:.1}" y1="{yy:.1}" y2="{yy:.1}" stroke="{grid}" stroke-width="1"/>"#,
            left + plot_w
        );
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end" fill="{tick_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            left - 8.0,
            yy + 3.5,
            esc_xml(&y_text[i])
        );
    }
    let ticks_y = top + SCATTER_H + 14.0;
    for (i, &tk) in x_ticks.iter().enumerate() {
        let xx = x(tk);
        let _ = write!(
            s,
            r#"<line x1="{xx:.1}" x2="{xx:.1}" y1="{top:.1}" y2="{:.1}" stroke="{grid}" stroke-width="1"/>"#,
            top + SCATTER_H
        );
        let _ = write!(
            s,
            r#"<text x="{xx:.1}" y="{ticks_y:.1}" text-anchor="middle" fill="{tick_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            esc_xml(&x_text[i])
        );
    }
    if let Some(xn) = x_name {
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            left + plot_w,
            ticks_y + NAME_H,
            esc_xml(xn)
        );
    }

    for (i, &(px_v, py_v, _, si)) in pts.iter().enumerate() {
        let c = hsla_hex(series_color(t, si));
        let op = if active.is_none_or(|a| a == i) { "1" } else { "0.45" };
        let _ = write!(
            s,
            r#"<circle cx="{:.1}" cy="{:.1}" r="4" fill="{c}" stroke="{surface}" stroke-width="2" opacity="{op}"/>"#,
            x(px_v),
            y(py_v)
        );
    }

    if pts.len() <= LABEL_MAX {
        let mut taken: Vec<(f64, f64, f64, f64)> =
            pts.iter().map(|p| (x(p.0) - 5.0, y(p.1) - 5.0, x(p.0) + 5.0, y(p.1) + 5.0)).collect();
        let hits = |a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)| a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3;
        for (i, &(px_v, py_v, lbl_opt, _)) in pts.iter().enumerate() {
            let Some(lbl_raw) = lbl_opt else { continue };
            let (cx, cy) = (x(px_v), y(py_v));
            let label = cut_to(lbl_raw, 18);
            let w = label.chars().count() as f64 * CHAR_W;
            let op = if active.is_none_or(|a| a == i) { "1" } else { "0.45" };
            let sides = [
                (cx + 8.0, cy, "start", cx + 7.0, cx + 9.0 + w),
                (cx - 8.0, cy, "end", cx - 9.0 - w, cx - 7.0),
                (cx, cy - 12.0, "middle", cx - w / 2.0, cx + w / 2.0),
                (cx, cy + 12.0, "middle", cx - w / 2.0, cx + w / 2.0),
            ];
            for (sx, sy, anchor, x0, x1) in sides {
                let b = (x0, sy - 7.0, x1, sy + 7.0);
                let inside = b.0 >= 0.0 && b.2 <= width && b.1 >= 0.0 && b.3 <= top + SCATTER_H + 4.0;
                if !inside || taken.iter().any(|&tk| hits(tk, b)) {
                    continue;
                }
                taken.push(b);
                let _ = write!(
                    s,
                    r#"<text x="{sx:.1}" y="{:.1}" text-anchor="{anchor}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5" opacity="{op}">{}</text>"#,
                    sy + 3.5,
                    esc_xml(&label)
                );
                break;
            }
        }
    }

    if let Some(at) = active
        && let Some(&(px_v, py_v, _, si)) = pts.get(at)
    {
        let c = hsla_hex(series_color(t, si));
        let _ = write!(
            s,
            r#"<circle cx="{:.1}" cy="{:.1}" r="5.5" fill="{c}" stroke="{surface}" stroke-width="2"/>"#,
            x(px_v),
            y(py_v)
        );
    }

    let hit_pts: Vec<ScatterHitPt> = pts
        .iter()
        .map(|&(px_v, py_v, lbl, si)| ScatterHitPt {
            x_px: x(px_v),
            y_px: y(py_v),
            x: px_v,
            y: py_v,
            label: lbl.map(String::from),
            si,
        })
        .collect();
    let series_names: Vec<String> = series
        .iter()
        .enumerate()
        .map(|(i, se)| se.name.clone().unwrap_or_else(|| format!("Series {}", i + 1)))
        .collect();
    let hit = ChartHitModel::Scatter {
        top,
        pts: hit_pts,
        x_name: x_name.unwrap_or("x").to_string(),
        y_name: y_name.unwrap_or("y").to_string(),
        x_unit: x_unit.map(String::from),
        y_unit: y_unit.map(String::from),
        series_names,
        multi: series.len() > 1,
    };

    (s, height, hit)
}

fn build_range_svg(
    rows: &[RangeRow],
    mark_name: Option<&str>,
    unit: Option<&str>,
    width: f64,
    active: Option<usize>,
    dot_bg: Hsla,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let n = rows.len();
    let narrow = width < 440.0;
    let row_h = if narrow { 40.0 } else { 24.0 };
    let cut = if narrow {
        (width / CHAR_W).floor().max(4.0) as usize
    } else {
        (((width * 0.35 - 10.0) / CHAR_W).floor() as usize).clamp(4, 18)
    };
    let left = if narrow {
        0.0
    } else {
        rows.iter().map(|r| r.label.chars().count()).max().unwrap_or(1).min(cut) as f64 * CHAR_W + 10.0
    };
    let low_w =
        rows.iter().map(|r| fmt_num(r.low, unit, false).chars().count()).max().unwrap_or(1) as f64 * CHAR_W + 8.0;
    let high_w =
        rows.iter().map(|r| fmt_num(r.high, unit, false).chars().count()).max().unwrap_or(1) as f64 * CHAR_W + 8.0;
    let plot_x = left + low_w;
    let plot_w = (width - plot_x - high_w).max(40.0);
    let lo = rows.iter().map(|r| r.low).fold(f64::INFINITY, f64::min);
    let hi = rows.iter().map(|r| r.high).fold(f64::NEG_INFINITY, f64::max);
    let ticks: Vec<f64> = nice_ticks(lo, hi, ((plot_w / 50.0).floor().max(2.0)) as usize)
        .into_iter()
        .filter(|&tk| tk >= lo && tk <= hi)
        .collect();
    let vx = |val: f64| {
        if hi > lo { plot_x + ((val - lo) / (hi - lo)) * plot_w } else { plot_x + plot_w / 2.0 }
    };
    let plot_h = n as f64 * row_h;
    let height = plot_h + AXIS_H;
    let mid = |i: usize| i as f64 * row_h + if narrow { 27.0 } else { row_h / 2.0 };

    let grid = hsla_hex(t.container_high);
    let tick_col = hsla_hex(t.text_3);
    let label_col = hsla_hex(t.text_2);
    let ink_col = hsla_hex(t.text);
    let bar_col = hsla_hex(t.chart_1);
    let surface = hsla_hex(dot_bg);

    let mut s = String::new();
    for tk in ticks {
        let xx = vx(tk);
        let _ =
            write!(s, r#"<line x1="{xx:.1}" x2="{xx:.1}" y1="0" y2="{plot_h:.1}" stroke="{grid}" stroke-width="1"/>"#);
        let _ = write!(
            s,
            r#"<text x="{xx:.1}" y="{:.1}" text-anchor="middle" fill="{tick_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            height - 4.0,
            esc_xml(&fmt_num(tk, unit, true))
        );
    }

    for (i, r) in rows.iter().enumerate() {
        let cy = mid(i);
        let op = if active.is_none_or(|a| a == i) { "1" } else { "0.45" };
        let (x0, x1) =
            if vx(r.high) - vx(r.low) < 4.0 { (vx(r.low) - 2.0, vx(r.low) + 2.0) } else { (vx(r.low), vx(r.high)) };
        let _ = write!(s, r#"<g opacity="{op}">"#);
        let _ = write!(
            s,
            r#"<text x="0" y="{:.1}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            if narrow { cy - 15.0 } else { cy + 4.0 },
            esc_xml(&cut_to(&r.label, cut))
        );
        let w = (x1 - x0).max(4.0);
        let rx = 4.0_f64.min(w / 2.0);
        let _ = write!(
            s,
            r#"<rect x="{x0:.1}" y="{:.1}" width="{w:.1}" height="{SPAN_H:.1}" rx="{rx:.1}" fill="{bar_col}"/>"#,
            cy - SPAN_H / 2.0
        );
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            x0 - 6.0,
            cy + 4.0,
            esc_xml(&fmt_num(r.low, unit, false))
        );
        if (r.high - r.low).abs() > 0.0 {
            let _ = write!(
                s,
                r#"<text x="{:.1}" y="{:.1}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
                x1 + 6.0,
                cy + 4.0,
                esc_xml(&fmt_num(r.high, unit, false))
            );
        }
        if let Some(m) = r.mark {
            let _ = write!(
                s,
                r#"<circle cx="{:.1}" cy="{cy:.1}" r="4" fill="{ink_col}" stroke="{surface}" stroke-width="2"/>"#,
                vx(m)
            );
        }
        s.push_str("</g>");
    }

    let hit = ChartHitModel::Range {
        row_h,
        left,
        plot_h,
        narrow,
        rows: rows.to_vec(),
        unit: unit.map(String::from),
        mark_name: mark_name.unwrap_or("mark").to_string(),
    };

    (s, height, hit)
}

fn time_ticks(lo: i64, hi: i64, w: f64, gap: f64) -> Vec<(i64, String)> {
    let fit = (w / gap).floor().max(2.0);
    let days = (hi - lo) as f64 / DAY_MS as f64;
    let (y0, m0, _) = civil_from_days(lo.div_euclid(DAY_MS));
    let mut ticks = Vec::new();
    if days > 3.0 * 366.0 {
        let years = days / 365.25;
        let step =
            [1, 2, 5, 10, 20, 50, 100, 200, 500].into_iter().find(|&st| years / st as f64 <= fit).unwrap_or(1000);
        let mut y = y0.div_euclid(step) * step;
        loop {
            let t = utc_ms(y, 1, 1);
            ticks.push((t, y.to_string()));
            if t >= hi || ticks.len() > 200 {
                break;
            }
            y += step;
        }
    } else if days > 62.0 {
        let step = [1, 2, 3, 6, 12].into_iter().find(|&st| days / 30.4 / st as f64 <= fit).unwrap_or(12);
        let mut k = (y0 * 12 + (m0 as i64 - 1)).div_euclid(step) * step;
        loop {
            let yy = k.div_euclid(12);
            let mm = k.rem_euclid(12) as usize;
            let t = utc_ms(yy, (mm + 1) as u32, 1);
            let txt = if mm == 0 { yy.to_string() } else { MONTHS[mm].to_string() };
            ticks.push((t, txt));
            if t >= hi || ticks.len() > 200 {
                break;
            }
            k += step;
        }
    } else {
        let step = [1, 2, 7, 14].into_iter().find(|&st| days / st as f64 <= fit).unwrap_or(28);
        let mut t = lo;
        loop {
            let (_, mm, dd) = civil_from_days(t.div_euclid(DAY_MS));
            ticks.push((t, format!("{} {dd}", MONTHS[(mm - 1) as usize])));
            if t >= hi || ticks.len() > 200 {
                break;
            }
            t += step * DAY_MS;
        }
    }
    let mut inside: Vec<(i64, String)> = ticks.into_iter().filter(|(t, _)| *t >= lo && *t <= hi).collect();
    if !inside.is_empty() && days > 62.0 && !inside.iter().any(|(_, tx)| tx.starts_with(|c: char| c.is_ascii_digit())) {
        let (yy, _, _) = civil_from_days(inside[0].0.div_euclid(DAY_MS));
        inside[0].1.push_str(&format!(" {yy}"));
    }
    inside
}

fn build_timeline_svg(
    events: &[TimelineEvent],
    width: f64,
    active: Option<usize>,
    dot_bg: Hsla,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let mut evs = events.to_vec();
    evs.sort_by_key(|e| (e.t0, e.t1));

    let mut lane_names = Vec::new();
    let mut seen_lanes = HashSet::new();
    for e in events {
        if seen_lanes.insert(e.lane.clone()) {
            lane_names.push(e.lane.clone());
        }
    }
    let named = lane_names.len() > 1 || !lane_names.first().is_none_or(String::is_empty);

    let pad = 5.0;
    let plot_w = (width - 2.0 * pad).max(40.0);
    let lo = evs.iter().map(|e| e.t0).min().unwrap_or(0);
    let hi = evs.iter().map(|e| e.t1).max().unwrap_or(lo + DAY_MS);
    let ticks = time_ticks(lo, hi, plot_w, 64.0);
    let x = |ts: i64| pad + ((ts - lo) as f64 / (hi - lo).max(1) as f64) * plot_w;

    struct Placed {
        span: bool,
        x0: f64,
        x1: f64,
        label: String,
        text: String,
        when_text: String,
        side: u8,
        lx: f64,
        room: (f64, f64),
        lane: String,
        track: usize,
    }

    let mut placed: Vec<Placed> = evs
        .iter()
        .map(|e| {
            let span = e.end.is_some();
            let (x0, x1) = if span {
                (x(e.t0), x(e.t1).max(x(e.t0) + EVENT_H))
            } else {
                let mid = x((e.t0 + e.t1) / 2);
                (mid - 4.0, mid + 4.0)
            };
            let full = e.label.chars().count() as f64 * CHAR_W;
            let side = if width - x1 - 6.0 >= full {
                0
            } else if x0 - 6.0 >= full {
                1
            } else {
                2
            };
            let text = cut_to(&e.label, (width / CHAR_W).floor().max(4.0) as usize);
            let w = text.chars().count() as f64 * CHAR_W;
            let lx = match side {
                0 => x1 + 6.0,
                1 => x0 - 6.0,
                _ => x0.clamp(0.0, (width - w).max(0.0)),
            };
            let room = match side {
                0 => (x0, lx + w),
                1 => (lx - w, x1),
                _ => (x0.min(lx), x1.max(lx + w)),
            };
            let when_text = match &e.end {
                Some(end_d) => format!("{} \u{2013} {}", date_text(&e.date), date_text(end_d)),
                None => date_text(&e.date),
            };
            Placed {
                span,
                x0,
                x1,
                label: e.label.clone(),
                text,
                when_text,
                side,
                lx,
                room,
                lane: e.lane.clone(),
                track: 0,
            }
        })
        .collect();

    let mut lane_tracks = Vec::with_capacity(lane_names.len());
    for name in &lane_names {
        let mut ends: Vec<f64> = Vec::new();
        for p in &mut placed {
            if &p.lane != name {
                continue;
            }
            let under = p.side == 2;
            let mut k = 0usize;
            loop {
                let ok_k = ends.get(k).copied().unwrap_or(f64::NEG_INFINITY) + 8.0 <= p.room.0;
                let ok_next = !under || ends.get(k + 1).copied().unwrap_or(f64::NEG_INFINITY) + 8.0 <= p.room.0;
                if ok_k && ok_next {
                    break;
                }
                k += 1;
            }
            while ends.len() <= k + usize::from(under) {
                ends.push(f64::NEG_INFINITY);
            }
            ends[k] = p.room.1;
            if under {
                ends[k + 1] = p.room.1;
            }
            p.track = k;
        }
        lane_tracks.push(ends.len().max(1));
    }

    let mut y = 4.0;
    let mut lane_top = Vec::with_capacity(lane_names.len());
    for &k in &lane_tracks {
        lane_top.push(y);
        y += (if named { LANE_H } else { 0.0 }) + k as f64 * TRACK;
    }
    let plot_h = y + 4.0;
    let height = plot_h + AXIS_H;

    let grid = hsla_hex(t.container_high);
    let base_col = hsla_hex(t.outline);
    let tick_col = hsla_hex(t.text_3);
    let label_col = hsla_hex(t.text_2);
    let bar_col = hsla_hex(t.chart_1);
    let surface = hsla_hex(dot_bg);

    let mut s = String::new();
    for (ts, label) in ticks {
        let tx = x(ts);
        let w = label.chars().count() as f64 * CHAR_W;
        let anchor = if tx - w / 2.0 < 0.0 {
            "start"
        } else if tx + w / 2.0 > width {
            "end"
        } else {
            "middle"
        };
        let _ =
            write!(s, r#"<line x1="{tx:.1}" x2="{tx:.1}" y1="0" y2="{plot_h:.1}" stroke="{grid}" stroke-width="1"/>"#);
        let _ = write!(
            s,
            r#"<text x="{tx:.1}" y="{:.1}" text-anchor="{anchor}" fill="{tick_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            height - 4.0,
            esc_xml(&label)
        );
    }

    if named {
        for (li, name) in lane_names.iter().enumerate() {
            if li > 0 {
                let _ = write!(
                    s,
                    r#"<line x1="0" x2="{width:.1}" y1="{:.1}" y2="{:.1}" stroke="{base_col}" stroke-width="1"/>"#,
                    lane_top[li] - 2.0,
                    lane_top[li] - 2.0
                );
            }
            let lbl = if name.is_empty() { "Other" } else { name.as_str() };
            let _ = write!(
                s,
                r#"<text x="0" y="{:.1}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5" font-weight="600">{}</text>"#,
                lane_top[li] + LANE_H / 2.0 + 3.5,
                esc_xml(lbl)
            );
        }
    }

    let mut hit_events = Vec::with_capacity(placed.len());
    for (i, p) in placed.iter().enumerate() {
        let li = lane_names.iter().position(|n| n == &p.lane).unwrap_or(0);
        let cy = lane_top[li] + (if named { LANE_H } else { 0.0 }) + p.track as f64 * TRACK + TRACK / 2.0;
        let op = if active.is_none_or(|a| a == i) { "1" } else { "0.45" };
        let _ = write!(s, r#"<g opacity="{op}">"#);
        if p.span {
            let _ = write!(
                s,
                r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{EVENT_H:.1}" rx="{:.1}" fill="{bar_col}"/>"#,
                p.x0,
                cy - EVENT_H / 2.0,
                p.x1 - p.x0,
                EVENT_H / 2.0
            );
        } else {
            let _ = write!(
                s,
                r#"<circle cx="{:.1}" cy="{cy:.1}" r="4" fill="{bar_col}" stroke="{surface}" stroke-width="2"/>"#,
                (p.x0 + p.x1) / 2.0
            );
        }
        let anchor = if p.side == 1 { "end" } else { "start" };
        let ty = if p.side == 2 { cy + TRACK } else { cy };
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="{anchor}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
            p.lx,
            ty + 4.0,
            esc_xml(&p.text)
        );
        s.push_str("</g>");
        hit_events.push(TimelineHitEv {
            x0: p.x0,
            x1: p.x1,
            room: p.room,
            row_y: cy,
            under: p.side == 2,
            span: p.span,
            label: p.label.clone(),
            lane: p.lane.clone(),
            when_text: p.when_text.clone(),
        });
    }

    (s, height, ChartHitModel::Timeline { plot_h, named, events: hit_events })
}

fn build_calendar_svg(
    days_raw: &[CalendarDay],
    unit: Option<&str>,
    width: f64,
    active: Option<usize>,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let mut days = days_raw.to_vec();
    days.sort_by(|a, b| a.date.cmp(&b.date));
    let ms_list: Vec<i64> = days.iter().map(|d| d.ms).collect();
    let (start, weeks) = weeks_of(&ms_list);
    let fit = ((width - CAL_LEFT) / weeks.max(1) as f64).floor();
    let gap = if fit >= 10.0 { 2.0 } else { 1.0 };
    let cell = (fit - gap).clamp(3.0, 14.0);
    let pitch = cell + gap;
    let height = CAL_TOP + 7.0 * pitch;

    let lo = days.iter().map(|d| d.value).fold(0.0_f64, f64::min);
    let hi = days.iter().map(|d| d.value).fold(f64::NEG_INFINITY, f64::max);
    let index: HashMap<String, usize> = days.iter().enumerate().map(|(i, d)| (d.date.clone(), i)).collect();

    let tick_col = hsla_hex(t.text_3);
    let label_col = hsla_hex(t.text_2);
    let empty_col = hsla_hex(t.container_high);
    let fill_col = hsla_hex(t.chart_1);
    let active_stroke = hsla_hex(t.text);

    let mut s = String::new();
    for (d, name) in [(0, "Mon"), (2, "Wed"), (4, "Fri")] {
        let _ = write!(
            s,
            r#"<text x="0" y="{:.1}" fill="{label_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{name}</text>"#,
            CAL_TOP + d as f64 * pitch + cell / 2.0 + 3.5
        );
    }

    let mut named_x = f64::NEG_INFINITY;
    for w in 0..weeks {
        let lx = CAL_LEFT + w as f64 * pitch;
        let mut first_month = None;
        for d in 0..7 {
            let ts = start + (w * 7 + d) * DAY_MS;
            let (_, mo, dd) = civil_from_days(ts.div_euclid(DAY_MS));
            if dd == 1 {
                first_month = Some(mo);
                break;
            }
        }
        if first_month.is_none() && w == 0 {
            let ts = start + 6 * DAY_MS;
            first_month = Some(civil_from_days(ts.div_euclid(DAY_MS)).1);
        }
        if let Some(mo) = first_month
            && lx - named_x >= 3.0 * CHAR_W + 6.0
        {
            let _ = write!(
                s,
                r#"<text x="{lx:.1}" y="{:.1}" fill="{tick_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
                CAL_TOP - 5.0,
                MONTHS[(mo - 1) as usize]
            );
            named_x = lx;
        }

        let rx = 2.0_f64.min(cell / 3.0);
        for d in 0..7 {
            let ts = start + (w * 7 + d) * DAY_MS;
            let key = iso_day(ts);
            let idx_opt = index.get(&key).copied();
            let val = idx_opt.map(|i| days[i].value);
            let strength = val.map(|v| if hi > lo { (v - lo) / (hi - lo) } else { 1.0 }).unwrap_or(0.0);
            let y = CAL_TOP + d as f64 * pitch;
            let stroke_attr = if idx_opt.is_some() && active == idx_opt {
                format!(r#" stroke="{active_stroke}" stroke-width="1.5""#)
            } else {
                String::new()
            };
            if val.is_none() || strength <= 0.0 {
                let _ = write!(
                    s,
                    r#"<rect x="{lx:.1}" y="{y:.1}" width="{cell:.1}" height="{cell:.1}" rx="{rx:.1}" fill="{empty_col}"{stroke_attr}/>"#
                );
            } else {
                let op = 0.2 + 0.8 * strength;
                let _ = write!(
                    s,
                    r#"<rect x="{lx:.1}" y="{y:.1}" width="{cell:.1}" height="{cell:.1}" rx="{rx:.1}" fill="{fill_col}" fill-opacity="{op:.2}"{stroke_attr}/>"#
                );
            }
        }
    }

    let hit =
        ChartHitModel::Calendar { start_ms: start, weeks, pitch, cell, days, index, unit: unit.map(String::from) };

    (s, height, hit)
}

fn build_treemap_svg(
    items: &[TreemapItem],
    unit: Option<&str>,
    width: f64,
    active: Option<usize>,
    t: &SeimeiTheme,
) -> (String, f64, ChartHitModel) {
    let mut sorted = items.to_vec();
    sorted.sort_by(|a, b| b.value.total_cmp(&a.value));
    let max_v = sorted.first().map(|it| it.value).unwrap_or(1.0);
    let total: f64 = sorted.iter().map(|it| it.value).sum();
    let vals: Vec<f64> = sorted.iter().map(|it| it.value).collect();
    let tiles = squarify(&vals, width, TREE_H);

    let fill_col = hsla_hex(t.chart_1);
    let text_col = hsla_hex(t.text);
    let sub_col = hsla_hex(t.text_2);

    let mut s = String::new();
    for tile in &tiles {
        let it = &sorted[tile.index];
        let op = 0.15 + 0.45 * (it.value / max_v);
        let rx = 4.0_f64.min(tile.w / 4.0).min(tile.h / 4.0).max(0.0);
        let stroke_attr = if active == Some(tile.index) {
            format!(r#" stroke="{text_col}" stroke-width="1.5""#)
        } else {
            String::new()
        };
        let _ = write!(
            s,
            r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="{rx:.1}" fill="{fill_col}" fill-opacity="{op:.2}"{stroke_attr}/>"#,
            tile.x + 1.0,
            tile.y + 1.0,
            (tile.w - 2.0).max(0.0),
            (tile.h - 2.0).max(0.0)
        );
        if tile.w < 56.0 || tile.h < 30.0 {
            continue;
        }
        let cut = ((tile.w - 2.0 * TILE_PAD) / CHAR_W).floor().max(1.0) as usize;
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" fill="{text_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5" font-weight="600">{}</text>"#,
            tile.x + TILE_PAD,
            tile.y + TILE_PAD + 11.0,
            esc_xml(&cut_to(&it.label, cut))
        );
        if tile.h >= 44.0 {
            let _ = write!(
                s,
                r#"<text x="{:.1}" y="{:.1}" fill="{sub_col}" font-family="Google Sans Flex, sans-serif" font-size="11.5">{}</text>"#,
                tile.x + TILE_PAD,
                tile.y + TILE_PAD + 26.0,
                esc_xml(&cut_to(&fmt_num(it.value, unit, false), cut))
            );
        }
    }

    let hit = ChartHitModel::Treemap { items: sorted, tiles, total, unit: unit.map(String::from) };
    (s, TREE_H, hit)
}

fn build_meter_svg_inner(rows: &[MeterRow], unit: Option<&str>, width: f64, t: &SeimeiTheme) -> (String, f64) {
    let row_h = 38.0;
    let total_h = (rows.len() as f64 * row_h - 8.0).max(30.0);
    let text_col = hsla_hex(t.text);
    let sub_col = hsla_hex(t.text_2);
    let track = hsla_hex(t.container_high);
    let ok = hsla_hex(t.primary);
    let err = hsla_hex(t.error);

    let mut s = String::new();
    for (i, r) in rows.iter().enumerate() {
        let y = i as f64 * row_h;
        let over = r.value > r.max || r.warn.is_some_and(|w| r.value >= w);
        let pct = (r.value / r.max).clamp(0.0, 1.0);
        let val = format!("{} / {}", fmt_num(r.value, unit, false), fmt_num(r.max, unit, false));
        let _ = write!(
            s,
            r#"<text x="0" y="{:.1}" fill="{text_col}" font-family="Google Sans Flex, sans-serif" font-size="14">{}</text>"#,
            y + 14.0,
            esc_xml(&r.label)
        );
        let _ = write!(
            s,
            r#"<text x="{width:.1}" y="{:.1}" text-anchor="end" fill="{sub_col}" font-family="Google Sans Flex, sans-serif" font-size="14">{}</text>"#,
            y + 14.0,
            esc_xml(&val)
        );
        let _ = write!(s, r#"<rect x="0" y="{:.1}" width="{width:.1}" height="8" rx="4" fill="{track}"/>"#, y + 22.0);
        let fill = if over { &err } else { &ok };
        if pct > 0.0 {
            let _ = write!(
                s,
                r#"<rect x="0" y="{:.1}" width="{:.1}" height="8" rx="4" fill="{fill}"/>"#,
                y + 22.0,
                (width * pct).max(4.0)
            );
        }
    }
    (s, total_h)
}

fn build_matrix_svg_inner(
    rows: &[String],
    columns: &[seimei_client::chart::MatrixCol],
    values: &[Vec<Option<f64>>],
    t: &SeimeiTheme,
) -> (String, f64, f64) {
    let cell_pad_x = 12.0;
    let cell_pad_y = 8.0;
    let line_h = 20.0;
    let cols = columns.len();

    let name_w = rows
        .iter()
        .map(|r| r.chars().count() as f64 * 8.0 + cell_pad_x * 2.0)
        .fold(80.0_f64, f64::max)
        .min(MAX_TABLE_COL_W);
    let mut col_w = vec![64.0_f64; cols];
    for (ci, c) in columns.iter().enumerate() {
        let mut lbl = c.name.clone();
        if let Some(u) = &c.unit {
            lbl.push(' ');
            lbl.push_str(u);
        }
        col_w[ci] = col_w[ci].max((lbl.chars().count() as f64 * 8.0 + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
        for r in values {
            if let Some(v) = r[ci] {
                let txt = bare_num(v, c.unit.as_deref());
                col_w[ci] = col_w[ci].max((txt.chars().count() as f64 * 8.0 + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
            }
        }
    }

    let table_w = name_w + col_w.iter().sum::<f64>();
    let head_lines: Vec<Vec<String>> = columns
        .iter()
        .enumerate()
        .map(|(ci, c)| {
            let mut lbl = c.name.clone();
            if let Some(u) = &c.unit {
                lbl.push(' ');
                lbl.push_str(u);
            }
            wrap_svg_lines(&lbl, (col_w[ci] - cell_pad_x * 2.0).max(24.0), 8.0)
        })
        .collect();
    let head_h = head_lines.iter().map(Vec::len).max().unwrap_or(1) as f64 * line_h + cell_pad_y * 2.0;

    let laid_rows: Vec<(f64, Vec<String>)> = rows
        .iter()
        .map(|rname| {
            let lines = wrap_svg_lines(rname, (name_w - cell_pad_x * 2.0).max(24.0), 8.0);
            let h = lines.len().max(1) as f64 * line_h + cell_pad_y * 2.0;
            (h, lines)
        })
        .collect();
    let table_h = head_h + laid_rows.iter().map(|(h, _)| *h).sum::<f64>();
    let total_h = table_h + 24.0;

    let bg = hsla_hex(t.container);
    let text = hsla_hex(t.text);
    let text2 = hsla_hex(t.text_2);
    let text3 = hsla_hex(t.text_3);
    let border = hsla_hex(t.container_highest);
    let c1 = hsla_hex(t.chart_1);

    let ends: Vec<(f64, f64)> = (0..cols)
        .map(|ci| {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for r in values {
                if let Some(v) = r[ci] {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            (lo, hi)
        })
        .collect();

    let mut s = String::new();
    let _ = write!(s, r#"<rect x="0" y="0" width="{table_w:.1}" height="{table_h:.1}" rx="16" fill="{bg}"/>"#);

    let mut hx = name_w;
    for (ci, lines) in head_lines.iter().enumerate() {
        for (li, ln) in lines.iter().enumerate() {
            let _ = write!(
                s,
                r#"<text x="{:.1}" y="{:.1}" fill="{text2}" font-family="Google Sans Flex, sans-serif" font-size="14" font-weight="600">{}</text>"#,
                hx + cell_pad_x,
                cell_pad_y + 14.0 + li as f64 * line_h,
                esc_xml(ln)
            );
        }
        hx += col_w[ci];
    }

    let mut y = head_h;
    for (ri, (row_h, name_lines)) in laid_rows.iter().enumerate() {
        let _ =
            write!(s, r#"<line x1="0" x2="{table_w:.1}" y1="{y:.1}" y2="{y:.1}" stroke="{border}" stroke-width="1"/>"#);
        for (li, ln) in name_lines.iter().enumerate() {
            let _ = write!(
                s,
                r#"<text x="{cell_pad_x:.1}" y="{:.1}" fill="{text2}" font-family="Google Sans Flex, sans-serif" font-size="14" font-weight="600">{}</text>"#,
                y + cell_pad_y + 14.0 + li as f64 * line_h,
                esc_xml(ln)
            );
        }
        let mut rx = name_w;
        for (ci, col) in columns.iter().enumerate() {
            let cw = col_w[ci];
            if let Some(v) = values[ri][ci] {
                let (lo, hi) = ends[ci];
                let mut is_best = false;
                if hi > lo {
                    let frac = (v - lo) / (hi - lo);
                    let rk = if col.better_low { 1.0 - frac } else { frac };
                    is_best = (rk - 1.0).abs() < 1e-9;
                    let op = (FAINT + (STRONG - FAINT) * rk) / 100.0;
                    let _ = write!(
                        s,
                        r#"<rect x="{rx:.1}" y="{:.1}" width="{cw:.1}" height="{:.1}" fill="{c1}" fill-opacity="{op:.2}"/>"#,
                        y + 1.0,
                        row_h - 1.0
                    );
                }
                let weight = if is_best { r#" font-weight="600""# } else { "" };
                let _ = write!(
                    s,
                    r#"<text x="{:.1}" y="{:.1}" fill="{text}" font-family="Google Sans Flex, sans-serif" font-size="14"{weight}>{}</text>"#,
                    rx + cell_pad_x,
                    y + cell_pad_y + 14.0,
                    esc_xml(&bare_num(v, col.unit.as_deref()))
                );
            } else {
                let _ = write!(
                    s,
                    r#"<text x="{:.1}" y="{:.1}" fill="{text3}" font-family="Google Sans Flex, sans-serif" font-size="14">&#x2013;</text>"#,
                    rx + cell_pad_x,
                    y + cell_pad_y + 14.0
                );
            }
            rx += cw;
        }
        y += row_h;
    }

    let _ = write!(
        s,
        r#"<text x="0" y="{:.1}" fill="{text3}" font-family="Google Sans Flex, sans-serif" font-size="12">A stronger shade is better in each column.</text>"#,
        table_h + 18.0
    );
    (s, table_w, total_h)
}

fn build_compare_svg_inner(
    columns: &[String],
    rows: &[seimei_client::chart::CompareRow],
    t: &SeimeiTheme,
) -> (String, f64, f64) {
    let cell_pad_x = 12.0;
    let cell_pad_y = 8.0;
    let line_h = 20.0;
    let cols = columns.len();

    let name_w = rows
        .iter()
        .map(|r| r.label.chars().count() as f64 * 8.0 + cell_pad_x * 2.0)
        .fold(80.0_f64, f64::max)
        .min(MAX_TABLE_COL_W);
    let mut col_w = vec![80.0_f64; cols];
    for (ci, col) in columns.iter().enumerate() {
        col_w[ci] = col_w[ci].max((col.chars().count() as f64 * 8.2 + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
        for r in rows {
            if let Some(Some(v)) = r.values.get(ci) {
                col_w[ci] = col_w[ci].max((v.chars().count() as f64 * 7.6 + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
            }
        }
    }

    let table_w = name_w + col_w.iter().sum::<f64>();
    let head_lines: Vec<Vec<String>> = columns
        .iter()
        .enumerate()
        .map(|(ci, col)| wrap_svg_lines(col, (col_w[ci] - cell_pad_x * 2.0).max(24.0), 8.2))
        .collect();
    let head_h = head_lines.iter().map(Vec::len).max().unwrap_or(1) as f64 * line_h + cell_pad_y * 2.0;

    let mut laid_rows = Vec::with_capacity(rows.len());
    for r in rows {
        let lbl_lines = wrap_svg_lines(&r.label, (name_w - cell_pad_x * 2.0).max(24.0), 8.0);
        let mut max_l = lbl_lines.len().max(1);
        let mut cell_lines = Vec::with_capacity(cols);
        for (ci, cw) in col_w.iter().enumerate() {
            let txt = r.values.get(ci).and_then(|v| v.as_deref()).unwrap_or("\u{2013}");
            let lines = wrap_svg_lines(txt, (*cw - cell_pad_x * 2.0).max(24.0), 7.6);
            max_l = max_l.max(lines.len());
            cell_lines.push(lines);
        }
        let known: Vec<&String> = r.values.iter().filter_map(|v| v.as_ref()).collect();
        let same = known.len() > 1 && known.iter().all(|v| *v == known[0]);
        laid_rows.push((max_l as f64 * line_h + cell_pad_y * 2.0, lbl_lines, cell_lines, same, r.best));
    }

    let table_h = head_h + laid_rows.iter().map(|(h, ..)| *h).sum::<f64>();

    let bg = hsla_hex(t.container);
    let text = hsla_hex(t.text);
    let text2 = hsla_hex(t.text_2);
    let text3 = hsla_hex(t.text_3);
    let border = hsla_hex(t.container_highest);
    let c1 = hsla_hex(t.chart_1);

    let mut s = String::new();
    let _ = write!(s, r#"<rect x="0" y="0" width="{table_w:.1}" height="{table_h:.1}" rx="16" fill="{bg}"/>"#);

    let mut hx = name_w;
    for (ci, lines) in head_lines.iter().enumerate() {
        for (li, ln) in lines.iter().enumerate() {
            let _ = write!(
                s,
                r#"<text x="{:.1}" y="{:.1}" fill="{text2}" font-family="Google Sans Flex, sans-serif" font-size="14" font-weight="600">{}</text>"#,
                hx + cell_pad_x,
                cell_pad_y + 14.0 + li as f64 * line_h,
                esc_xml(ln)
            );
        }
        hx += col_w[ci];
    }

    let mut y = head_h;
    for (ri, (row_h, lbl_lines, cell_lines, same, best)) in laid_rows.iter().enumerate() {
        let _ =
            write!(s, r#"<line x1="0" x2="{table_w:.1}" y1="{y:.1}" y2="{y:.1}" stroke="{border}" stroke-width="1"/>"#);
        let lbl_col = if *same { &text3 } else { &text2 };
        for (li, ln) in lbl_lines.iter().enumerate() {
            let _ = write!(
                s,
                r#"<text x="{cell_pad_x:.1}" y="{:.1}" fill="{lbl_col}" font-family="Google Sans Flex, sans-serif" font-size="14" font-weight="600">{}</text>"#,
                y + cell_pad_y + 14.0 + li as f64 * line_h,
                esc_xml(ln)
            );
        }
        let mut rx = name_w;
        for (ci, lines) in cell_lines.iter().enumerate() {
            let cw = col_w[ci];
            let is_best = *best == Some(ci);
            if is_best {
                let _ = write!(
                    s,
                    r#"<rect x="{rx:.1}" y="{:.1}" width="{cw:.1}" height="{:.1}" fill="{c1}" fill-opacity="0.22"/>"#,
                    y + 1.0,
                    row_h - 1.0
                );
            }
            let val_none = rows[ri].values.get(ci).is_none_or(Option::is_none);
            let fc = if val_none || *same { &text3 } else { &text };
            let weight = if is_best { r#" font-weight="600""# } else { "" };
            for (li, ln) in lines.iter().enumerate() {
                let _ = write!(
                    s,
                    r#"<text x="{:.1}" y="{:.1}" fill="{fc}" font-family="Google Sans Flex, sans-serif" font-size="14"{weight}>{}</text>"#,
                    rx + cell_pad_x,
                    y + cell_pad_y + 14.0 + li as f64 * line_h,
                    esc_xml(ln)
                );
            }
            rx += cw;
        }
        y += row_h;
    }

    (s, table_w, table_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_lru_cache_evicts_least_recently_used_entry() {
        let dummy = || CachedImage {
            image: Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::new(1, 1))])),
            width: 1.0,
            height: 1.0,
        };
        let mut cache = SvgLruCache::default();
        cache.insert(1, dummy(), 3);
        cache.insert(2, dummy(), 3);
        cache.insert(3, dummy(), 3);
        // Touch key 1 so key 2 becomes least recently used.
        assert!(cache.get(1).is_some());
        cache.insert(4, dummy(), 3);
        assert!(cache.get(1).is_some());
        assert!(cache.get(2).is_none());
        assert!(cache.get(3).is_some());
        assert!(cache.get(4).is_some());
    }

    #[test]
    fn hit_testing_and_tooltips_cover_all_svg_chart_types() {
        let t = SeimeiTheme::default();
        let specs = [
            r#"{"type":"line","x":["Mon","Tue","Wed"],"series":[{"name":"A","data":[10,20,15]}]}"#,
            r#"{"type":"bar","stacked":true,"x":["Q1","Q2"],"series":[{"name":"A","data":[5,8]},{"name":"B","data":[3,4]}]}"#,
            r#"{"type":"bar","horizontal":true,"x":["Alpha","Beta"],"series":[{"name":"Score","data":[42,88]}]}"#,
            r#"{"type":"scatter","xName":"Cost","yName":"Speed","series":[{"name":"Models","points":[{"x":1,"y":10,"label":"Fast"},{"x":5,"y":50,"label":"Big"}]}]}"#,
            r#"{"type":"range","markName":"median","rows":[{"label":"Plan A","low":10,"high":30,"mark":20},{"label":"Plan B","low":15,"high":40}]}"#,
            r#"{"type":"timeline","events":[{"date":"2026-01-01","end":"2026-01-10","label":"Alpha","lane":"Core"},{"date":"2026-02-01","label":"Launch","lane":"Core"}]}"#,
            r#"{"type":"calendar","days":[{"date":"2026-01-05","value":3},{"date":"2026-01-06","value":7}]}"#,
            r#"{"type":"treemap","items":[{"label":"Rust","value":60},{"label":"JS","value":40}]}"#,
        ];
        for src in specs {
            let spec = parse_chart(src).expect(src);
            let (svg, h, hit) = build_plot_svg_with_hit(&spec, 520.0, Some(0), t.surface, &t);
            assert!(svg.contains("<svg"), "svg missing for {src}");
            assert!(hit.datum_count() >= 2, "datum count for {src}");
            let tip = hit.build_tooltip(0, 520.0, h, &t).expect("tooltip");
            assert!(!tip.rows.is_empty(), "tooltip rows for {src}");
        }
    }

    #[test]
    fn compare_svg_dims_same_rows_and_uses_022_best_alpha() {
        let t = SeimeiTheme::default();
        let spec = parse_chart(
            r#"{"type":"compare","columns":["Option A","Option B"],"rows":[{"label":"License","values":["MIT","MIT"]},{"label":"Latency","values":["12ms","45ms"],"best":0}]}"#,
        )
        .unwrap();
        let svg = build_export_svg(&spec, 520.0, &t);
        assert!(svg.contains(r#"fill-opacity="0.22""#));
        assert!(svg.contains(&hsla_hex(t.text_3)));
    }

    #[test]
    fn rich_table_svg_wraps_long_cells_and_preserves_mono_code() {
        let t = SeimeiTheme::default();
        let headers = vec![vec![Inline::Text("Command".into())], vec![Inline::Text("Description".into())]];
        let rows = vec![vec![
            vec![Inline::Code("cargo test --workspace".into())],
            vec![Inline::Text(
                "Runs every offline test across the workspace without touching the user login or phone.".into(),
            )],
        ]];
        let svg = build_rich_table_svg(&headers, &rows, &t);
        assert!(svg.contains("Roboto Mono"));
        assert!(svg.matches("<text").count() > 4, "long description should wrap into multiple <text> lines");
    }
}
