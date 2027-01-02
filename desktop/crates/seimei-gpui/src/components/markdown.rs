//! GPUI Markdown, selectable text, code block, GFM table, file-link, local image, and 2D math renderer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Div, Element, ElementId, Entity, EntityId,
    FocusHandle, FontStyle, FontWeight, GlobalElementId, HighlightStyle, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, RenderImage, SharedString, StrikethroughStyle, StyledText, TextLayout, UnderlineStyle,
    Window, canvas, div, px,
};
use seimei_client::markdown::{Block, Inline, parse_markdown};
use seimei_client::tex::{format_latex, needs_2d_layout, render_latex_svg};
use seimei_client::util;

use crate::app::{SeimeiApp, local_image_api_path};
use crate::assets::Icon;
use crate::components::{charts, floor_char_boundary, plain_inlines, word_range_at};
use crate::runtime::MediaMap;
use crate::state::ActiveSheet;
use crate::theme::{AlphaExt, FONT_MONO, M3Shape, SeimeiTheme, mono_font};

#[derive(Clone)]
struct ActiveTextSelection {
    anchor_key: String,
    anchor_idx: usize,
    focus_key: String,
    focus_idx: usize,
    dragging: bool,
    drag_moved: bool,
    fallback_text: SharedString,
    view_id: EntityId,
}

impl ActiveTextSelection {
    fn single(
        key: &str,
        anchor_idx: usize,
        focus_idx: usize,
        dragging: bool,
        drag_moved: bool,
        fallback_text: &SharedString,
        view_id: EntityId,
    ) -> Self {
        Self {
            anchor_key: key.to_string(),
            anchor_idx,
            focus_key: key.to_string(),
            focus_idx,
            dragging,
            drag_moved,
            fallback_text: fallback_text.clone(),
            view_id,
        }
    }
}

#[derive(Clone)]
struct PaintedTextBlock {
    key: String,
    text: SharedString,
    bounds: Bounds<Pixels>,
    layout: TextLayout,
}

static ACTIVE_SELECTION: OnceLock<Mutex<Option<ActiveTextSelection>>> = OnceLock::new();
static SELECTION_ACTIVE: AtomicBool = AtomicBool::new(false);
static LOCAL_IMG_PREFETCHED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
#[cfg(test)]
static TEST_TEXT_BOUNDS: OnceLock<Mutex<HashMap<String, Bounds<Pixels>>>> = OnceLock::new();

#[cfg(test)]
pub(crate) fn test_text_bounds(key: &str) -> Option<Bounds<Pixels>> {
    TEST_TEXT_BOUNDS.get()?.lock().ok()?.get(key).copied()
}

#[cfg(test)]
pub(crate) fn test_active_selection() -> Option<(String, String)> {
    let g = ACTIVE_SELECTION.get()?.lock().ok()?;
    let sel = g.as_ref()?;
    let txt = selected_text_for(sel)?;
    Some((sel.anchor_key.clone(), txt))
}

#[cfg(test)]
pub(crate) fn test_frame_block_count() -> usize {
    FRAME_BLOCKS.with(|slot| slot.borrow().len())
}

/// Removes a path from the prefetch cache so a failed prefetch can be retried.
/// P1 fix: called when a media prefetch fails.
pub(crate) fn remove_from_prefetched(path: &str) {
    if let Some(set) = LOCAL_IMG_PREFETCHED.get()
        && let Ok(mut s) = set.lock()
    {
        s.remove(path);
    }
}

type MdParseCache = HashMap<(u64, usize, bool), Arc<[Block]>>;
type MathImgEntry = Option<(Arc<RenderImage>, f32, f32)>;
type InlineRunsCache = HashMap<(u64, u32, u32, u32), Arc<BuiltInlines>>;

#[derive(Default)]
struct MathImgLru {
    clock: u64,
    entries: HashMap<(u64, String), (u64, MathImgEntry)>,
}

impl MathImgLru {
    fn get(&mut self, key: &(u64, String)) -> Option<MathImgEntry> {
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.0 = stamp;
        Some(entry.1.clone())
    }

    fn insert(&mut self, key: (u64, String), val: MathImgEntry, cap: usize) -> Option<Arc<RenderImage>> {
        self.clock = self.clock.wrapping_add(1);
        let mut evicted = None;
        if !self.entries.contains_key(&key)
            && self.entries.len() >= cap.max(1)
            && let Some(oldest_key) = self.entries.iter().min_by_key(|(_, (stamp, _))| *stamp).map(|(k, _)| k.clone())
            && let Some((_, old)) = self.entries.remove(&oldest_key)
        {
            evicted = old.map(|(image, _, _)| image);
        }
        if let Some((_, prev)) = self.entries.insert(key, (self.clock, val)) {
            evicted = prev.map(|(image, _, _)| image);
        }
        evicted
    }
}

thread_local! {
    static MD_PARSE_CACHE: RefCell<MdParseCache> = RefCell::new(HashMap::new());
    static MATH_IMG_CACHE: RefCell<MathImgLru> = RefCell::new(MathImgLru::default());
    static INLINE_RUNS_CACHE: RefCell<InlineRunsCache> = RefCell::new(HashMap::new());
    static ROOT_FOCUS: RefCell<Option<FocusHandle>> = const { RefCell::new(None) };
    static FRAME_BLOCKS: RefCell<Vec<PaintedTextBlock>> = const { RefCell::new(Vec::new()) };
    static FRAME_BLOCK_INDEX: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
    static FRAME_RESET_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// Marks the start of a render frame so prepainted selectable blocks rebuild in document order.
pub(crate) fn begin_selection_frame() {
    FRAME_RESET_PENDING.with(|f| f.set(true));
}

/// Zero-size root layer that handles outside-click selection clear and cross-block drag moves once per window.
pub(crate) fn selection_layer() -> Div {
    div().absolute().size_0().child(canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|event: &MouseDownEvent, phase, _window, cx| {
                if phase != DispatchPhase::Capture
                    || event.button != MouseButton::Left
                    || !SELECTION_ACTIVE.load(Ordering::Relaxed)
                {
                    return;
                }
                let over_any = FRAME_BLOCKS.with(|fb| fb.borrow().iter().any(|b| b.bounds.contains(&event.position)));
                if !over_any
                    && let Ok(mut g) = ACTIVE_SELECTION.get_or_init(|| Mutex::new(None)).lock()
                    && let Some(prev) = g.take()
                {
                    SELECTION_ACTIVE.store(false, Ordering::Relaxed);
                    cx.notify(prev.view_id);
                }
            });
            window.on_mouse_event(|event: &MouseMoveEvent, phase, _window, cx| {
                if phase != DispatchPhase::Bubble || !SELECTION_ACTIVE.load(Ordering::Relaxed) {
                    return;
                }
                let slot = ACTIVE_SELECTION.get_or_init(|| Mutex::new(None));
                let mut notify_view = None;
                if let Ok(mut g) = slot.lock()
                    && let Some(sel) = g.as_mut()
                    && sel.dragging
                {
                    if !event.dragging() {
                        sel.dragging = false;
                        notify_view = Some(sel.view_id);
                    } else if let Some((next_key, next_idx)) = FRAME_BLOCKS.with(|fb| {
                        let blocks = fb.borrow();
                        let target = resolve_block_for_point(event.position, &blocks)?;
                        let idx = target.layout.index_for_position(event.position).unwrap_or_else(|i| i);
                        let idx = floor_char_boundary(&target.text, idx);
                        Some((target.key.clone(), idx))
                    }) && (sel.focus_key != next_key || sel.focus_idx != next_idx)
                    {
                        sel.focus_key = next_key;
                        sel.focus_idx = next_idx;
                        if sel.focus_key != sel.anchor_key || sel.focus_idx != sel.anchor_idx {
                            sel.drag_moved = true;
                        }
                        notify_view = Some(sel.view_id);
                    }
                }
                if let Some(view_id) = notify_view {
                    cx.notify(view_id);
                }
            });
        },
    ))
}

