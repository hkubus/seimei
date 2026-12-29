//! Permanent 280px desktop navigation rail (>=1080px) and modal drawer (<1080px) matching web/drawer.js.

use std::sync::atomic::{AtomicU64, Ordering};

use gpui::prelude::*;
use gpui::{
    AnimationExt, AnyElement, Context, Div, ElementId, FocusHandle, FontWeight, KeyDownEvent, SharedString, Stateful,
    div, linear_color_stop, linear_gradient, px,
};
use seimei_client::format::{now_ms, now_secs, phase_ms, reset_clock_local, shape_of, short_elapsed, when_local};

use crate::app::SeimeiApp;
use crate::app::header::{main_pending_cards_count, seimei_news_count};
use crate::assets::{Icon, icon};
use crate::components::widgets::{
    apply_stateful_group_radii, count_badge, focus_ring_style, is_emergency_stop_key, tooltip_view,
};
use crate::motion::{drawer_enter_animation, effects_fast, is_reduced_motion, scrim_fade_animation, spatial_fast};
use crate::shapes::{circular_ring_animated, shaped_badge};
use crate::state::{ChatLane, DetailKind, RowContextMenu, RowMenuKind, Tab, UiState};
use crate::theme::{AlphaExt, M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press, tabular_font};

const RECENT_AGENTS: usize = 4;
const RECENT_WATCHES: usize = 3;
const WATCH_REFRESH_THROTTLE_MS: u64 = 3000;

static LAST_WATCH_REFRESH_MS: AtomicU64 = AtomicU64::new(0);

/// Refreshes watches at most once every 3s when opening the drawer or entering desktop rail mode (`P1-C07`).
pub fn maybe_refresh_watches_throttled(app: &mut SeimeiApp, cx: &mut Context<SeimeiApp>) {
    let now = now_ms();
    let prev = LAST_WATCH_REFRESH_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < WATCH_REFRESH_THROTTLE_MS {
        return;
    }
    LAST_WATCH_REFRESH_MS.store(now, Ordering::Relaxed);
    app.refresh_watches(cx);
}

/// Scrolls the currently active tab back to its rest position on re-click (`P1-C07`, `web/app.js:90-95`).
/// Scrolls Chat/Trajectory to the bottom and non-Chat pages back to the top; resets `state.scrolled`.
pub fn scroll_active_tab_to_rest(app: &mut SeimeiApp, cx: &mut Context<SeimeiApp>) {
    if app.state.tab == Tab::Chat {
        match app.state.lane {
            ChatLane::Chat => crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::CHAT, &app.chat_scroll, cx),
            ChatLane::Trajectory => {
                crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::TRAJ, &app.traj_scroll, cx)
            }
            ChatLane::Tasks => crate::smooth_scroll::animate_to_top(crate::smooth_scroll::PAGE, &app.page_scroll, cx),
        }
    } else {
        crate::smooth_scroll::animate_to_top(crate::smooth_scroll::PAGE, &app.page_scroll, cx);
    }
    app.state.scrolled = false;
    cx.notify();
}

fn should_scroll_tab_to_rest(state: &UiState, tab: Tab) -> bool {
    state.tab == tab && !state.has_open_page()
}

fn handle_nav_tab_click(app: &mut SeimeiApp, tab: Tab, cx: &mut Context<SeimeiApp>) {
    if should_scroll_tab_to_rest(&app.state, tab) {
        app.state.drawer_open = false;
        scroll_active_tab_to_rest(app, cx);
    } else {
        app.navigate_tab(tab, cx);
    }
}

pub fn render_rail(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    div()
        .w(px(280.0))
        .flex_none()
        .h_full()
        .bg(t.surface)
        .border_r_1()
        .border_color(t.container_high)
        .flex()
        .flex_col()
        .child(drawer_scroll_with_fade(app, t.surface, t.container, cx))
        .child(drawer_footer(app, cx))
}

