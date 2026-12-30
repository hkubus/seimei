//! Shared row context menu and query highlight helpers for Drawer, Agents, and Tasks.

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, HighlightStyle, MouseButton, SharedString, StyledText, div, px};
use seimei_client::models::THREAD_ICON_KEYS;

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon, project_icon};
use crate::components::widgets::{focus_ring_style, tooltip_view};
use crate::motion::{effects_fast, is_reduced_motion};
use crate::state::{ConfirmAction, ConfirmDialog, RowContextMenu, RowMenuKind};
use crate::theme::{M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press};

/// Renders the shared 16-icon project picker grid (2 rows of 8); clicking the active icon clears back to default folder.
pub(crate) fn render_project_icon_picker(
    id_prefix: &'static str,
    selected: Option<&str>,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
    on_pick: impl Fn(&mut SeimeiApp, Option<String>, &mut Context<SeimeiApp>) + Clone + 'static,
) -> Div {
    let active_key = selected.map(str::trim).filter(|s| !s.is_empty());
    let reduced = is_reduced_motion();
    let mut grid = div().w_full().flex().flex_col().gap(px(6.0));
    for chunk in THREAD_ICON_KEYS.chunks(8) {
        let mut row = div().w_full().flex().items_center().gap(px(6.0));
        for &key in chunk {
            let is_on = active_key == Some(key);
            let (bg, fg, border_col) = if is_on {
                (t.primary_container, t.on_primary_container, t.primary)
            } else {
                (t.surface_low, t.text_2, t.outline_variant)
            };
            let hover = state_layer_hover(fg, bg);
            let press = state_layer_press(fg, bg);
            let next_val = if is_on { None } else { Some(key.to_string()) };
            let on_pick_cb = on_pick.clone();
            let mut cell = div()
                .id(ElementId::Name(SharedString::from(format!("{id_prefix}-{key}"))))
                .flex_1()
                .h(px(40.0))
                .rounded(px(M3Shape::MD))
                .bg(bg)
                .border_1()
                .border_color(border_col)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .tooltip(tooltip_view(key, t))
                .child(icon(project_icon(Some(key)), 20.0, fg))
                .on_click(cx.listener(move |app, _, _, cx| on_pick_cb(app, next_val.clone(), cx)));
            if !reduced {
                cell = cell.transitions(|tr| tr.bg(effects_fast()).border_color(effects_fast()));
            }
            row = row.child(cell);
        }
        grid = grid.child(row);
    }
    grid
}