fn register_frame_block(key: String, text: SharedString, bounds: Bounds<Pixels>, layout: TextLayout) {
    FRAME_BLOCKS.with(|slot| {
        let mut blocks = slot.borrow_mut();
        FRAME_BLOCK_INDEX.with(|idx_slot| {
            let mut index = idx_slot.borrow_mut();
            if FRAME_RESET_PENDING.with(|f| f.replace(false)) {
                blocks.clear();
                index.clear();
            }
            if let Some(&pos) = index.get(&key)
                && let Some(existing) = blocks.get_mut(pos)
            {
                existing.text = text;
                existing.bounds = bounds;
                existing.layout = layout;
            } else {
                let pos = blocks.len();
                index.insert(key.clone(), pos);
                blocks.push(PaintedTextBlock { key, text, bounds, layout });
            }
        });
    });
}

fn resolve_block_for_point(pos: Point<Pixels>, blocks: &[PaintedTextBlock]) -> Option<&PaintedTextBlock> {
    if let Some(hit) = blocks.iter().find(|b| b.bounds.contains(&pos)) {
        return Some(hit);
    }
    let px_x: f32 = pos.x.into();
    let px_y: f32 = pos.y.into();
    let horiz_dist = |b: &Bounds<Pixels>| -> f32 {
        let l: f32 = b.left().into();
        let r: f32 = b.right().into();
        if px_x < l {
            l - px_x
        } else if px_x > r {
            px_x - r
        } else {
            0.0
        }
    };
    let vert_dist = |b: &Bounds<Pixels>| -> f32 {
        let t: f32 = b.top().into();
        let bot: f32 = b.bottom().into();
        if px_y < t {
            t - px_y
        } else if px_y > bot {
            px_y - bot
        } else {
            0.0
        }
    };
    if let Some(same_row) = blocks
        .iter()
        .filter(|b| vert_dist(&b.bounds) == 0.0)
        .min_by(|a, b| horiz_dist(&a.bounds).total_cmp(&horiz_dist(&b.bounds)))
    {
        return Some(same_row);
    }
    blocks.iter().min_by(|a, b| {
        vert_dist(&a.bounds)
            .total_cmp(&vert_dist(&b.bounds))
            .then_with(|| horiz_dist(&a.bounds).total_cmp(&horiz_dist(&b.bounds)))
    })
}

fn ordered_selection_endpoints(
    sel: &ActiveTextSelection,
    index: &HashMap<String, usize>,
) -> Option<(usize, usize, usize, usize)> {
    let anchor_pos = *index.get(&sel.anchor_key)?;
    let focus_pos = *index.get(&sel.focus_key)?;
    if anchor_pos < focus_pos || (anchor_pos == focus_pos && sel.anchor_idx <= sel.focus_idx) {
        Some((anchor_pos, sel.anchor_idx, focus_pos, sel.focus_idx))
    } else {
        Some((focus_pos, sel.focus_idx, anchor_pos, sel.anchor_idx))
    }
}

fn selected_text_for(sel: &ActiveTextSelection) -> Option<String> {
    if sel.anchor_key == sel.focus_key {
        let from_frame = FRAME_BLOCKS.with(|slot| {
            let blocks = slot.borrow();
            let pos = FRAME_BLOCK_INDEX.with(|idx| idx.borrow().get(&sel.anchor_key).copied())?;
            let b = blocks.get(pos)?;
            let a = floor_char_boundary(&b.text, sel.anchor_idx.min(sel.focus_idx));
            let c = floor_char_boundary(&b.text, sel.anchor_idx.max(sel.focus_idx));
            (a < c).then(|| b.text[a..c].to_string())
        });
        if from_frame.is_some() {
            return from_frame;
        }
        let a = floor_char_boundary(&sel.fallback_text, sel.anchor_idx.min(sel.focus_idx));
        let b = floor_char_boundary(&sel.fallback_text, sel.anchor_idx.max(sel.focus_idx));
        return (a < b).then(|| sel.fallback_text[a..b].to_string());
    }
    FRAME_BLOCKS.with(|slot| {
        let blocks = slot.borrow();
        let (start_pos, start_idx, end_pos, end_idx) =
            FRAME_BLOCK_INDEX.with(|idx| ordered_selection_endpoints(sel, &idx.borrow()))?;
        let mut parts: Vec<&str> = Vec::with_capacity(end_pos - start_pos + 1);
        for (i, block) in blocks.iter().enumerate().take(end_pos + 1).skip(start_pos) {
            let (a, b) = if i == start_pos && i == end_pos {
                (floor_char_boundary(&block.text, start_idx), floor_char_boundary(&block.text, end_idx))
            } else if i == start_pos {
                (floor_char_boundary(&block.text, start_idx), block.text.len())
            } else if i == end_pos {
                (0, floor_char_boundary(&block.text, end_idx))
            } else {
                (0, block.text.len())
            };
            if a < b {
                parts.push(&block.text[a..b]);
            }
        }
        (!parts.is_empty()).then(|| parts.join("\n"))
    })
}

/// Records the root window focus handle so starting a text drag blurs focused inputs without dropping root key routing.
pub(crate) fn set_root_focus(handle: FocusHandle) {
    ROOT_FOCUS.with(|slot| *slot.borrow_mut() = Some(handle));
}

pub(crate) fn is_copy_shortcut(ev: &KeyDownEvent) -> bool {
    let m = ev.keystroke.modifiers;
    !m.alt && (m.control || m.platform) && ev.keystroke.key.eq_ignore_ascii_case("c")
}

/// Copies the active non-input selection to the OS clipboard and returns true if text was copied.
pub(crate) fn copy_active_selection(cx: &App) -> bool {
    let copied = ACTIVE_SELECTION.get().and_then(|slot| {
        let g = slot.lock().ok()?;
        let sel = g.as_ref()?;
        selected_text_for(sel)
    });
    if let Some(txt) = copied {
        crate::app::chat_actions::write_clipboard_text(txt, cx);
        true
    } else {
        false
    }
}

/// Clears any active non-input selection and returns true if one was cleared.
pub(crate) fn clear_active_selection() -> bool {
    if !SELECTION_ACTIVE.load(Ordering::Relaxed) {
        return false;
    }
    if let Some(slot) = ACTIVE_SELECTION.get()
        && let Ok(mut g) = slot.lock()
        && g.take().is_some()
    {
        SELECTION_ACTIVE.store(false, Ordering::Relaxed);
        true
    } else {
        false
    }
}