/// Renders the compact modal drawer (<1080px) with FocusHandle keyboard trapping, exact width, and spring entrance.
pub fn render_modal_drawer_focused(
    app: &SeimeiApp,
    focus_handle: &FocusHandle,
    viewport_width: f32,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let reduced = is_reduced_motion();
    let panel_w = 340.0_f32.min((viewport_width - 56.0).max(240.0));

    let panel = div()
        .relative()
        .w(px(panel_w))
        .h_full()
        .bg(t.container)
        .rounded_r(px(M3Shape::LG))
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(drawer_scroll_with_fade(app, t.container, t.container_high, cx))
        .child(drawer_footer(app, cx));

    let animated_panel =
        panel.with_animation("modal-drawer-enter", drawer_enter_animation(reduced), move |el, delta| {
            if reduced { el } else { el.ml(px((delta - 1.0) * panel_w)) }
        });

    let overlay = div().absolute().inset_0().occlude().track_focus(focus_handle).on_key_down(cx.listener(
        |app, ev: &KeyDownEvent, _, cx| {
            if is_emergency_stop_key(ev) {
                return;
            }
            if ev.keystroke.key.as_str() == "escape" {
                cx.stop_propagation();
                app.state.drawer_open = false;
                cx.notify();
                return;
            }
            cx.stop_propagation();
        },
    ));

    let scrim = div()
        .id("drawer-scrim")
        .absolute()
        .inset_0()
        .bg(gpui::black().with_alpha(0.5))
        .on_click(cx.listener(|app, _, _, cx| {
            app.state.drawer_open = false;
            cx.notify();
        }))
        .with_animation("drawer-scrim-fade", scrim_fade_animation(reduced), move |el, delta| {
            if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
        });

    overlay.child(scrim).child(animated_panel)
}

/// Wraps the scrollable drawer body with a 28px bottom fade gradient matching `.dscroll.has-more` (`P2-C06`).
fn drawer_scroll_with_fade(
    app: &SeimeiApp,
    panel_bg: gpui::Hsla,
    item_surface: gpui::Hsla,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let fade =
        linear_gradient(180.0, linear_color_stop(panel_bg.with_alpha(0.0), 0.0), linear_color_stop(panel_bg, 1.0));
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(drawer_scroll_body(app, item_surface, cx))
        .child(div().absolute().left_0().right_0().bottom_0().h(px(28.0)).bg(fade))
}

fn drawer_item(id: impl Into<ElementId>, active: bool, t: &SeimeiTheme) -> Stateful<Div> {
    let fg = if active { t.on_primary_container } else { t.text_2 };
    let bg = if active { t.primary_container } else { fg.with_alpha(0.0) };
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    let reduced = is_reduced_motion();
    let el = M3Type::LABEL_LG.apply(
        div()
            .id(id)
            .w_full()
            .min_h(px(52.0))
            .px(px(16.0))
            .rounded(px(26.0))
            .bg(bg)
            .text_color(fg)
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press)),
    );
    if reduced { el } else { el.transitions(|tr| tr.bg(effects_fast())) }
}

fn section_head(id: impl Into<ElementId>, label: &'static str, active: bool, t: &SeimeiTheme) -> Stateful<Div> {
    let fg = if active { t.on_primary_container } else { t.text_3 };
    let sl_fg = if active { fg } else { t.text };
    let bg = if active { t.primary_container } else { sl_fg.with_alpha(0.0) };
    let hover = state_layer_hover(sl_fg, bg);
    let press = state_layer_press(sl_fg, bg);
    let chev_color = if active { fg } else { fg.with_alpha(0.7) };
    let reduced = is_reduced_motion();
    let el = M3Type::LABEL_MD
        .apply(
            div()
                .id(id)
                .w_full()
                .min_h(px(48.0))
                .px(px(16.0))
                .rounded(px(24.0))
                .bg(bg)
                .text_color(fg)
                .flex()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press)),
        )
        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .child(label)
        .child(icon(Icon::ChevronRight, 18.0, chev_color));
    if reduced { el } else { el.transitions(|tr| tr.bg(effects_fast())) }
}

fn divider(t: &SeimeiTheme) -> Div {
    div().mx(px(16.0)).my(px(6.0)).h(px(1.0)).bg(t.container_high)
}

fn trailing_meta(text: String, color: gpui::Hsla) -> Div {
    div().flex_none().font(tabular_font()).text_size(px(12.0)).line_height(px(16.0)).text_color(color).child(text)
}