/// Highlights case-insensitive occurrences of `query` in `text` using GPUI `StyledText`.
pub(crate) fn highlight_query_text(text: &str, query: &str, t: &SeimeiTheme) -> StyledText {
    let q = query.trim();
    if q.is_empty() || text.is_empty() {
        return StyledText::new(text.to_string());
    }
    let hay_lower = text.to_lowercase();
    let needle = q.to_lowercase();
    if hay_lower.len() != text.len() {
        return StyledText::new(text.to_string());
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while let Some(pos) = hay_lower[start..].find(&needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        if text.is_char_boundary(abs) && text.is_char_boundary(end) {
            ranges.push((
                abs..end,
                HighlightStyle {
                    background_color: Some(t.primary_container),
                    color: Some(t.on_primary_container),
                    ..Default::default()
                },
            ));
        }
        start = end.max(abs + 1);
        if start >= hay_lower.len() {
            break;
        }
    }
    StyledText::new(text.to_string()).with_highlights(ranges)
}

/// Renders the floating right-click row context menu shared by Agents and Drawer project threads.
pub(crate) fn render_row_context_menu(
    app: &SeimeiApp,
    menu: &RowContextMenu,
    viewport: gpui::Size<gpui::Pixels>,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let hover = state_layer_hover(t.text, t.container_high);
    let menu_w = 248.0;
    let is_thread = matches!(menu.kind, RowMenuKind::Thread(_));
    let is_session = matches!(menu.kind, RowMenuKind::Session(_));
    let menu_h = if is_thread {
        176.0
    } else if menu.archived {
        96.0
    } else {
        128.0
    };
    let (left, top) = crate::components::widgets::clamp_context_menu_pos(
        menu.x,
        menu.y,
        menu_w,
        menu_h,
        viewport.width.into(),
        viewport.height.into(),
    );

    let mut box_el = div()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(menu_w))
        .p(px(6.0))
        .rounded(px(M3Shape::MD))
        .bg(t.container_high)
        .border_1()
        .border_color(t.outline_variant)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    match &menu.kind {
        RowMenuKind::Thread(tid) => {
            let tid_pin = tid.clone();
            let tid_set = tid.clone();
            let tid_del = tid.clone();
            let kind_arch = menu.kind.clone();
            let title_arch = menu.title.clone();
            let title_del = menu.title.clone();
            let archived = menu.archived;
            let pinned = menu.pinned;
            let danger_hover = state_layer_hover(t.error, t.container_high);

            box_el = box_el
                .child(
                    div()
                        .id("row-ctx-pin")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.toggle_thread_pinned(tid_pin.clone(), !pinned, cx);
                        }))
                        .child(icon(Icon::Pin, 18.0, t.text_2))
                        .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child(if pinned {
                            "Unpin"
                        } else {
                            "Pin"
                        })),
                )
                .child(
                    div()
                        .id("row-ctx-settings")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.open_thread_settings_sheet(tid_set.clone(), cx);
                        }))
                        .child(icon(Icon::Settings, 18.0, t.text_2))
                        .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child("Thread settings")),
                )
                .child(
                    div()
                        .id("row-ctx-arch")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.archive_target(kind_arch.clone(), title_arch.clone(), !archived, true, cx);
                        }))
                        .child(icon(Icon::Archive, 18.0, t.text_2))
                        .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child(if archived {
                            "Unarchive"
                        } else {
                            "Archive"
                        })),
                )
                .child(
                    div()
                        .id("row-ctx-del")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(danger_hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.state.agent_row_menu = None;
                            let name = if title_del.is_empty() { "this thread".into() } else { title_del.clone() };
                            app.state.confirm = Some(ConfirmDialog {
                                headline: format!("Delete {name}?"),
                                body: "Removes this project thread and its log permanently. Running shikigami, swarms, and watches move back to Main.".into(),
                                confirm_label: "Delete".into(),
                                danger: true,
                                action: ConfirmAction::DeleteThread(tid_del.clone()),
                            });
                            cx.notify();
                        }))
                        .child(icon(Icon::Close, 18.0, t.error))
                        .child(M3Type::BODY_MD.apply(div().text_color(t.error)).child("Delete thread")),
                );
        }
        RowMenuKind::Worker(_) | RowMenuKind::Session(_) => {
            let kind_arch = menu.kind.clone();
            let kind_open = menu.kind.clone();
            let title_arch = menu.title.clone();
            let archived = menu.archived;
            let hint = if archived {
                ""
            } else if is_session {
                "Keeps running. Back when it does something."
            } else {
                "A message brings it back"
            };
            box_el = box_el
                .child(
                    div()
                        .id("row-ctx-arch")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.archive_target(kind_arch.clone(), title_arch.clone(), !archived, true, cx);
                        }))
                        .child(icon(Icon::Archive, 18.0, t.text_2))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child(if archived {
                                    "Unarchive"
                                } else {
                                    "Archive"
                                }))
                                .when(!hint.is_empty(), |el| {
                                    el.child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(hint))
                                }),
                        ),
                )
                .child(
                    div()
                        .id("row-ctx-open")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.state.agent_row_menu = None;
                            match &kind_open {
                                RowMenuKind::Worker(id) => app.open_worker_detail(id.clone(), cx),
                                RowMenuKind::Session(pid) => app.open_session_detail(*pid, cx),
                                RowMenuKind::Thread(id) => app.select_thread(Some(id.clone()), false, None, cx),
                            }
                        }))
                        .child(icon(Icon::ChevronRight, 18.0, t.text_2))
                        .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child("Open")),
                );
        }
    }

    div()
        .id("row-ctx-scrim")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| {
                app.state.agent_row_menu = None;
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|app, _, _, cx| {
                app.state.agent_row_menu = None;
                cx.notify();
            }),
        )
        .child(box_el)
}