pub(crate) fn render_selectable_text(
    text: impl Into<SharedString>,
    key: impl Into<String>,
    selection_color: Hsla,
) -> AnyElement {
    let raw_text: SharedString = text.into();
    let styled = StyledText::new(raw_text.clone());
    render_selectable_styled(raw_text, styled, key, selection_color)
}

pub(crate) fn render_selectable_styled(
    raw_text: SharedString,
    text: StyledText,
    key: impl Into<String>,
    selection_color: Hsla,
) -> AnyElement {
    // Wrap in a flex-col container so Taffy always invokes StyledText layout measurement before paint.
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(SelectableStyledText::plain(key.into(), raw_text, text, gpui::transparent_black(), selection_color))
        .into_any_element()
}

/// Clears markdown parse, inline-run, prefetch, and math raster caches and returns evicted math `RenderImage`s.
pub(crate) fn clear_caches() -> Vec<Arc<RenderImage>> {
    MD_PARSE_CACHE.with(|c| c.borrow_mut().clear());
    INLINE_RUNS_CACHE.with(|c| c.borrow_mut().clear());
    let mut images = Vec::new();
    MATH_IMG_CACHE.with(|c| {
        for (_, (_, entry)) in std::mem::take(&mut c.borrow_mut().entries) {
            if let Some((img, _, _)) = entry {
                images.push(img);
            }
        }
    });
    if let Some(set) = LOCAL_IMG_PREFETCHED.get()
        && let Ok(mut s) = set.lock()
    {
        s.clear();
    }
    if let Some(sel) = ACTIVE_SELECTION.get()
        && let Ok(mut s) = sel.lock()
    {
        *s = None;
    }
    SELECTION_ACTIVE.store(false, Ordering::Relaxed);
    FRAME_BLOCKS.with(|slot| slot.borrow_mut().clear());
    FRAME_BLOCK_INDEX.with(|slot| slot.borrow_mut().clear());
    images
}

fn hsla_bits(c: Hsla) -> u32 {
    let ra = gpui::hsla_to_rgba(c);
    let mut h = DefaultHasher::new();
    ra.color.red.to_bits().hash(&mut h);
    ra.color.green.to_bits().hash(&mut h);
    ra.color.blue.to_bits().hash(&mut h);
    ra.alpha.to_bits().hash(&mut h);
    h.finish() as u32
}

fn cached_parse_markdown(src: &str, live: bool) -> Arc<[Block]> {
    if live {
        return parse_markdown(src, true).into();
    }
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
    let key = (h.finish(), src.len(), live);
    MD_PARSE_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        if let Some(hit) = map.get(&key) {
            return hit.clone();
        }
        let blocks: Arc<[Block]> = parse_markdown(src, live).into();
        if map.len() >= 512 {
            map.clear();
        }
        map.insert(key, blocks.clone());
        blocks
    })
}

pub fn render_markdown(
    src: &str,
    live: bool,
    id_prefix: &str,
    theme: &SeimeiTheme,
    media: &MediaMap,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let blocks = cached_parse_markdown(src, live);
    let mut root = div().w_full().min_w_0().flex().flex_col().gap(px(10.0));
    for (idx, block) in blocks.iter().enumerate() {
        root = root.child(render_block(block, &format!("{id_prefix}-b{idx}"), theme.text, theme, media, live, cx));
    }
    root
}

fn render_block(
    block: &Block,
    key: &str,
    base_color: Hsla,
    t: &SeimeiTheme,
    media: &MediaMap,
    live: bool,
    cx: &mut Context<SeimeiApp>,
) -> AnyElement {
    match block {
        Block::Heading { level, content } => {
            let (sz, lh) = match level {
                1 => (22.0, 28.0),
                2 => (18.0, 24.0),
                _ => (16.0, 22.0),
            };
            render_inlines(content, key, sz, lh, FontWeight::SEMIBOLD, base_color, t, media, live, cx)
                .mt(px(6.0))
                .into_any_element()
        }
        Block::Paragraph(inlines) => {
            if let [Inline::Math(tex)] = inlines.as_slice()
                && needs_2d_layout(tex)
            {
                return render_display_math(tex, key, base_color, t).into_any_element();
            }
            render_inlines(inlines, key, 16.0, 24.0, FontWeight::NORMAL, base_color, t, media, live, cx)
                .into_any_element()
        }
        Block::CodeBlock { lang, code } => render_code_block(lang, code, key, t, cx).into_any_element(),
        Block::DisplayMath { tex, pending } => {
            if *pending {
                div().w_full().max_w(px(560.0)).h(px(180.0)).rounded(px(M3Shape::LG)).bg(t.container).into_any_element()
            } else {
                render_display_math(tex, key, base_color, t).into_any_element()
            }
        }
        Block::Chart { src, pending } => {
            if *pending {
                div().w_full().max_w(px(560.0)).h(px(180.0)).rounded(px(M3Shape::LG)).bg(t.container).into_any_element()
            } else {
                charts::render_chart_block(src, key, 560.0, false, t, cx)
            }
        }
        Block::Blockquote(inner) => {
            let mut q = div()
                .w_full()
                .min_w_0()
                .pl(px(14.0))
                .py(px(2.0))
                .border_l_2()
                .border_color(t.outline)
                .flex()
                .flex_col()
                .gap(px(6.0));
            for (i, b) in inner.iter().enumerate() {
                q = q.child(render_block(b, &format!("{key}-q{i}"), t.text_2, t, media, live, cx));
            }
            q.into_any_element()
        }
        Block::List { ordered, start, items } => {
            let mut list = div().w_full().min_w_0().pl(px(20.0)).flex().flex_col().gap(px(4.0));
            for (idx, blocks) in items.iter().enumerate() {
                let bullet = if *ordered { format!("{}.", start + idx) } else { "\u{2022}".into() };
                let mut body = div().flex_1().min_w_0().flex().flex_col().gap(px(4.0));
                for (bi, b) in blocks.iter().enumerate() {
                    body = body.child(render_block(b, &format!("{key}-li{idx}-{bi}"), base_color, t, media, live, cx));
                }
                list = list.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(15.0))
                                .line_height(px(24.0))
                                .text_color(base_color)
                                .child(bullet),
                        )
                        .child(body),
                );
            }
            list.into_any_element()
        }
        Block::Table { headers, rows } => render_table(headers, rows, key, t, media, live, cx).into_any_element(),
        Block::Rule => div().w_full().h(px(1.0)).my(px(6.0)).bg(t.container_high).into_any_element(),
    }
}