fn drawer_scroll_body(app: &SeimeiApp, item_surface: gpui::Hsla, cx: &mut Context<SeimeiApp>) -> Stateful<Div> {
    let t = &app.theme;
    let tab = app.state.tab;
    let open = app.state.detail.as_ref().map(|d| &d.kind);
    let open_swarm = app.state.open_swarm_id.as_deref();
    let has_open_page = app.state.has_open_page();
    let now = now_secs();
    let reduced = is_reduced_motion();

    let drawer_handle = crate::smooth_scroll::handle_for(crate::smooth_scroll::DRAWER);
    let mut list = crate::smooth_scroll::bind(
        div()
            .id("drawer-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(12.0))
            .pt(px(12.0))
            .pb(px(24.0))
            .flex()
            .flex_col(),
        crate::smooth_scroll::DRAWER,
        &drawer_handle,
    );

    // M3E Split Button for Main Chat + New project (2px gap, 26px outer pill / 4px inner corners, 12px press morph).
    let chat_on = tab == Tab::Chat && app.state.active_thread.is_none() && !has_open_page;
    let main_cards = main_pending_cards_count(&app.state);
    let main_badge = if main_cards > 0 { main_cards } else { seimei_news_count(&app.state) };
    let (split_bg, split_fg) =
        if chat_on { (t.primary_container, t.on_primary_container) } else { (item_surface, t.text_2) };
    let split_hover = state_layer_hover(split_fg, split_bg);
    let split_press = state_layer_press(split_fg, split_bg);
    let mut seimei_btn = M3Type::LABEL_LG
        .apply(
            div()
                .id("nav-chat")
                .flex_1()
                .min_w_0()
                .min_h(px(52.0))
                .px(px(16.0))
                .rounded_tl(px(26.0))
                .rounded_bl(px(26.0))
                .rounded_tr(px(M3Shape::XS))
                .rounded_br(px(M3Shape::XS))
                .bg(split_bg)
                .text_color(split_fg)
                .flex()
                .items_center()
                .gap(px(12.0))
                .cursor_pointer()
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(split_hover))
                .active(move |s| {
                    let s = s.bg(split_press);
                    if reduced { s } else { s.rounded_tr(px(M3Shape::MD)).rounded_br(px(M3Shape::MD)) }
                }),
        )
        .font_weight(if chat_on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .child(icon(Icon::Mark, 22.0, split_fg))
        .child(div().flex_1().truncate().child(app.state.brand.clone()))
        .on_click(cx.listener(|app, _, _, cx| {
            if app.state.tab == Tab::Chat && app.state.active_thread.is_none() && !app.state.has_open_page() {
                app.state.drawer_open = false;
                scroll_active_tab_to_rest(app, cx);
            } else {
                app.select_thread(None, false, None, cx);
            }
        }));
    if main_badge > 0 && !chat_on {
        seimei_btn = seimei_btn.child(count_badge(main_badge, main_cards > 0, t));
    }
    let seimei_btn =
        if reduced { seimei_btn } else { seimei_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast())) };

    let add_btn = div()
        .id("nav-new-thread")
        .flex_none()
        .w(px(48.0))
        .min_h(px(52.0))
        .rounded_tl(px(M3Shape::XS))
        .rounded_bl(px(M3Shape::XS))
        .rounded_tr(px(26.0))
        .rounded_br(px(26.0))
        .bg(split_bg)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .focus_visible(|s| focus_ring_style(s, t))
        .hover(move |s| s.bg(split_hover))
        .active(move |s| {
            let s = s.bg(split_press);
            if reduced { s } else { s.rounded_tl(px(M3Shape::MD)).rounded_bl(px(M3Shape::MD)) }
        })
        .tooltip(tooltip_view("New project", t))
        .child(icon(Icon::Plus, 20.0, split_fg))
        .on_click(cx.listener(|app, _, _, cx| app.open_create_thread_sheet(cx)));
    let add_btn =
        if reduced { add_btn } else { add_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast())) };
    list = list.child(div().w_full().flex().items_center().gap(px(2.0)).child(seimei_btn).child(add_btn));

    // M3E Segmented List for per-project threads (2px gap, 16px outer / 4px inner, Full pill when selected).
    let mut open_threads: Vec<&seimei_client::models::ThreadInfo> =
        app.state.threads.iter().filter(|x| !x.archived).collect();
    open_threads.sort_by(|a, b| {
        b.pinned.cmp(&a.pinned).then_with(|| {
            let ta = if a.updated > 0.0 { a.updated } else { a.created };
            let tb = if b.updated > 0.0 { b.updated } else { b.created };
            tb.total_cmp(&ta)
        })
    });
    if !open_threads.is_empty() || app.state.threads_archived_count > 0 {
        let mut group_wrap = div().w_full().mt(px(8.0)).mb(px(4.0)).flex().flex_col();
        if !open_threads.is_empty() {
            let count = open_threads.len();
            let mut seg = div().w_full().flex().flex_col().gap(px(2.0));
            for (idx, th) in open_threads.into_iter().enumerate() {
                let tid = th.id.clone();
                let active =
                    tab == Tab::Chat && app.state.active_thread.as_deref() == Some(th.id.as_str()) && !has_open_page;
                let is_working = th.busy || matches!(th.state.as_str(), "running" | "starting");
                let has_cards = th.pending_cards > 0;
                let has_unread = th.unread > 0 && !active;
                let (base_bg, lbl_col) = if active {
                    (t.primary_container, t.on_primary_container)
                } else if has_cards {
                    (t.warn_container, t.on_warn_container)
                } else {
                    (item_surface, t.text)
                };
                let hover_bg = state_layer_hover(lbl_col, base_bg);
                let press_bg = state_layer_press(lbl_col, base_bg);
                let press_radius = if active { M3Shape::LG } else { M3Shape::MD };
                let ctx_id = th.id.clone();
                let ctx_title = th.name.clone();
                let ctx_pinned = th.pinned;

                let base_el = div()
                    .id(ElementId::Name(SharedString::from(format!("nav-thread-{}", th.id))))
                    .w_full()
                    .min_h(px(48.0))
                    .px(px(16.0))
                    .bg(base_bg);
                let shaped = if active {
                    base_el.rounded(px(24.0))
                } else {
                    apply_stateful_group_radii(base_el, idx, count, M3Shape::LG, M3Shape::XS)
                };
                let mut row = M3Type::LABEL_LG
                    .apply(
                        shaped
                            .text_color(lbl_col)
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .cursor_pointer()
                            .focus_visible(|s| focus_ring_style(s, t))
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| {
                                let s = s.bg(press_bg);
                                if reduced { s } else { s.rounded(px(press_radius)) }
                            }),
                    )
                    .font_weight(if active || has_unread || has_cards {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .child(div().flex_1().min_w_0().truncate().child(th.name.clone()))
                    .on_click(cx.listener(move |app, _, _, cx| app.select_thread(Some(tid.clone()), false, None, cx)))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |app, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            app.state.agent_row_menu = Some(RowContextMenu {
                                kind: RowMenuKind::Thread(ctx_id.clone()),
                                title: ctx_title.clone(),
                                archived: false,
                                pinned: ctx_pinned,
                                x: ev.position.x.into(),
                                y: ev.position.y.into(),
                            });
                            cx.notify();
                        }),
                    );
                if let Some(cwd) = th.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    row = row.tooltip(tooltip_view(cwd.to_string(), t));
                }
                if is_working && !has_cards {
                    row = row.child(div().flex_none().size(px(8.0)).rounded_full().bg(if active {
                        t.on_primary_container
                    } else {
                        t.primary
                    }));
                }
                if has_cards {
                    row = row.child(count_badge(th.pending_cards, true, t));
                } else if has_unread {
                    row = row.child(count_badge(th.unread, false, t));
                }
                let row =
                    if reduced { row } else { row.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast())) };
                seg = seg.child(row);
            }
            group_wrap = group_wrap.child(seg);
        }

        if app.state.threads_archived_count > 0 {
            let open_arch = app.state.drawer_archived_threads_open;
            let arch_hover = state_layer_hover(t.text, gpui::transparent_black());
            let arch_press = state_layer_press(t.text, gpui::transparent_black());
            let arch_btn = M3Type::LABEL_MD
                .apply(
                    div()
                        .id("nav-threads-arch")
                        .w_full()
                        .mt(px(4.0))
                        .min_h(px(36.0))
                        .px(px(16.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(t.text_3)
                        .cursor_pointer()
                        .focus_visible(|s| focus_ring_style(s, t))
                        .hover(move |s| s.bg(arch_hover))
                        .active(move |s| s.bg(arch_press)),
                )
                .child(icon(if open_arch { Icon::ChevronDown } else { Icon::ChevronRight }, 16.0, t.text_3))
                .child(div().flex_1().truncate().child(format!("Archived ({})", app.state.threads_archived_count)))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.state.drawer_archived_threads_open = !app.state.drawer_archived_threads_open;
                    if app.state.drawer_archived_threads_open {
                        app.refresh_threads(cx);
                    }
                    cx.notify();
                }));
            group_wrap = group_wrap.child(arch_btn);

            if open_arch {
                let mut archived_threads: Vec<&seimei_client::models::ThreadInfo> =
                    app.state.threads_all.iter().filter(|x| x.archived).collect();
                archived_threads.sort_by(|a, b| {
                    let ta = if a.updated > 0.0 { a.updated } else { a.created };
                    let tb = if b.updated > 0.0 { b.updated } else { b.created };
                    tb.total_cmp(&ta)
                });
                let acount = archived_threads.len();
                if acount > 0 {
                    let mut aseg = div().w_full().mt(px(2.0)).flex().flex_col().gap(px(2.0));
                    for (idx, th) in archived_threads.into_iter().enumerate() {
                        let tid = th.id.clone();
                        let active = tab == Tab::Chat
                            && app.state.active_thread.as_deref() == Some(th.id.as_str())
                            && !has_open_page;
                        let ctx_id = th.id.clone();
                        let ctx_title = th.name.clone();
                        let ctx_pinned = th.pinned;
                        let (base_bg, fg) = if active {
                            (t.primary_container, t.on_primary_container)
                        } else {
                            (item_surface, t.text_3)
                        };
                        let hover_bg = state_layer_hover(fg, base_bg);
                        let press_bg = state_layer_press(fg, base_bg);
                        let base_el = div()
                            .id(ElementId::Name(SharedString::from(format!("nav-thread-arch-{}", th.id))))
                            .w_full()
                            .min_h(px(40.0))
                            .px(px(16.0))
                            .bg(base_bg);
                        let shaped = if active {
                            base_el.rounded(px(20.0))
                        } else {
                            apply_stateful_group_radii(base_el, idx, acount, M3Shape::LG, M3Shape::XS)
                        };
                        let mut arow = M3Type::LABEL_MD
                            .apply(
                                shaped
                                    .text_color(fg)
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .cursor_pointer()
                                    .focus_visible(|s| focus_ring_style(s, t))
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| {
                                        let s = s.bg(press_bg);
                                        if reduced { s } else { s.rounded(px(M3Shape::MD)) }
                                    }),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(th.name.clone()))
                            .on_click(
                                cx.listener(move |app, _, _, cx| app.select_thread(Some(tid.clone()), false, None, cx)),
                            )
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |app, ev: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    app.state.agent_row_menu = Some(RowContextMenu {
                                        kind: RowMenuKind::Thread(ctx_id.clone()),
                                        title: ctx_title.clone(),
                                        archived: true,
                                        pinned: ctx_pinned,
                                        x: ev.position.x.into(),
                                        y: ev.position.y.into(),
                                    });
                                    cx.notify();
                                }),
                            );
                        if let Some(cwd) = th.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            arow = arow.tooltip(tooltip_view(cwd.to_string(), t));
                        }
                        let arow = if reduced {
                            arow
                        } else {
                            arow.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()))
                        };
                        aseg = aseg.child(arow);
                    }
                    group_wrap = group_wrap.child(aseg);
                }
            }
        }
        list = list.child(group_wrap);
    }

    // Search item.
    list = list.child(divider(t));
    let search_on = tab == Tab::Search && !has_open_page;
    list = list.child(
        drawer_item("nav-search", search_on, t)
            .child(icon(Icon::Search, 22.0, if search_on { t.on_primary_container } else { t.text_3 }))
            .child(div().flex_1().truncate().child("Search"))
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Search, cx))),
    );

    // Agents section (top 4 prioritized: ask -> work -> newest; swarm members collapse into their swarm row).
    list = list.child(divider(t)).child(
        section_head("nav-agents", "Agents", tab == Tab::Agents && !has_open_page, t)
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Agents, cx))),
    );
    for ag in recent_drawer_agents(app) {
        let active = match (&ag.kind, open, open_swarm) {
            (AgentRef::Worker(id), Some(DetailKind::Worker(oid)), _) => id == oid,
            (AgentRef::Session(pid), Some(DetailKind::Session(opid)), _) => pid == opid,
            (AgentRef::Swarm(id), _, Some(oid)) => id == oid,
            _ => false,
        };
        let time_txt = if ag.state == "done" { when_local(ag.since, now) } else { short_elapsed(ag.since, now) };
        let badge = mini_agent_tile(&ag, t, app.freeze_motion);
        let name_color = if ag.state == "ask" { t.warn } else { t.text };
        let kind_click = ag.kind.clone();
        let row = drawer_item(ElementId::Name(SharedString::from(format!("nav-ag-{}", ag.key))), active, t)
            .child(badge)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .child(div().text_color(name_color).font_weight(FontWeight::MEDIUM).truncate().child(ag.name))
                    .when(!ag.project.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w(px(40.0))
                                .text_size(px(12.0))
                                .line_height(px(16.0))
                                .text_color(t.text_2)
                                .truncate()
                                .child(ag.project),
                        )
                    }),
            )
            .child(trailing_meta(time_txt, t.text_3))
            .on_click(cx.listener(move |app, _, _, cx| match &kind_click {
                AgentRef::Worker(id) => app.open_worker_detail(id.clone(), cx),
                AgentRef::Session(pid) => app.open_session_detail(*pid, cx),
                AgentRef::Swarm(id) => app.open_swarm_detail(id.clone(), cx),
            }));
        list = list.child(row);
    }

    // Watches section (22px icons + trailing due(w.at) on timers matching web/drawer.js:195-206).
    list = list.child(divider(t)).child(
        section_head("nav-watches", "Watches", tab == Tab::Watches && !has_open_page, t)
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Watches, cx))),
    );
    for w in app.state.watches.iter().take(RECENT_WATCHES) {
        let ic = match w.group.as_str() {
            "time" => Icon::Timer,
            "exits" => Icon::Terminal,
            "hook" => Icon::Webhook,
            "reboot" => Icon::Reboot,
            _ => Icon::Bell,
        };
        let due_txt = if w.group == "time" { w.at.map(|ts| reset_clock_local(ts, now)) } else { None };
        let mut row = drawer_item(ElementId::Name(SharedString::from(format!("nav-watch-{}", w.id))), false, t)
            .child(icon(ic, 22.0, t.text_3))
            .child(div().flex_1().min_w_0().truncate().child(w.title.clone()))
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Watches, cx)));
        if let Some(due) = due_txt {
            row = row.child(trailing_meta(due, t.text_3));
        }
        list = list.child(row);
    }

    // Files item.
    let files_on = tab == Tab::Files && !has_open_page;
    list = list.child(divider(t)).child(
        drawer_item("nav-files", files_on, t)
            .child(icon(Icon::Files, 22.0, if files_on { t.on_primary_container } else { t.text_3 }))
            .child(div().flex_1().child("Files"))
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Files, cx))),
    );

    list
}

