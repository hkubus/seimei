//! Project Threads list view (Pinned / Threads / Archived) matching web/threads.js.

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, FontWeight, HighlightStyle, MouseButton, SharedString, StyledText, div, px};
use seimei_client::format::{home_path, now_secs, phase_ms, shape_of, short_elapsed, when_local};
use seimei_client::models::ThreadInfo;

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{apply_stateful_group_radii, count_badge, empty_state, filled_pill, icon_btn};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::shapes::shaped_badge;
use crate::state::{ConfirmAction, ConfirmDialog, RowContextMenu, RowMenuKind};
use crate::theme::{
    AlphaExt, M3Shape, M3Type, SeimeiTheme, mix_hsla, state_layer_hover, state_layer_press, tabular_font,
};

/// Selects open or archived threads and sorts pinned-first, then newest updated/created.
fn select_threads<'a>(live: &'a [ThreadInfo], all: &'a [ThreadInfo], show_arch: bool) -> Vec<&'a ThreadInfo> {
    let mut out: Vec<&'a ThreadInfo> = if show_arch {
        let src = if !all.is_empty() { all } else { live };
        src.iter().filter(|x| x.archived).collect()
    } else {
        let src = if !live.is_empty() { live } else { all };
        src.iter().filter(|x| !x.archived).collect()
    };
    out.sort_by(|a, b| {
        b.pinned.cmp(&a.pinned).then_with(|| {
            let ta = if a.updated > 0.0 { a.updated } else { a.created };
            let tb = if b.updated > 0.0 { b.updated } else { b.created };
            tb.total_cmp(&ta)
        })
    });
    out
}