fn render_display_math(tex: &str, key: &str, color: Hsla, t: &SeimeiTheme) -> gpui::Stateful<Div> {
    let hex = charts::hsla_hex(color);
    let mut h = DefaultHasher::new();
    tex.hash(&mut h);
    let cached = MATH_IMG_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        let cache_key = (h.finish(), hex.clone());
        if let Some(hit) = map.get(&cache_key) {
            return hit.clone();
        }
        let img = render_latex_svg(tex, true, &hex, 18.0).and_then(|ms| charts::rasterize_svg_uncached(&ms.svg, 2.0));
        if let Some(evicted) = map.insert(cache_key, img.clone(), 64) {
            crate::memory::queue_drop_render_image(evicted);
        }
        img
    });
    if let Some((render_img, w, h)) = cached {
        return div()
            .id(ElementId::Name(SharedString::from(format!("math-scroll-{key}"))))
            .w_full()
            .py(px(6.0))
            .overflow_x_scroll()
            .child(div().min_w_full().flex().justify_center().child(gpui::img(render_img).w(px(w)).h(px(h))));
    }

    // Fallback: keep raw source selectable in monospace when LaTeX cannot typeset.
    let shared_tex = SharedString::from(tex.to_string());
    div()
        .id(ElementId::Name(SharedString::from(format!("math-scroll-{key}"))))
        .w_full()
        .py(px(6.0))
        .overflow_x_scroll()
        .flex()
        .flex_col()
        .font(mono_font())
        .text_size(px(14.0))
        .line_height(px(22.0))
        .text_color(t.text_2)
        .child(SelectableStyledText::plain(
            format!("math-txt-{key}"),
            shared_tex.clone(),
            StyledText::new(shared_tex),
            t.container_high,
            t.primary.with_alpha(0.30),
        ))
}

fn render_code_block(lang: &str, code: &str, key: &str, t: &SeimeiTheme, cx: &mut Context<SeimeiApp>) -> Div {
    let shared_code = SharedString::from(code.to_string());
    let code_copy = shared_code.clone();
    let flash_key = format!("copy-code-{key}");
    let flash_key_click = flash_key.clone();
    let copy_btn = charts::card_tool_btn(
        ElementId::Name(SharedString::from(format!("copy-code-{key}"))),
        Icon::Copy,
        "Copy code",
        Some(&flash_key),
        charts::ToolBtnSlot::Solo,
        t,
    )
    .on_click(cx.listener(move |_app, _, _, cx| {
        cx.stop_propagation();
        crate::app::chat_actions::write_clipboard_text(code_copy.to_string(), cx);
        charts::trigger_tool_flash(flash_key_click.clone(), "Copied", true, cx);
    }));

    let selectable_code = SelectableStyledText::plain(
        format!("code-txt-{key}"),
        shared_code.clone(),
        StyledText::new(shared_code),
        t.container_high,
        t.primary.with_alpha(0.30),
    );

    let code_scroll =
        div().id(ElementId::Name(SharedString::from(format!("code-scroll-{key}")))).w_full().overflow_x_scroll().child(
            div()
                .min_w_full()
                .px(px(14.0))
                .pt(px(if lang.is_empty() { 12.0 } else { 2.0 }))
                .pb(px(12.0))
                .flex()
                .flex_col()
                .whitespace_nowrap()
                .font(mono_font())
                .text_size(px(13.0))
                .line_height(px(21.0))
                .text_color(t.text_2)
                .child(selectable_code),
        );

    if lang.is_empty() {
        let grp = SharedString::from(format!("code-grp-{key}"));
        let flashing = charts::is_tool_flashing(&flash_key);
        let float_wrap = div()
            .absolute()
            .top(px(8.0))
            .right(px(8.0))
            .when(!flashing, |d| d.opacity(0.0).group_hover(grp.clone(), |s| s.opacity(1.0)))
            .child(copy_btn);
        div()
            .group(grp)
            .relative()
            .w_full()
            .rounded(px(M3Shape::LG))
            .bg(t.surface_lowest)
            .overflow_hidden()
            .child(code_scroll)
            .child(float_wrap)
    } else {
        div()
            .w_full()
            .rounded(px(M3Shape::LG))
            .bg(t.surface_lowest)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font(mono_font()).text_size(px(11.0)).text_color(t.text_3).child(lang.to_string()))
                    .child(copy_btn),
            )
            .child(code_scroll)
    }
}

fn render_table(
    headers: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    key: &str,
    t: &SeimeiTheme,
    media: &MediaMap,
    live: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let cols = headers.len().max(1);
    let plain_headers: Arc<[String]> = headers.iter().map(|h| plain_inlines(h)).collect::<Vec<_>>().into();
    let plain_rows: Arc<[Vec<String>]> = rows
        .iter()
        .map(|r| (0..cols).map(|ci| r.get(ci).map(|c| plain_inlines(c)).unwrap_or_default()).collect())
        .collect::<Vec<_>>()
        .into();
    let col_widths = charts::natural_table_column_widths(&plain_headers, &plain_rows, 1.0);
    let total_w: f32 = col_widths.iter().sum();

    let rich_headers: Arc<[Vec<Inline>]> = headers.to_vec().into();
    let rich_rows: Arc<[Vec<Vec<Inline>>]> = rows.to_vec().into();
    let rich_headers_copy = rich_headers.clone();
    let rich_rows_copy = rich_rows.clone();
    let theme_copy = t.clone();
    let flash_key = format!("tbl-cp-{key}");
    let flash_key_click = flash_key.clone();

    let plain_headers_exp = plain_headers.clone();
    let plain_rows_exp = plain_rows.clone();

    // `.table-head` sits outside and above `.table`, ordered `[Copy, Expand]` (P2-D02).
    let table_head = div()
        .w_full()
        .min_h(px(34.0))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(2.0))
        .child(
            charts::card_tool_btn(
                ElementId::Name(SharedString::from(format!("tbl-cp-{key}"))),
                Icon::Copy,
                "Copy table",
                Some(&flash_key),
                charts::ToolBtnSlot::First,
                t,
            )
            .on_click(cx.listener(move |_app, _, _, cx| {
                cx.stop_propagation();
                // Build wrapped 2x PNG SVG lazily on click (P3-D04).
                let svg = charts::build_rich_table_svg(&rich_headers_copy, &rich_rows_copy, &theme_copy);
                let (label, ok) = charts::copy_svg_as_png_2x_outcome(&svg, Some("table"));
                charts::trigger_tool_flash(flash_key_click.clone(), label, ok, cx);
            })),
        )
        .child(
            charts::card_tool_btn(
                ElementId::Name(SharedString::from(format!("tbl-exp-{key}"))),
                Icon::Expand,
                "Expand table",
                None,
                charts::ToolBtnSlot::Last,
                t,
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                charts::store_rich_table(&plain_headers_exp, &plain_rows_exp, rich_headers.clone(), rich_rows.clone());
                app.state.sheet = Some(ActiveSheet::TableOverlay {
                    headers: plain_headers_exp.clone(),
                    rows: plain_rows_exp.clone(),
                    zoom_pct: 100,
                });
                cx.notify();
            })),
        );

    let mut grid = div().min_w_full().w(px(total_w)).flex().flex_col();

    let mut hdr_row = div().w_full().flex();
    for (ci, cell) in headers.iter().enumerate() {
        hdr_row =
            hdr_row.child(div().flex_1().min_w(px(col_widths[ci])).px(px(12.0)).py(px(8.0)).whitespace_nowrap().child(
                render_inlines(
                    cell,
                    &format!("{key}-th{ci}"),
                    14.0,
                    20.0,
                    FontWeight::SEMIBOLD,
                    t.text_2,
                    t,
                    media,
                    live,
                    cx,
                ),
            ));
    }
    grid = grid.child(hdr_row);

    for (ri, row) in rows.iter().enumerate() {
        let mut r_el = div().w_full().border_t_1().border_color(t.container_highest).flex();
        for (ci, cw) in col_widths.iter().enumerate().take(cols) {
            let empty = Vec::new();
            let cell = row.get(ci).unwrap_or(&empty);
            r_el = r_el.child(div().flex_1().min_w(px(*cw)).px(px(12.0)).py(px(8.0)).child(render_inlines(
                cell,
                &format!("{key}-r{ri}c{ci}"),
                14.0,
                20.0,
                FontWeight::NORMAL,
                t.text,
                t,
                media,
                live,
                cx,
            )));
        }
        grid = grid.child(r_el);
    }

    let table_box = div()
        .id(ElementId::Name(SharedString::from(format!("tbl-scroll-{key}"))))
        .w_full()
        .rounded(px(M3Shape::LG))
        .bg(t.container)
        .overflow_x_scroll()
        .child(grid);

    div().w_full().flex().flex_col().gap(px(4.0)).child(table_head).child(table_box)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LinkAction {
    Web(String),
    File { path: String, start: usize, end: usize },
}