fn drawer_footer(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let tab = app.state.tab;
    let open = app.state.has_open_page();

    let usage_on = tab == Tab::Usage && !open;
    let ring_info = app.state.drawer_usage_ring();
    let (frac, pct_text, ring_color, text_color) = match ring_info {
        Some((f, pct, "bad")) => (f, Some(pct), t.error, t.error),
        Some((f, pct, "warn")) => (f, Some(pct), t.warn, t.warn),
        Some((f, pct, _)) => (f, Some(pct), t.text_2, t.text_3),
        None => (0.0, None, gpui::transparent_black(), t.text_3),
    };

    let mut usage_btn = drawer_item("nav-usage", usage_on, t)
        .child(circular_ring_animated(
            "drawer-usage-ring",
            24.0,
            2.4,
            frac,
            t.outline_variant,
            ring_color,
            app.freeze_motion,
        ))
        .child(div().flex_1().child("Usage"))
        .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Usage, cx)));
    if let Some(pct) = pct_text {
        usage_btn = usage_btn.child(trailing_meta(pct, text_color));
    }

    let settings_on = tab == Tab::Settings && !open;
    let settings_btn = drawer_item("nav-settings", settings_on, t)
        .child(icon(Icon::Settings, 22.0, if settings_on { t.on_primary_container } else { t.text_3 }))
        .child(div().flex_1().child("Settings"))
        .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Settings, cx)));

    div()
        .flex_none()
        .px(px(12.0))
        .pt(px(4.0))
        .pb(px(12.0))
        .border_t_1()
        .border_color(t.container_high)
        .flex()
        .flex_col()
        .child(usage_btn)
        .child(settings_btn)
}

