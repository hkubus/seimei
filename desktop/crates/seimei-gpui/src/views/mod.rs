//! Top-level views router connecting all screens, detail overlay, stackable overlay helpers, and deep links.

pub mod agents;
pub mod chat;
pub mod config_editor;
pub mod detail_info;
pub mod login;
pub mod secondary;
pub mod swarms;
pub mod tasks;
pub mod theme_picker;
pub mod threads;
pub mod usage;

use gpui::{
    AnimationExt, AnyElement, App, Context, Div, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use seimei_client::markdown::percent_decode;

use crate::app::SeimeiApp;
use crate::app::header::has_wide_margins;
use crate::assets::{Icon, icon};
use crate::components::widgets::with_sheet_viewport;
use crate::motion::{effects_standard, is_reduced_motion, page_enter_animation};
use crate::shapes::morph_loader;
use crate::state::{ActiveSheet, ChatLane, Tab, UiState};
use crate::theme::{AlphaExt, M3Shape, M3Type, SeimeiTheme, mono_font, tabular_font};

/// Standard section header label (`px(16) + text_size(14) + SEMIBOLD + text_2`).
pub fn section_header(label: impl Into<String>, t: &SeimeiTheme) -> Div {
    div().px(px(16.0)).text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_2).child(label.into())
}

/// Section header with explicit top/bottom margins.
pub fn section_header_spaced(label: impl Into<String>, mt: f32, mb: f32, t: &SeimeiTheme) -> Div {
    section_header(label, t).mt(px(mt)).mb(px(mb))
}

/// Centered loading spinner with a message label.
pub fn loading_block(msg: impl Into<String>, t: &SeimeiTheme, freeze_motion: bool) -> Div {
    div()
        .w_full()
        .py(px(64.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.0))
        .child(morph_loader(36.0, t.container_high, t.primary, freeze_motion))
        .child(div().text_size(px(14.0)).text_color(t.text_3).child(msg.into()))
}

/// Rounded-square icon tile with a centered icon.
pub fn icon_tile(ic: Icon, icon_size: f32, tile_size: f32, bg: Hsla, fg: Hsla, corner_radius: f32) -> Div {
    div()
        .size(px(tile_size))
        .flex_none()
        .rounded(px(corner_radius))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(ic, icon_size, fg))
}

/// Key-value fact row: fixed-width label column + flexible value (mono or tabular).
pub fn kv_row(label: &'static str, value: String, is_mono: bool, t: &SeimeiTheme) -> Div {
    let mut val_el = M3Type::BODY_MD.apply(div().flex_1().min_w_0().text_color(t.text)).child(value);
    val_el = if is_mono { val_el.font(mono_font()).text_size(px(12.5)) } else { val_el.font(tabular_font()) };
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.0))
        .py(px(3.0))
        .child(M3Type::BODY_MD.apply(div().w(px(108.0)).flex_none().text_color(t.text_3)).child(label))
        .child(val_el)
}

/// Standard page scroll container wrapping content in the shared smooth-scroll page handle.
pub fn page_scroll(id: &'static str, content: Div, pt: f32, pb: f32, app: &SeimeiApp) -> gpui::Stateful<Div> {
    crate::smooth_scroll::bind(
        div().id(id).flex_1().min_h_0().overflow_y_scroll().px(px(16.0)).pt(px(pt)).pb(px(pb)).child(content),
        crate::smooth_scroll::PAGE,
        &app.page_scroll,
    )
}

/// Disabled pill-shaped submit button (40px height, dimmed colors).
pub fn disabled_pill(id: &'static str, label: impl Into<String>, t: &SeimeiTheme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .h(px(40.0))
        .px(px(24.0))
        .rounded(px(20.0))
        .bg(t.text.with_alpha(0.12))
        .text_color(t.text.with_alpha(0.38))
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into())
}

/// Field label above a form input (`LABEL_MD` + text_3).
pub fn field_label(label: &'static str, t: &SeimeiTheme) -> Div {
    M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child(label)
}