#[derive(Clone, Copy, Default)]
struct StyleFrame {
    bold: bool,
    italic: bool,
    strike: bool,
    in_link: bool,
}

impl StyleFrame {
    fn is_plain(self) -> bool {
        !self.bold && !self.italic && !self.strike && !self.in_link
    }

    fn to_highlight(self, strike_color: Hsla, primary: Hsla) -> HighlightStyle {
        HighlightStyle {
            color: self.in_link.then_some(primary),
            font_weight: self.bold.then_some(FontWeight::SEMIBOLD),
            font_style: self.italic.then_some(FontStyle::Italic),
            strikethrough: self.strike.then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: Some(if self.in_link { primary } else { strike_color }),
            }),
            underline: self.in_link.then_some(UnderlineStyle { thickness: px(1.0), color: Some(primary), wavy: false }),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug)]
struct BuiltInlines {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    font_overrides: Vec<(Range<usize>, SharedString)>,
    links: Vec<(Range<usize>, LinkAction)>,
    code_ranges: Vec<Range<usize>>,
}

struct BuiltInlinesMut {
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    font_overrides: Vec<(Range<usize>, SharedString)>,
    links: Vec<(Range<usize>, LinkAction)>,
    code_ranges: Vec<Range<usize>>,
}

#[cfg(test)]
fn cached_build_inline_runs(inlines: &[Inline], base_color: Hsla, t: &SeimeiTheme) -> Arc<BuiltInlines> {
    cached_build_inline_runs_with_live(inlines, base_color, t, false)
}

fn cached_build_inline_runs_with_live(
    inlines: &[Inline],
    base_color: Hsla,
    t: &SeimeiTheme,
    live: bool,
) -> Arc<BuiltInlines> {
    if live {
        return Arc::new(build_inline_runs(inlines, base_color, t));
    }
    let mut h = DefaultHasher::new();
    inlines.hash(&mut h);
    let key = (h.finish(), hsla_bits(base_color), hsla_bits(t.primary), hsla_bits(t.text));
    INLINE_RUNS_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        if let Some(hit) = map.get(&key) {
            return hit.clone();
        }
        let built = Arc::new(build_inline_runs(inlines, base_color, t));
        if map.len() >= 1024 {
            map.clear();
        }
        map.insert(key, built.clone());
        built
    })
}

fn build_inline_runs(inlines: &[Inline], base_color: Hsla, t: &SeimeiTheme) -> BuiltInlines {
    let mut out = BuiltInlinesMut {
        text: String::new(),
        highlights: Vec::new(),
        font_overrides: Vec::new(),
        links: Vec::new(),
        code_ranges: Vec::new(),
    };
    push_inline_runs(inlines, StyleFrame::default(), base_color, t, &mut out);
    BuiltInlines {
        text: SharedString::from(out.text),
        highlights: out.highlights,
        font_overrides: out.font_overrides,
        links: out.links,
        code_ranges: out.code_ranges,
    }
}

fn push_inline_runs(
    inlines: &[Inline],
    frame: StyleFrame,
    base_color: Hsla,
    t: &SeimeiTheme,
    out: &mut BuiltInlinesMut,
) {
    for item in inlines {
        match item {
            Inline::Text(s) => {
                if s.is_empty() {
                    continue;
                }
                let start = out.text.len();
                out.text.push_str(s);
                let end = out.text.len();
                if !frame.is_plain() {
                    out.highlights.push((start..end, frame.to_highlight(base_color, t.primary)));
                }
            }
            Inline::Strong(inner) => {
                push_inline_runs(inner, StyleFrame { bold: true, ..frame }, base_color, t, out);
            }
            Inline::Em(inner) => {
                push_inline_runs(inner, StyleFrame { italic: true, ..frame }, base_color, t, out);
            }
            Inline::Strike(inner) => {
                push_inline_runs(inner, StyleFrame { strike: true, ..frame }, base_color, t, out);
            }
            Inline::Code(code) => {
                if code.is_empty() {
                    continue;
                }
                let start = out.text.len();
                out.text.push_str(code);
                let end = out.text.len();
                let mut hl = frame.to_highlight(t.text, t.primary);
                if !frame.in_link {
                    hl.color = Some(t.text);
                }
                // Background is painted as a rounded 6px pill in SelectableStyledText::paint.
                out.highlights.push((start..end, hl));
                out.font_overrides.push((start..end, SharedString::from(FONT_MONO)));
                out.code_ranges.push(start..end);
            }
            Inline::Math(tex) => {
                let formatted = format_latex(tex);
                if formatted.is_empty() {
                    continue;
                }
                let start = out.text.len();
                out.text.push_str(&formatted);
                let end = out.text.len();
                if !frame.is_plain() {
                    out.highlights.push((start..end, frame.to_highlight(base_color, t.primary)));
                }
            }
            Inline::Link { label, url } => {
                let start = out.text.len();
                push_inline_runs(label, StyleFrame { in_link: true, ..frame }, base_color, t, out);
                let end = out.text.len();
                if start < end {
                    out.links.push((start..end, LinkAction::Web(url.clone())));
                }
            }
            Inline::FileLink { label, path, start: lstart, end: lend } => {
                if label.is_empty() {
                    continue;
                }
                let start = out.text.len();
                out.text.push_str(label);
                let end = out.text.len();
                let mut hl = frame.to_highlight(t.primary, t.primary);
                hl.color = Some(t.primary);
                hl.underline = None;
                out.highlights.push((start..end, hl));
                out.font_overrides.push((start..end, SharedString::from(FONT_MONO)));
                out.code_ranges.push(start..end);
                out.links.push((start..end, LinkAction::File { path: path.clone(), start: *lstart, end: *lend }));
            }
            Inline::LocalImage { alt, path } => {
                let fallback = if alt.is_empty() { path } else { alt };
                if fallback.is_empty() {
                    continue;
                }
                let start = out.text.len();
                out.text.push_str(fallback);
                let end = out.text.len();
                if !frame.is_plain() {
                    out.highlights.push((start..end, frame.to_highlight(base_color, t.primary)));
                }
            }
        }
    }
}

// ---------- SelectableStyledText: drag selection + Ctrl/Cmd+C + clickable inline links ----------