#[derive(Clone)]
enum AgentRef {
    Worker(String),
    Session(u64),
    Swarm(String),
}

struct DrawerAgent {
    key: String,
    kind: AgentRef,
    name: String,
    project: String,
    state: &'static str,
    end: String,
    bad: bool,
    since: f64,
}

#[derive(Clone, Copy)]
enum DrawerEntryKind {
    Worker,
    Session,
    Swarm,
}

fn recent_drawer_agents(app: &SeimeiApp) -> Vec<DrawerAgent> {
    // Select top RECENT_AGENTS by (rank, since) before allocating owned DrawerAgent strings.
    let mut ranked: Vec<(u8, f64, DrawerEntryKind, usize, &'static str)> =
        Vec::with_capacity(app.state.swarms.len() + app.state.workers.len() + app.state.sessions.len());
    for (idx, s) in app.state.swarms.iter().enumerate() {
        let any_asking = s.members.iter().any(|m| m.state == "asking");
        let (rank, st) = if any_asking {
            (0, "ask")
        } else if s.status == "running" {
            (1, "work")
        } else if s.status == "paused" {
            (2, "idle")
        } else {
            (2, "done")
        };
        let since = if s.updated_at > 0.0 { s.updated_at } else { s.created_at };
        ranked.push((rank, since, DrawerEntryKind::Swarm, idx, st));
    }
    for (idx, w) in app.state.workers.iter().enumerate() {
        if w.archived || w.state == "released" || crate::views::swarms::is_swarm_worker(w, &app.state.swarms) {
            continue;
        }
        let (rank, st) = match w.state.as_str() {
            "asking" => (0, "ask"),
            "running" | "starting" => (1, "work"),
            _ => (2, "done"),
        };
        let since = if w.updated > 0.0 { w.updated } else { w.created };
        ranked.push((rank, since, DrawerEntryKind::Worker, idx, st));
    }
    for (idx, s) in app.state.sessions.iter().enumerate() {
        if s.archived {
            continue;
        }
        let (rank, st) = if s.state.starts_with("waiting") || s.ask.is_some() {
            (0, "ask")
        } else if s.state == "busy" || s.state == "running" {
            (1, "work")
        } else {
            (2, "idle")
        };
        let since = if s.updated > 0.0 { s.updated } else { s.created };
        ranked.push((rank, since, DrawerEntryKind::Session, idx, st));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)));
    ranked.truncate(RECENT_AGENTS);

    ranked
        .into_iter()
        .map(|(_, since, kind, idx, state)| match kind {
            DrawerEntryKind::Swarm => {
                let s = &app.state.swarms[idx];
                let count = s.members.len();
                let sub = if count == 0 {
                    String::new()
                } else if count == 1 {
                    "1 agent".into()
                } else {
                    format!("{count} agents")
                };
                DrawerAgent {
                    key: format!("sw:{}", s.id),
                    kind: AgentRef::Swarm(s.id.clone()),
                    name: if s.title.is_empty() { "Swarm".into() } else { s.title.clone() },
                    project: sub,
                    state,
                    end: s.status.clone(),
                    bad: s.status == "stopped",
                    since,
                }
            }
            DrawerEntryKind::Worker => {
                let w = &app.state.workers[idx];
                let proj = w.project.as_deref().unwrap_or("");
                DrawerAgent {
                    key: format!("w:{}", w.id),
                    kind: AgentRef::Worker(w.id.clone()),
                    name: w.name.clone(),
                    project: if proj == w.name { String::new() } else { proj.to_string() },
                    state,
                    end: w.state.clone(),
                    bad: w.state == "failed",
                    since,
                }
            }
            DrawerEntryKind::Session => {
                let s = &app.state.sessions[idx];
                let proj = s.project.as_deref().unwrap_or("");
                DrawerAgent {
                    key: format!("s:{}", s.pid),
                    kind: AgentRef::Session(s.pid),
                    name: s.name.clone(),
                    project: if proj == s.name { String::new() } else { proj.to_string() },
                    state,
                    end: s.state.clone(),
                    bad: s.state == "failed",
                    since,
                }
            }
        })
        .collect()
}