/// Section heading with a trailing tabular count badge.
pub fn section_heading_with_count(title: &'static str, count: usize, color: Hsla) -> Div {
    div()
        .mt(px(20.0))
        .mb(px(8.0))
        .px(px(16.0))
        .flex()
        .items_baseline()
        .gap(px(8.0))
        .child(M3Type::TITLE_SM.apply(div().font_weight(FontWeight::SEMIBOLD).text_color(color)).child(title))
        .child(
            M3Type::TITLE_SM
                .apply(div().font(tabular_font()).text_color(color.with_alpha(0.75)))
                .child(count.to_string()),
        )
}

/// Compact error banner: rounded MD error_container with padded message.
pub fn error_banner(message: impl Into<String>, t: &SeimeiTheme) -> Div {
    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(M3Shape::MD))
        .bg(t.error_container)
        .text_size(px(13.0))
        .text_color(t.on_error_container)
        .child(message.into())
}

/// Settings list row: icon + label + optional chevron, with grouped radii and hover states.
#[allow(clippy::too_many_arguments)]
pub fn settings_row(
    id: &'static str,
    ic: Icon,
    label: &'static str,
    has_chevron: bool,
    danger: bool,
    idx: usize,
    total: usize,
    t: &SeimeiTheme,
) -> gpui::Stateful<Div> {
    let fg = if danger { t.error } else { t.text };
    let ic_col = if danger { t.error } else { t.text_2 };
    let hover = crate::theme::state_layer_hover(fg, t.container);
    let mut row = crate::components::widgets::apply_stateful_group_radii(
        div().id(id).w_full().min_h(px(56.0)).px(px(16.0)).py(px(12.0)).bg(t.container),
        idx,
        total,
        M3Shape::LG_INC,
        M3Shape::XS,
    )
    .flex()
    .items_center()
    .gap(px(14.0))
    .cursor_pointer()
    .hover(move |s| s.bg(hover))
    .child(icon(ic, 22.0, ic_col))
    .child(div().flex_1().text_size(px(16.0)).text_color(fg).child(label));
    if has_chevron {
        row = row.child(icon(Icon::ChevronRight, 20.0, t.text_3));
    }
    if !is_reduced_motion() {
        row = row.transitions(|tr| tr.bg(crate::motion::effects_fast()).rounded(crate::motion::spatial_fast()));
    }
    row
}