fn selection_range_for(key: &str, text: &str) -> Option<Range<usize>> {
    if !SELECTION_ACTIVE.load(Ordering::Relaxed) {
        return None;
    }
    let slot = ACTIVE_SELECTION.get_or_init(|| Mutex::new(None));
    let g = slot.lock().ok()?;
    let sel = g.as_ref()?;
    if sel.anchor_key == sel.focus_key {
        if sel.anchor_key != key {
            return None;
        }
        let a = floor_char_boundary(text, sel.anchor_idx);
        let b = floor_char_boundary(text, sel.focus_idx);
        return if a == b {
            None
        } else if a < b {
            Some(a..b)
        } else {
            Some(b..a)
        };
    }
    FRAME_BLOCK_INDEX.with(|idx| {
        let index = idx.borrow();
        let (start_pos, start_idx, end_pos, end_idx) = ordered_selection_endpoints(sel, &index)?;
        let my_pos = *index.get(key)?;
        if my_pos < start_pos || my_pos > end_pos {
            return None;
        }
        let (a, b) = if my_pos == start_pos && my_pos == end_pos {
            (floor_char_boundary(text, start_idx), floor_char_boundary(text, end_idx))
        } else if my_pos == start_pos {
            (floor_char_boundary(text, start_idx), text.len())
        } else if my_pos == end_pos {
            (0, floor_char_boundary(text, end_idx))
        } else {
            (0, text.len())
        };
        (a < b).then_some(a..b)
    })
}

struct SelectableStyledText {
    key: String,
    raw_text: SharedString,
    text: StyledText,
    links: Vec<(Range<usize>, LinkAction)>,
    code_ranges: Vec<Range<usize>>,
    code_bg: Hsla,
    app_entity: Option<Entity<SeimeiApp>>,
    selection_color: Hsla,
}

impl SelectableStyledText {
    fn plain(key: String, raw_text: SharedString, text: StyledText, code_bg: Hsla, selection_color: Hsla) -> Self {
        Self {
            key,
            raw_text,
            text,
            links: Vec::new(),
            code_ranges: Vec::new(),
            code_bg,
            app_entity: None,
            selection_color,
        }
    }
}