fn finished_agent_icon(bad: bool, end: &str) -> Icon {
    if bad {
        Icon::Alert
    } else {
        match end {
            "stopped" => Icon::StopSquare,
            "interrupted" => Icon::Interrupted,
            _ => Icon::Check,
        }
    }
}

fn mini_agent_tile(ag: &DrawerAgent, t: &SeimeiTheme, freeze_motion: bool) -> AnyElement {
    let shape = shape_of(&ag.name);
    let ph = phase_ms(&ag.name);
    if matches!(ag.kind, AgentRef::Swarm(_)) {
        let (bg, fg, spinning) = match ag.state {
            "ask" => (t.warn, t.on_warn, false),
            "work" => (t.primary, t.on_primary, true),
            "idle" => (t.warn_container, t.on_warn_container, false),
            _ if ag.bad => (t.error_container, t.on_error_container, false),
            _ => (t.container_high, t.text_3, false),
        };
        return shaped_badge(shape, 28.0, bg, fg, Some((Icon::Swarm, 16.0)), spinning, ph, freeze_motion)
            .into_any_element();
    }
    let badge_spec = match ag.state {
        "ask" => Some((t.warn, t.on_warn, Icon::Question, false)),
        "work" => Some((t.primary, t.on_primary, Icon::Spark, true)),
        "idle" => Some((t.container_highest, t.text_2, Icon::Clock, false)),
        _ => None,
    };
    if let Some((bg, fg, ic, spinning)) = badge_spec {
        return shaped_badge(shape, 28.0, bg, fg, Some((ic, 16.0)), spinning, ph, freeze_motion).into_any_element();
    }
    let ic = finished_agent_icon(ag.bad, &ag.end);
    let (bg, fg) = if ag.bad { (t.error_container, t.on_error_container) } else { (t.container_high, t.text_3) };
    div()
        .flex_none()
        .size(px(28.0))
        .rounded_full()
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(ic, 16.0, fg))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_agent_icons_distinguish_end_states() {
        assert_eq!(finished_agent_icon(true, "failed"), Icon::Alert);
        assert_eq!(finished_agent_icon(false, "stopped"), Icon::StopSquare);
        assert_eq!(finished_agent_icon(false, "interrupted"), Icon::Interrupted);
        assert_eq!(finished_agent_icon(false, "done"), Icon::Check);
    }

    #[test]
    fn nav_click_on_active_tab_navigates_when_swarm_page_is_open() {
        let mut s = UiState { tab: Tab::Chat, ..Default::default() };
        assert!(should_scroll_tab_to_rest(&s, Tab::Chat));
        assert!(!should_scroll_tab_to_rest(&s, Tab::Agents));

        s.open_swarm_id = Some("sw1".into());
        assert!(!should_scroll_tab_to_rest(&s, Tab::Chat));

        s.tab = Tab::Agents;
        assert!(!should_scroll_tab_to_rest(&s, Tab::Agents));
    }
}