/// Groups items by local calendar day, preserving order.
pub fn group_by_day<'a, T>(items: &'a [T], ts_of: impl Fn(&T) -> f64, now: f64) -> Vec<(String, Vec<(usize, &'a T)>)> {
    let mut groups: Vec<(String, Vec<(usize, &'a T)>)> = Vec::new();
    let mut prev_day: Option<(i32, i32)> = None;
    for (idx, item) in items.iter().enumerate() {
        let ts = ts_of(item);
        let dk = seimei_client::format::day_key(ts);
        if prev_day != Some(dk) {
            prev_day = Some(dk);
            groups.push((seimei_client::format::day_label(ts, now), vec![(idx, item)]));
        } else if let Some(last) = groups.last_mut() {
            last.1.push((idx, item));
        }
    }
    groups
}

/// Parsed in-app deep link matching `web/app.js:140-163` (`#thread=<id>`, `#worker/<id>`, `#session/<pid>`, `#swarm/<id>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLink {
    Thread(String),
    Worker(String),
    Session(u64),
    Swarm(String),
}

/// Parses `#thread=<id>`, `#worker/<id>`, `#session/<pid>`, or `#swarm/<id>` (with optional URL prefix and percent-encoding).
pub fn parse_seimei_deep_link(href: &str) -> Option<DeepLink> {
    let trimmed = href.trim();
    let hash = if let Some((_, frag)) = trimmed.split_once('#') { frag } else { return None };
    if let Some(raw) = hash.strip_prefix("thread=") {
        let decoded = percent_decode(raw);
        if !decoded.is_empty() {
            return Some(DeepLink::Thread(decoded));
        }
    } else if let Some(raw) = hash.strip_prefix("worker/") {
        let decoded = percent_decode(raw);
        if !decoded.is_empty() {
            return Some(DeepLink::Worker(decoded));
        }
    } else if let Some(raw) = hash.strip_prefix("session/") {
        let decoded = percent_decode(raw);
        if let Ok(pid) = decoded.parse::<u64>() {
            return Some(DeepLink::Session(pid));
        }
    } else if let Some(raw) = hash.strip_prefix("swarm/") {
        let decoded = percent_decode(raw);
        if !decoded.is_empty() {
            return Some(DeepLink::Swarm(decoded));
        }
    }
    None
}

/// Stackable overlay layers ordered from highest to lowest z-index / Escape peeling (`web/app.js:186-195`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopOverlay {
    Confirm,
    TableOrChart,
    Lightbox,
    Artifact,
    Sheet,
    Drawer,
    Detail,
    None,
}

/// Classifies an `ActiveSheet` into its reference z-order layer (`P1-C09`).
pub fn overlay_z_order_for_sheet(sheet: &ActiveSheet) -> TopOverlay {
    match sheet {
        ActiveSheet::TableOverlay { .. } | ActiveSheet::ChartOverlay { .. } => TopOverlay::TableOrChart,
        ActiveSheet::ArtifactModal { .. } => TopOverlay::Artifact,
        _ => TopOverlay::Sheet,
    }
}

/// Computes the topmost dismissible overlay across confirm, table/chart, lightbox, artifact, sheet, drawer, and detail.
pub fn topmost_overlay(state: &UiState, is_rail: bool) -> TopOverlay {
    if state.confirm.is_some() {
        return TopOverlay::Confirm;
    }
    if let Some(sheet) = &state.sheet
        && overlay_z_order_for_sheet(sheet) == TopOverlay::TableOrChart
    {
        return TopOverlay::TableOrChart;
    }
    if state.lightbox.is_some() {
        return TopOverlay::Lightbox;
    }
    if let Some(sheet) = &state.sheet
        && overlay_z_order_for_sheet(sheet) == TopOverlay::Artifact
    {
        return TopOverlay::Artifact;
    }
    if state.sheet.is_some() {
        return TopOverlay::Sheet;
    }
    if !is_rail && state.drawer_open {
        return TopOverlay::Drawer;
    }
    if state.detail.is_some() || state.open_swarm_id.is_some() {
        return TopOverlay::Detail;
    }
    TopOverlay::None
}

/// Returns true when the currently open sheet has unsaved edits (`sheet.beforeClose` guard, `P1-C04`).
pub fn sheet_has_unsaved_changes(app: &SeimeiApp, cx: &App) -> bool {
    if !matches!(app.state.sheet, Some(ActiveSheet::ServerConfig)) {
        return false;
    }
    if app.state.config_dirty {
        return true;
    }
    let Some(saved) = app.state.config_resp.as_ref().map(|r| r.toml.as_str()) else {
        return false;
    };
    let current = app.config_toml_input.read(cx).value();
    current != saved
}

/// Requests closing the active modal sheet, honoring `beforeClose` unsaved-changes guard (`P1-C04`).
/// Returns `true` if closed immediately, `false` if blocked awaiting confirmation.
pub fn request_close_sheet(app: &mut SeimeiApp, cx: &mut Context<SeimeiApp>) -> bool {
    if sheet_has_unsaved_changes(app, cx) {
        app.show_snack("Unsaved config changes. Save or reload before closing.".into(), None, cx);
        return false;
    }
    if matches!(app.state.sheet, Some(ActiveSheet::ServerConfig)) {
        config_editor::clear_form_input_cache();
        app.state.config_form_draft = serde_json::Value::Null;
    }
    app.state.sheet = None;
    cx.notify();
    true
}

/// Peels one overlay layer on Escape in exact reference z-order (`confirm -> table/chart -> lightbox -> artifact -> sheet -> drawer -> detail`).
pub fn dismiss_top_overlay(app: &mut SeimeiApp, is_rail: bool, cx: &mut Context<SeimeiApp>) -> bool {
    match topmost_overlay(&app.state, is_rail) {
        TopOverlay::Confirm => {
            app.state.confirm = None;
            cx.notify();
            true
        }
        TopOverlay::TableOrChart | TopOverlay::Artifact => {
            app.state.sheet = None;
            cx.notify();
            true
        }
        TopOverlay::Lightbox => {
            app.state.lightbox = None;
            cx.notify();
            true
        }
        TopOverlay::Sheet => {
            request_close_sheet(app, cx);
            true
        }
        TopOverlay::Drawer => {
            app.state.drawer_open = false;
            cx.notify();
            true
        }
        TopOverlay::Detail => {
            if app.state.open_swarm_id.is_some() {
                app.close_swarm_detail(cx);
            } else {
                app.close_detail(cx);
            }
            true
        }
        TopOverlay::None => false,
    }
}

/// Renders the active top-level screen inside the rounded `--surface-low` scroll well.
pub fn render_active_screen(app: &SeimeiApp, window: &Window, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let width: f32 = window.viewport_size().width.into();
    let wide_margins = has_wide_margins(width);
    let top_radius = if app.state.scrolled { 0.0 } else { M3Shape::XL };
    let reduced = is_reduced_motion();

    let inner: AnyElement = match app.state.tab {
        Tab::Chat => match app.state.lane {
            ChatLane::Chat => {
                chat::render_chat_or_trajectory_with_window(app, false, Some(window), cx).into_any_element()
            }
            ChatLane::Trajectory => {
                chat::render_chat_or_trajectory_with_window(app, true, Some(window), cx).into_any_element()
            }
        },
        Tab::Tasks => tasks::render_tasks(app, cx).into_any_element(),
        Tab::Agents => agents::render_agents_list(app, cx).into_any_element(),
        Tab::Search => secondary::render_search_with_window(app, window, cx).into_any_element(),
        Tab::Watches => secondary::render_watches(app, cx).into_any_element(),
        Tab::Files => secondary::render_files(app, cx).into_any_element(),
        Tab::Usage => usage::render_usage_responsive(app, width, cx).into_any_element(),
        Tab::Settings => secondary::render_settings(app, cx).into_any_element(),
    };

    let tab_anim_id: &'static str = match app.state.tab {
        Tab::Chat => "tab-enter-chat",
        Tab::Search => "tab-enter-search",
        Tab::Tasks => "tab-enter-tasks",
        Tab::Agents => "tab-enter-agents",
        Tab::Watches => "tab-enter-watches",
        Tab::Files => "tab-enter-files",
        Tab::Usage => "tab-enter-usage",
        Tab::Settings => "tab-enter-settings",
    };
    let animated_inner = div().flex_1().min_h_0().flex().flex_col().child(inner).with_animation(
        tab_anim_id,
        page_enter_animation(),
        move |el, delta| {
            if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
        },
    );

    let well = div()
        .flex_1()
        .min_h_0()
        .mx(px(if wide_margins { 24.0 } else { 0.0 }))
        .rounded_t(px(top_radius))
        .bg(t.surface_low)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(animated_inner);

    if reduced { well } else { well.transitions(|tr| tr.rounded(effects_standard())) }
}