impl IntoElement for SelectableStyledText {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SelectableStyledText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(SharedString::from(format!("sel-txt-{}", self.key))))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        #[cfg(test)]
        if let Ok(mut map) = TEST_TEXT_BOUNDS.get_or_init(|| Mutex::new(HashMap::new())).lock() {
            map.insert(self.key.clone(), bounds);
        }
        self.text.prepaint(None, inspector_id, bounds, state, window, cx);
        register_frame_block(self.key.clone(), self.raw_text.clone(), bounds, self.text.layout().clone());
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let text_layout = self.text.layout().clone();
        let current_view = window.current_view();

        // Skip painting and hit-testing if layout measurement was bypassed (e.g. collapsed/unlaid-out node).
        if text_layout.paint_background(window, cx).is_err() {
            return;
        }

        // Paint rounded 6px pills behind inline code and file-link spans (matching web/style.css:1551).
        if !self.code_ranges.is_empty() {
            let line_h = text_layout.line_height();
            let bounds = text_layout.bounds();
            let pad_x = px(2.5);
            let inset_y = px(2.0);
            for layout in text_layout.line_layouts() {
                for range in &self.code_ranges {
                    for rect in layout.selection_bounds(range.clone(), line_h) {
                        let pill_h = (rect.size.height.max(line_h) - inset_y * 2.0).max(px(14.0));
                        let origin = gpui::point(
                            bounds.origin.x + rect.origin.x - pad_x,
                            bounds.origin.y + rect.origin.y + inset_y,
                        );
                        window.paint_quad(
                            PaintQuad::new(Bounds::new(origin, gpui::size(rect.size.width + pad_x * 2.0, pill_h)))
                                .background(self.code_bg)
                                .corner_radii(px(6.0)),
                        );
                    }
                }
            }
        }

        let sel_range = selection_range_for(&self.key, &self.raw_text);
        if let Some(ref range) = sel_range {
            let line_h = text_layout.line_height();
            let bounds = text_layout.bounds();
            for layout in text_layout.line_layouts() {
                for rect in layout.selection_bounds(range.clone(), line_h) {
                    let w = if rect.size.width <= px(0.0) { px(4.0) } else { rect.size.width };
                    window.paint_quad(
                        PaintQuad::new(Bounds::new(
                            bounds.origin + rect.origin,
                            gpui::size(w, rect.size.height.max(line_h)),
                        ))
                        .background(self.selection_color),
                    );
                }
            }
        }

        let _ = text_layout.paint_foreground(window, cx);

        // Set pointer over links, I-beam everywhere else on selectable Markdown text.
        // Only query pointer position when links exist so static paragraphs do not bust GPUI's view cache on mouse move.
        let over_link = !self.links.is_empty() && {
            let mouse_pos = window.mouse_position();
            text_layout
                .index_for_position(mouse_pos)
                .ok()
                .is_some_and(|ix| self.links.iter().any(|(r, _)| r.contains(&ix)))
        };
        window.set_cursor_style(if over_link { CursorStyle::PointingHand } else { CursorStyle::IBeam }, hitbox);

        // Start selection (or prepare click on link) on mouse down.
        // Outside-click clearing and cross-block drag moves are handled once per window in `selection_layer()`.
        let key_down = self.key.clone();
        let raw_down = self.raw_text.clone();
        let layout_down = text_layout.clone();
        let hitbox_down = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hitbox_down.is_hovered(window) {
                return;
            }
            if let Some(rf) = ROOT_FOCUS.with(|slot| slot.borrow().clone()) {
                window.focus(&rf, cx);
            }
            let idx = layout_down.index_for_position(event.position).unwrap_or_else(|i| i);
            let idx = floor_char_boundary(&raw_down, idx);
            let slot = ACTIVE_SELECTION.get_or_init(|| Mutex::new(None));
            if let Ok(mut g) = slot.lock() {
                if event.click_count >= 3 {
                    *g = Some(ActiveTextSelection::single(
                        &key_down,
                        0,
                        raw_down.len(),
                        false,
                        true,
                        &raw_down,
                        current_view,
                    ));
                } else if event.click_count == 2 {
                    let wr = word_range_at(&raw_down, idx);
                    *g = Some(ActiveTextSelection::single(
                        &key_down,
                        wr.start,
                        wr.end,
                        false,
                        true,
                        &raw_down,
                        current_view,
                    ));
                } else if event.modifiers.shift
                    && let Some(existing) = g.as_mut()
                {
                    existing.focus_key = key_down.clone();
                    existing.focus_idx = idx;
                    existing.dragging = true;
                    existing.drag_moved = true;
                    existing.view_id = current_view;
                } else {
                    *g = Some(ActiveTextSelection::single(&key_down, idx, idx, true, false, &raw_down, current_view));
                }
                SELECTION_ACTIVE.store(true, Ordering::Relaxed);
            }
            cx.notify(current_view);
        });

        // Finish selection; if no drag occurred inside a link range, open the link.
        let key_up = self.key.clone();
        let layout_up = text_layout;
        let hitbox_up = hitbox.clone();
        let links_up = std::mem::take(&mut self.links);
        let app_up = self.app_entity.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || (!SELECTION_ACTIVE.load(Ordering::Relaxed) && links_up.is_empty())
            {
                return;
            }
            let slot = ACTIVE_SELECTION.get_or_init(|| Mutex::new(None));
            let mut click_anchor = None;
            let mut changed = false;
            let mut suppress_parent_click = false;
            if let Ok(mut g) = slot.lock()
                && let Some(sel) = g.as_mut()
            {
                if sel.dragging && (sel.focus_key == key_up || sel.anchor_key == key_up) {
                    sel.dragging = false;
                    if !sel.drag_moved && sel.anchor_key == sel.focus_key && sel.anchor_idx == sel.focus_idx {
                        if sel.anchor_key == key_up {
                            click_anchor = Some(sel.anchor_idx);
                        }
                        *g = None;
                        SELECTION_ACTIVE.store(false, Ordering::Relaxed);
                    } else {
                        suppress_parent_click = true;
                    }
                    changed = true;
                } else if !sel.dragging
                    && sel.drag_moved
                    && (sel.focus_key == key_up || sel.anchor_key == key_up)
                    && hitbox_up.is_hovered(window)
                {
                    suppress_parent_click = true;
                }
            }
            if let Some(down_ix) = click_anchor
                && !links_up.is_empty()
                && let Ok(up_ix) = layout_up.index_for_position(event.position)
            {
                for (range, action) in &links_up {
                    if range.contains(&down_ix) && range.contains(&up_ix) {
                        suppress_parent_click = true;
                        match action {
                            LinkAction::Web(url) => {
                                if let Some(link) = crate::views::parse_seimei_deep_link(url) {
                                    if let Some(ref app_entity) = app_up {
                                        app_entity.update(cx, |app, cx| {
                                            app.open_deep_link(link, cx);
                                        });
                                    }
                                } else {
                                    let _ = util::open(url);
                                }
                            }
                            LinkAction::File { path, start, end } => {
                                if let Some(ref app_entity) = app_up {
                                    let p = path.clone();
                                    let (s, e) = (*start, *end);
                                    app_entity.update(cx, |app, cx| {
                                        app.open_local_file(p, s, e, cx);
                                    });
                                }
                            }
                        }
                        break;
                    }
                }
            }
            if suppress_parent_click {
                cx.stop_propagation();
            }
            if changed {
                cx.notify(current_view);
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_styled_segment(
    segment: &[Inline],
    seg_key: &str,
    size: f32,
    lh: f32,
    weight: FontWeight,
    color: Hsla,
    t: &SeimeiTheme,
    live: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let built = cached_build_inline_runs_with_live(segment, color, t, live);
    let wrap = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .text_size(px(size))
        .line_height(px(lh))
        .font_weight(weight)
        .text_color(color);
    if built.text.is_empty() {
        return wrap;
    }

    let raw_text = built.text.clone();
    let mut styled = StyledText::new(raw_text.clone());
    if !built.highlights.is_empty() {
        styled = styled.with_highlights(built.highlights.clone());
    }
    if !built.font_overrides.is_empty() {
        styled = styled.with_font_family_overrides(built.font_overrides.clone());
    }

    let app_entity = (!built.links.is_empty()).then(|| cx.entity().clone());
    wrap.child(SelectableStyledText {
        key: seg_key.to_string(),
        raw_text,
        text: styled,
        links: built.links.clone(),
        code_ranges: built.code_ranges.clone(),
        code_bg: t.container_high,
        app_entity,
        selection_color: t.primary.with_alpha(0.30),
    })
}

fn render_local_image(
    alt: &str,
    path: &str,
    img_key: &str,
    t: &SeimeiTheme,
    media: &MediaMap,
    cx: &mut Context<SeimeiApp>,
) -> AnyElement {
    let api_path = local_image_api_path(path);
    if let Some(disk_path) = media.get(&api_path) {
        let open_path = api_path.clone();
        div()
            .id(ElementId::Name(SharedString::from(format!("limg-{img_key}"))))
            .max_w(px(340.0))
            .max_h(px(280.0))
            .my(px(4.0))
            .rounded(px(M3Shape::MD))
            .bg(t.surface_lowest)
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.open_lightbox(open_path.clone(), None, cx);
            }))
            .child(
                gpui::img(disk_path)
                    .max_w(px(340.0))
                    .max_h(px(280.0))
                    .rounded(px(M3Shape::MD))
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element()
    } else {
        // Trigger a one-shot prefetch if this inline image was not prefetched during history load.
        let should_fetch =
            LOCAL_IMG_PREFETCHED.get_or_init(|| Mutex::new(HashSet::new())).lock().is_ok_and(|mut set| {
                if set.len() >= 512 {
                    set.clear();
                }
                set.insert(api_path.clone())
            });
        if should_fetch {
            let prefetch_path = api_path.clone();
            cx.spawn(async move |weak, cx| {
                let _ = weak.update(cx, |app, cx| app.prefetch_media(vec![prefetch_path], cx));
            })
            .detach();
        }
        let open_path = api_path;
        let label = if alt.is_empty() { path.rsplit('/').next().unwrap_or(path).to_string() } else { alt.to_string() };
        div()
            .id(ElementId::Name(SharedString::from(format!("limg-{img_key}"))))
            .max_w(px(340.0))
            .my(px(4.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(M3Shape::MD))
            .bg(t.surface_lowest)
            .border_1()
            .border_color(t.container_highest)
            .text_size(px(13.0))
            .text_color(t.text_2)
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.open_lightbox(open_path.clone(), None, cx);
            }))
            .child(label)
            .into_any_element()
    }
}

/// Renders inline runs in true wrapping flow with drag selection and clickable inline links.
#[allow(clippy::too_many_arguments)]
fn render_inlines(
    inlines: &[Inline],
    key: &str,
    size: f32,
    lh: f32,
    weight: FontWeight,
    color: Hsla,
    t: &SeimeiTheme,
    media: &MediaMap,
    live: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let has_images = inlines.iter().any(|i| matches!(i, Inline::LocalImage { .. }));
    if !has_images {
        return render_styled_segment(inlines, key, size, lh, weight, color, t, live, cx);
    }

    let mut col = div().w_full().flex().flex_col().gap(px(6.0));
    let mut seg_start = 0;
    let mut seg_idx = 0;
    for (idx, item) in inlines.iter().enumerate() {
        if let Inline::LocalImage { alt, path } = item {
            if seg_start < idx {
                col = col.child(render_styled_segment(
                    &inlines[seg_start..idx],
                    &format!("{key}-s{seg_idx}"),
                    size,
                    lh,
                    weight,
                    color,
                    t,
                    live,
                    cx,
                ));
                seg_idx += 1;
            }
            col = col.child(render_local_image(alt, path, &format!("{key}-{idx}"), t, media, cx));
            seg_start = idx + 1;
        }
    }
    if seg_start < inlines.len() {
        col = col.child(render_styled_segment(
            &inlines[seg_start..],
            &format!("{key}-s{seg_idx}"),
            size,
            lh,
            weight,
            color,
            t,
            live,
            cx,
        ));
    }
    col
}

#[cfg(test)]
mod tests {
    use seimei_client::markdown::parse_inlines;

    use super::*;