/// Filters archived threads case-insensitively across `name`, `project`, `cwd`, and `last`.
fn matches_thread_query(th: &ThreadInfo, q_lower: &str) -> bool {
    if q_lower.is_empty() {
        return true;
    }
    th.name.to_ascii_lowercase().contains(q_lower)
        || th.project.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
        || th.cwd.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
        || th.last.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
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

/// Renders the floating right-click row context menu shared by Agents, Drawer, and Threads.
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

pub fn render_threads(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    if app.state.has_open_page() {
        return div();
    }
    let t = &app.theme;
    let now = now_secs();
    let show_arch = app.state.threads_show_archived;
    let pause_anim = app.freeze_motion;
    let reduced = is_reduced_motion();
    let all_selected = select_threads(&app.state.threads, &app.state.threads_all, show_arch);
    let total_selected = all_selected.len();
    let query_raw = app.state.threads_archive_query.trim();
    let list: Vec<&ThreadInfo> = if show_arch && !query_raw.is_empty() {
        let query_lower = query_raw.to_ascii_lowercase();
        all_selected.into_iter().filter(|th| matches_thread_query(th, &query_lower)).collect()
    } else {
        all_selected
    };
    let archived_count =
        app.state.threads_archived_count.max(app.state.threads_all.iter().filter(|x| x.archived).count());

    let render_row = |th: &ThreadInfo, i: usize, n: usize, query: &str, cx: &mut Context<SeimeiApp>| {
        let tid = th.id.clone();
        let is_ask = th.pending_cards > 0 || th.card.as_deref().is_some_and(|c| !c.is_empty());
        let is_work = th.busy || matches!(th.state.as_str(), "running" | "starting");
        let is_arch = th.archived;
        let bg = if is_ask {
            t.warn_container
        } else if is_arch {
            mix_hsla(t.container, t.surface_low, 0.55)
        } else {
            t.container
        };
        let fg_for_sl = if is_ask { t.on_warn_container } else { t.text };
        let hover_bg = state_layer_hover(fg_for_sl, bg);
        let press_bg = state_layer_press(fg_for_sl, bg);

        let (tile_bg, tile_fg) = if is_ask {
            (t.warn, t.on_warn)
        } else if is_work {
            (t.primary, t.on_primary)
        } else {
            (t.container_highest, t.text_2)
        };
        let mut tile = div().flex_none().child(shaped_badge(
            shape_of(&th.name),
            44.0,
            tile_bg,
            tile_fg,
            Some((Icon::Thread, 20.0)),
            is_work,
            phase_ms(&th.name),
            pause_anim,
        ));
        if is_arch {
            tile = tile.opacity(0.7);
        }

        let sub = if is_ask {
            th.card
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{} waiting", th.pending_cards.max(1)))
        } else if is_work {
            seimei_client::models::doing_line(th.doing.as_ref())
                .or_else(|| th.turn_doing.clone().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "Working\u{2026}".into())
        } else if let Some(last) = th.last.as_deref().filter(|s| !s.is_empty()) {
            last.to_string()
        } else if let Some(cwd) = th.cwd.as_deref().filter(|s| !s.is_empty()) {
            home_path(cwd)
        } else {
            "Ready to chat".into()
        };

        let ts = if th.updated > 0.0 { th.updated } else { th.created };
        let time_str = if is_arch { when_local(ts, now) } else { short_elapsed(ts, now) };
        let title_col = if is_ask {
            t.on_warn_container
        } else if is_arch {
            t.text_2
        } else {
            t.text
        };
        let sub_col = if is_ask {
            t.on_warn_container.with_alpha(0.85)
        } else if is_work {
            t.text
        } else {
            t.text_3
        };

        let outer = if is_ask { M3Shape::XL } else { M3Shape::LG_INC };
        let inner = if is_ask { M3Shape::SM } else { M3Shape::XS };
        let proj_tag = th.project.clone().filter(|p| !p.is_empty() && p != &th.name);

        let ctx_id = th.id.clone();
        let ctx_title = th.name.clone();
        let ctx_pinned = th.pinned;

        let mut row = apply_stateful_group_radii(
            div()
                .id(ElementId::Name(SharedString::from(format!("th-{}", th.id))))
                .w_full()
                .min_h(px(64.0))
                .pt(px(10.0))
                .pb(px(10.0))
                .pl(px(10.0))
                .pr(px(16.0))
                .bg(bg),
            i,
            n,
            outer,
            inner,
        )
        .flex()
        .items_center()
        .gap(px(12.0))
        .cursor_pointer()
        .hover(move |s| {
            let s = s.bg(hover_bg);
            if reduced { s } else { s.rounded(px(M3Shape::LG)) }
        })
        .active(move |s| s.bg(press_bg))
        .on_click(cx.listener(move |app, _, _, cx| app.select_thread(Some(tid.clone()), false, None, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, ev: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let x: f32 = ev.position.x.into();
                let y: f32 = ev.position.y.into();
                app.state.agent_row_menu = Some(RowContextMenu {
                    kind: RowMenuKind::Thread(ctx_id.clone()),
                    title: ctx_title.clone(),
                    archived: is_arch,
                    pinned: ctx_pinned,
                    x,
                    y,
                });
                cx.notify();
            }),
        )
        .child(tile)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(th.pinned, |el| el.child(icon(Icon::Pin, 13.0, title_col)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(16.0))
                                .line_height(px(22.0))
                                .font_weight(if is_ask { FontWeight::BOLD } else { FontWeight::MEDIUM })
                                .text_color(title_col)
                                .truncate()
                                .child(if query.is_empty() {
                                    th.name.clone().into_any_element()
                                } else {
                                    highlight_query_text(&th.name, query, t).into_any_element()
                                }),
                        )
                        .when_some(proj_tag, |el, p| {
                            el.child(
                                div()
                                    .flex_none()
                                    .px(px(7.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(t.container_highest)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_2)
                                    .child(p),
                            )
                        })
                        .child(
                            div()
                                .flex_none()
                                .font(tabular_font())
                                .text_size(px(12.0))
                                .text_color(t.text_3)
                                .child(time_str),
                        )
                        .when(th.pending_cards > 0, |el| el.child(count_badge(th.pending_cards, true, t)))
                        .when(th.pending_cards == 0 && th.unread > 0, |el| el.child(count_badge(th.unread, false, t))),
                )
                .when(!sub.is_empty(), |el| {
                    el.child(div().text_size(px(14.0)).line_height(px(20.0)).text_color(sub_col).truncate().child(
                        if query.is_empty() {
                            sub.into_any_element()
                        } else {
                            highlight_query_text(&sub, query, t).into_any_element()
                        },
                    ))
                }),
        );
        if !reduced {
            row = row.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
        row
    };

    let mut body = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col();
    if show_arch {
        let count_lbl = if !query_raw.is_empty() {
            format!("{} of {}", list.len(), total_selected)
        } else {
            total_selected.to_string()
        };
        body = body
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .mb(px(8.0))
                    .child(icon_btn("th-arch-back", Icon::Back, 22.0, t.text).on_click(cx.listener(|app, _, _, cx| {
                        app.state.threads_show_archived = false;
                        app.state.threads_archive_query.clear();
                        app.threads_archive_input.update(cx, |i, cx| i.clear(cx));
                        cx.notify();
                    })))
                    .child(M3Type::TITLE_LG.apply(div().flex_1().text_color(t.text)).child("Archived"))
                    .child(M3Type::LABEL_MD.apply(div().font(tabular_font()).text_color(t.text_3)).child(count_lbl)),
            )
            .child(
                div()
                    .w_full()
                    .h(px(44.0))
                    .mb(px(12.0))
                    .px(px(14.0))
                    .rounded_full()
                    .bg(t.container)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(Icon::Search, 18.0, t.text_3))
                    .child(div().flex_1().min_w_0().child(app.threads_archive_input.clone()))
                    .when(!query_raw.is_empty(), |el| {
                        el.child(icon_btn("th-arch-clear", Icon::Close, 16.0, t.text_3).size(px(32.0)).on_click(
                            cx.listener(|app, _, _, cx| {
                                app.state.threads_archive_query.clear();
                                app.threads_archive_input.update(cx, |i, cx| i.clear(cx));
                                cx.notify();
                            }),
                        ))
                    }),
            );
        if list.is_empty() {
            if !query_raw.is_empty() {
                body = body.child(empty_state("No matches", "", t));
            } else {
                body = body.child(empty_state(
                    "Nothing archived",
                    "Archived threads stay here until you restore or delete them.",
                    t,
                ));
            }
        } else {
            if !query_raw.is_empty() {
                body = body.child(
                    M3Type::TITLE_SM
                        .apply(div().mt(px(4.0)).mb(px(8.0)).px(px(16.0)).text_color(t.text_3))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Matches"),
                );
            }
            let mut grp = div().flex().flex_col().gap(px(2.0));
            let n = list.len();
            for (i, th) in list.iter().enumerate() {
                grp = grp.child(render_row(th, i, n, query_raw, cx));
            }
            body = body.child(grp);
        }
    } else if list.is_empty() && archived_count == 0 {
        body = body.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(empty_state(
                    "No project threads yet",
                    "Create a persistent thread for each project or domain.",
                    t,
                ))
                .child(
                    filled_pill("threads-empty-new", "New project thread", t)
                        .h(px(40.0))
                        .on_click(cx.listener(|app, _, _, cx| app.open_create_thread_sheet(cx))),
                ),
        );
    } else {
        let mut pinned = Vec::new();
        let mut regular = Vec::new();
        for th in list {
            if th.pinned {
                pinned.push(th);
            } else {
                regular.push(th);
            }
        }

        for (label, col, group_items) in [("Pinned", t.primary, pinned), ("Threads", t.text_3, regular)] {
            if group_items.is_empty() {
                continue;
            }
            body = body.child(
                M3Type::TITLE_SM
                    .apply(div().mt(px(14.0)).mb(px(8.0)).px(px(16.0)).text_color(col))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            );
            let mut grp = div().flex().flex_col().gap(px(2.0));
            let n = group_items.len();
            for (i, th) in group_items.iter().enumerate() {
                grp = grp.child(render_row(th, i, n, "", cx));
            }
            body = body.child(grp);
        }

        if archived_count > 0 {
            let n = archived_count;
            let noun = if n == 1 { "thread" } else { "threads" };
            body = body.child(
                div()
                    .id("threads-open-arch")
                    .w_full()
                    .min_h(px(64.0))
                    .mt(px(16.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(M3Shape::LG_INC))
                    .bg(t.container)
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(state_layer_hover(t.text, t.container)))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.state.threads_show_archived = true;
                        app.refresh_threads(cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(44.0))
                            .rounded_full()
                            .bg(t.container_high)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Icon::Archive, 20.0, t.text_2)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(M3Type::TITLE_MD.apply(div().text_color(t.text)).child("Archived"))
                            .child(M3Type::BODY_MD.apply(div().text_color(t.text_3)).child(format!("{n} {noun}"))),
                    )
                    .child(icon(Icon::ChevronRight, 20.0, t.text_3)),
            );
        }
    }

    div().relative().flex_1().min_h_0().flex().flex_col().child(crate::smooth_scroll::bind(
        div()
            .id("threads-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(16.0))
            .pt(px(8.0))
            .pb(px(40.0))
            .child(body),
        crate::smooth_scroll::PAGE,
        &app.page_scroll,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_threads_orders_pinned_first_then_newest_updated() {
        let live = vec![
            ThreadInfo {
                id: "t1".into(),
                name: "Older".into(),
                pinned: true,
                context_pct: Some(42.0),
                updated: 100.0,
                ..Default::default()
            },
            ThreadInfo {
                id: "t3".into(),
                name: "Newer".into(),
                context_pct: Some(15.0),
                updated: 300.0,
                ..Default::default()
            },
        ];
        let all = vec![
            ThreadInfo {
                id: "t1".into(),
                name: "Older".into(),
                pinned: true,
                context_pct: None,
                updated: 100.0,
                ..Default::default()
            },
            ThreadInfo {
                id: "t2".into(),
                name: "Old Arch".into(),
                archived: true,
                updated: 200.0,
                ..Default::default()
            },
        ];
        let open = select_threads(&live, &all, false);
        assert_eq!(open.len(), 2);
        assert_eq!(open[0].id, "t1");
        assert_eq!(open[0].context_pct, Some(42.0));
        assert_eq!(open[1].id, "t3");

        let arch = select_threads(&live, &all, true);
        assert_eq!(arch.len(), 1);
        assert_eq!(arch[0].id, "t2");
    }

    #[test]
    fn matches_thread_query_checks_name_project_cwd_and_last() {
        let th = ThreadInfo {
            id: "t1".into(),
            name: "Shader debug".into(),
            project: Some("renderer".into()),
            cwd: Some("/home/dev/gpu".into()),
            last: Some("Fixed GLSL".into()),
            ..Default::default()
        };
        assert!(matches_thread_query(&th, "shader"));
        assert!(matches_thread_query(&th, "renderer"));
        assert!(matches_thread_query(&th, "/gpu"));
        assert!(matches_thread_query(&th, "glsl"));
        assert!(!matches_thread_query(&th, "python"));
    }
}