pub fn render_detail_overlay(app: &SeimeiApp, window: &Window, cx: &mut Context<SeimeiApp>) -> Div {
    let wide_margins = has_wide_margins(window.viewport_size().width.into());
    if let Some(sid) = app.state.open_swarm_id.as_deref()
        && let Some(swarm) = app.state.swarms.iter().find(|s| s.id == sid)
    {
        return swarms::render_swarm_page(app, swarm, wide_margins, Some(window), cx);
    }
    match &app.state.detail {
        Some(detail) => agents::render_detail_page_responsive(app, detail, wide_margins, cx),
        None => div(),
    }
}

/// Renders the active modal sheet with optional FocusHandle keyboard trapping and `beforeClose` guard.
pub fn render_sheet_focused(
    app: &SeimeiApp,
    sheet: &ActiveSheet,
    focus_handle: Option<&FocusHandle>,
    window: &Window,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    if matches!(sheet, ActiveSheet::ThemePicker) {
        return theme_picker::render_theme_picker_focused(app, focus_handle, window, cx);
    }

    let sheet_vp = if matches!(sheet, ActiveSheet::ChartOverlay { .. } | ActiveSheet::TableOverlay { .. }) {
        None
    } else {
        Some(window.viewport_size())
    };
    let inner = with_sheet_viewport(sheet_vp, || match sheet {
        ActiveSheet::ThemePicker => unreachable!(),
        ActiveSheet::ServerConfig => config_editor::render_server_config_sheet(app, cx),
        ActiveSheet::DetailInfo => detail_info::render_detail_info_sheet(app, cx),
        ActiveSheet::CreateThread => detail_info::render_thread_form_sheet(app, None, cx),
        ActiveSheet::ThreadSettings { thread_id } => detail_info::render_thread_settings_sheet(app, thread_id, cx),
        ActiveSheet::EditThread { thread_id } => detail_info::render_thread_form_sheet(app, Some(thread_id), cx),
        ActiveSheet::ThreadTune { kind } => detail_info::render_tune_sheet(app, kind, cx),
        ActiveSheet::CloseSwarm { swarm_id } => swarms::render_close_swarm_sheet(app, swarm_id, cx),
        ActiveSheet::ChartOverlay { src, zoom_pct } => {
            crate::components::charts::render_chart_overlay(src, *zoom_pct, &app.theme, cx)
        }
        ActiveSheet::TableOverlay { headers, rows, zoom_pct } => {
            crate::components::charts::render_table_overlay(headers, rows, *zoom_pct, &app.theme, cx)
        }
        other => secondary::render_secondary_sheet(app, other, cx),
    });

    if let Some(fh) = focus_handle {
        div()
            .absolute()
            .inset_0()
            .track_focus(fh)
            .on_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
                if crate::components::widgets::handle_tab_traversal(ev, window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if ev.keystroke.key.as_str() == "escape" {
                    cx.stop_propagation();
                    request_close_sheet(app, cx);
                    return;
                }
                cx.stop_propagation();
            }))
            .child(inner)
    } else {
        inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ConfirmAction, ConfirmDialog, LightboxState};

    #[test]
    fn parses_seimei_deep_links() {
        assert_eq!(parse_seimei_deep_link("#thread=abc-123"), Some(DeepLink::Thread("abc-123".into())));
        assert_eq!(parse_seimei_deep_link("https://host/#thread=my%20id"), Some(DeepLink::Thread("my id".into())));
        assert_eq!(parse_seimei_deep_link("#worker/w_42"), Some(DeepLink::Worker("w_42".into())));
        assert_eq!(parse_seimei_deep_link("#session/9876"), Some(DeepLink::Session(9876)));
        assert_eq!(parse_seimei_deep_link("#swarm/sw_1"), Some(DeepLink::Swarm("sw_1".into())));
        assert_eq!(parse_seimei_deep_link("#session/not-a-pid"), None);
        assert_eq!(parse_seimei_deep_link("#settings"), None);
        assert_eq!(parse_seimei_deep_link("https://example.com"), None);
    }

    #[test]
    fn topmost_overlay_respects_reference_z_order() {
        let mut s = UiState::default();
        assert_eq!(topmost_overlay(&s, false), TopOverlay::None);

        s.drawer_open = true;
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Drawer);
        assert_eq!(topmost_overlay(&s, true), TopOverlay::None);

        s.sheet = Some(ActiveSheet::ThemePicker);
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Sheet);

        s.sheet =
            Some(ActiveSheet::ArtifactModal { id: "a1".into(), title: "Doc".into(), kind: "html".into(), size: 10 });
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Artifact);

        s.lightbox = Some(LightboxState::new("a.png".into(), None, "a.png".into()));
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Lightbox);

        s.sheet = Some(ActiveSheet::ChartOverlay { src: "c".into(), zoom_pct: 100 });
        assert_eq!(topmost_overlay(&s, false), TopOverlay::TableOrChart);

        s.confirm = Some(ConfirmDialog {
            headline: "h".into(),
            body: "b".into(),
            confirm_label: "ok".into(),
            danger: false,
            action: ConfirmAction::Logout,
        });
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Confirm);
    }
}