    fn assert_valid_ranges(built: &BuiltInlines) {
        let mut prev_end = 0;
        for (range, _) in &built.highlights {
            assert!(range.start < range.end, "empty highlight range: {range:?}");
            assert!(range.start >= prev_end, "overlapping/unsorted highlight: {range:?} after {prev_end}");
            assert!(range.end <= built.text.len(), "highlight out of bounds: {range:?}");
            assert!(built.text.is_char_boundary(range.start) && built.text.is_char_boundary(range.end));
            prev_end = range.end;
        }

        let mut prev_f_end = 0;
        for (range, _) in &built.font_overrides {
            assert!(range.start < range.end);
            assert!(range.start >= prev_f_end);
            assert!(built.highlights.iter().any(|(hr, _)| hr == range), "font override must align with highlight");
            prev_f_end = range.end;
        }

        let mut prev_l_end = 0;
        for (range, _) in &built.links {
            assert!(range.start < range.end);
            assert!(range.start >= prev_l_end);
            assert!(built.text.is_char_boundary(range.start) && built.text.is_char_boundary(range.end));
            prev_l_end = range.end;
        }
    }

    #[test]
    fn inline_runs_preserve_bold_italic_strike_and_nesting() {
        let t = SeimeiTheme::default();
        let inlines = parse_inlines("Plain **bold** *italic* ***both*** ~~strike~~ ~~**struck bold**~~.");
        let built = build_inline_runs(&inlines, t.text, &t);
        assert_valid_ranges(&built);
        assert_eq!(built.text, "Plain bold italic both strike struck bold.");

        let hl_for = |needle: &str| -> HighlightStyle {
            let start = built.text.find(needle).unwrap();
            let end = start + needle.len();
            built.highlights.iter().find(|(r, _)| *r == (start..end)).map(|(_, h)| *h).expect(needle)
        };

        let b = hl_for("bold");
        assert_eq!(b.font_weight, Some(FontWeight::SEMIBOLD));
        assert_eq!(b.font_style, None);

        let em = hl_for("italic");
        assert_eq!(em.font_style, Some(FontStyle::Italic));
        assert_eq!(em.font_weight, None);

        let both = hl_for("both");
        assert_eq!(both.font_weight, Some(FontWeight::SEMIBOLD));
        assert_eq!(both.font_style, Some(FontStyle::Italic));

        let st = hl_for("strike");
        assert!(st.strikethrough.is_some());

        let sb = hl_for("struck bold");
        assert_eq!(sb.font_weight, Some(FontWeight::SEMIBOLD));
        assert!(sb.strikethrough.is_some());
    }

    #[test]
    fn inline_runs_code_and_clickable_links_preserve_nesting() {
        let t = SeimeiTheme::default();
        let inlines = parse_inlines(
            "Check **[bold link](https://example.com)**, `raw_code`, **bold `mono`**, [see `fn` here](https://rust-lang.org), and *[app.rs](file:///tmp/app.rs#L10-L20)*.",
        );
        let built = build_inline_runs(&inlines, t.text, &t);
        assert_valid_ranges(&built);
        assert_eq!(built.text, "Check bold link, raw_code, bold mono, see fn here, and app.rs:10-20.");

        assert_eq!(built.links.len(), 3);
        assert_eq!(&built.text[built.links[0].0.clone()], "bold link");
        assert_eq!(built.links[0].1, LinkAction::Web("https://example.com".into()));

        assert_eq!(&built.text[built.links[1].0.clone()], "see fn here");
        assert_eq!(built.links[1].1, LinkAction::Web("https://rust-lang.org".into()));

        assert_eq!(&built.text[built.links[2].0.clone()], "app.rs:10-20");
        assert_eq!(built.links[2].1, LinkAction::File { path: "/tmp/app.rs".into(), start: 10, end: 20 });

        let link_hl = built.highlights.iter().find(|(r, _)| *r == built.links[0].0).unwrap().1;
        assert_eq!(link_hl.font_weight, Some(FontWeight::SEMIBOLD));
        assert_eq!(link_hl.color, Some(t.primary));
        assert!(link_hl.underline.is_some());

        let file_hl = built.highlights.iter().find(|(r, _)| *r == built.links[2].0).unwrap().1;
        assert_eq!(file_hl.font_style, Some(FontStyle::Italic));
        assert_eq!(file_hl.color, Some(t.primary));
        assert!(built.code_ranges.contains(&built.links[2].0));

        // Nested inline code inside link label keeps mono override + link primary color + underline.
        let mono_slices: Vec<&str> = built.font_overrides.iter().map(|(r, _)| &built.text[r.clone()]).collect();
        assert_eq!(mono_slices, vec!["raw_code", "mono", "fn", "app.rs:10-20"]);
        let link_code_range = built.font_overrides[2].0.clone();
        let link_code_hl = built.highlights.iter().find(|(r, _)| *r == link_code_range).unwrap().1;
        assert_eq!(link_code_hl.color, Some(t.primary));
        assert!(built.code_ranges.contains(&link_code_range));
        assert!(link_code_hl.underline.is_some());
    }

    #[test]
    fn inline_runs_handles_multibyte_unicode_and_math() {
        let t = SeimeiTheme::default();
        let inlines = parse_inlines("Sum **$x^2 + \\alpha$** and [caf\u{00e9}](https://example.com/cafe).");
        let built = build_inline_runs(&inlines, t.text, &t);
        assert_valid_ranges(&built);
        assert_eq!(built.links.len(), 1);
        assert_eq!(&built.text[built.links[0].0.clone()], "caf\u{00e9}");
    }

    #[test]
    fn word_range_selection_handles_identifiers_and_punctuation() {
        let s = "hello world_42! next";
        assert_eq!(&s[word_range_at(s, 1)], "hello");
        assert_eq!(&s[word_range_at(s, 9)], "world_42");
        assert_eq!(&s[word_range_at(s, 14)], "!");
    }

    #[test]
    fn inline_runs_cache_returns_same_arc_for_identical_input() {
        let t = SeimeiTheme::default();
        let inlines = parse_inlines("Cached **bold** `code` and $x^2$.");
        let a = cached_build_inline_runs(&inlines, t.text, &t);
        let b = cached_build_inline_runs(&inlines, t.text, &t);
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn live_markdown_bypasses_shared_parse_and_inline_run_caches() {
        clear_caches();
        let t = SeimeiTheme::default();
        let _ = cached_parse_markdown("streaming **draft**", true);
        let inlines = parse_inlines("streaming **draft**");
        let _ = cached_build_inline_runs_with_live(&inlines, t.text, &t, true);
        MD_PARSE_CACHE.with(|c| assert!(c.borrow().is_empty(), "live parse must not poison MD_PARSE_CACHE"));
        INLINE_RUNS_CACHE
            .with(|c| assert!(c.borrow().is_empty(), "live inline runs must not poison INLINE_RUNS_CACHE"));

        // Static rendering still caches.
        let _ = cached_parse_markdown("static **draft**", false);
        let _ = cached_build_inline_runs_with_live(&inlines, t.text, &t, false);
        MD_PARSE_CACHE.with(|c| assert_eq!(c.borrow().len(), 1));
        INLINE_RUNS_CACHE.with(|c| assert_eq!(c.borrow().len(), 1));
        clear_caches();
    }
}
