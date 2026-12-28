//! Swarms UI: Agents/Chat summary cards, `[swarm: title]` pills, Tasks chips, Trajectory rows,
//! full-screen swarm page (roster, board, actions, composer), and worktree-aware close sheet.

use gpui::prelude::*;
use gpui::{AnimationExt, Context, Div, ElementId, FontWeight, Hsla, MouseButton, SharedString, div, px};
use seimei_client::format::{clock_local, phase_ms, shape_of};
use seimei_client::models::{EventRecord, SwarmInfo, SwarmMemberInfo, WorkerInfo};

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::markdown::render_markdown;
use crate::components::widgets::{focus_ring_style, icon_btn, modal_sheet, text_btn, tonal_pill};
use crate::motion::{effects_fast, fade_in_fast_animation, is_reduced_motion, spatial_fast};
use crate::shapes::shaped_badge;
use crate::theme::{AlphaExt, M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press, tabular_font};

fn is_member_busy(state: &str) -> bool {
    matches!(state, "starting" | "running" | "asking")
}

/// Whether a swarm has reached a terminal state and should no longer pin a live
/// summary card at the bottom of the Chat timeline. Settled swarms (stopped/done)
/// remain visible on the Agents page; the web keeps their chat cards at the
/// chronological position where they first appeared, but the desktop timeline is
/// re-rendered declaratively each frame, so a settled card would otherwise stay
/// stuck below all newer messages forever.
pub(crate) fn is_swarm_settled(status: &str) -> bool {
    matches!(status, "stopped" | "done" | "closed")
}

/// Formats compact token counts matching `web/swarms.js`.
pub(crate) fn fmt_tokens_short(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{}k", (n as f64 / 1e3).round() as u64)
    } else {
        n.to_string()
    }
}

/// Formats compact USD cost matching `web/swarms.js`.
pub(crate) fn fmt_usd_short(n: f64) -> String {
    if n >= 100.0 { format!("${}", n.round() as i64) } else { format!("${n:.2}") }
}

/// Summarizes member states into `"2 working · 1 asking · 1 done"` (only states present).
pub(crate) fn member_roll(members: &[SwarmMemberInfo]) -> String {
    let mut work = 0usize;
    let mut asking = 0usize;
    let mut done = 0usize;
    let mut gone = 0usize;
    for m in members {
        if m.state == "asking" {
            asking += 1;
        } else if is_member_busy(&m.state) {
            work += 1;
        } else if m.state == "gone" {
            gone += 1;
        } else {
            done += 1;
        }
    }
    let mut parts = Vec::new();
    if work > 0 {
        parts.push(format!("{work} working"));
    }
    if asking > 0 {
        parts.push(format!("{asking} asking"));
    }
    if done > 0 {
        parts.push(format!("{done} done"));
    }
    if gone > 0 {
        parts.push(format!("{gone} gone"));
    }
    parts.join(" \u{00B7} ")
}

/// Returns true when `w` belongs to any swarm (via `swarm_id`, legacy `swarm`, or live roster membership).
pub(crate) fn is_swarm_worker(w: &WorkerInfo, swarms: &[SwarmInfo]) -> bool {
    w.swarm_id.as_deref().is_some_and(|s| !s.is_empty())
        || w.extra.get("swarm").and_then(serde_json::Value::as_str).is_some_and(|s| !s.is_empty())
        || swarms.iter().any(|s| s.members.iter().any(|m| m.worker_id == w.id))
}

/// Resolves a swarm's title from live state or a fallback hint.
pub(crate) fn resolve_swarm_title(app: &SeimeiApp, swarm_id: &str, hint: Option<&str>) -> Option<String> {
    if let Some(h) = hint.filter(|s| !s.is_empty()) {
        return Some(h.to_string());
    }
    app.state.swarms.iter().find(|s| s.id == swarm_id).map(|s| s.title.clone()).filter(|s| !s.is_empty())
}

/// Returns true when a tool call name refers to the swarm MCP tool family (`(^|__)swarm(_|$)`).
pub(crate) fn is_swarm_tool_name(name: &str) -> bool {
    let tail = name.rsplit("__").next().unwrap_or(name);
    tail == "swarm" || tail.starts_with("swarm_")
}

/// Computes the compact Trajectory row label for a swarm tool call or `type == "swarm"` event.
pub(crate) fn swarm_traj_label(ev: &EventRecord) -> Option<String> {
    if ev.kind == "tool" {
        let name = ev.str_field("name").unwrap_or("");
        if is_swarm_tool_name(name) {
            let summary = ev.str_field("summary").filter(|s| !s.is_empty()).unwrap_or("call");
            return Some(format!("swarm: {summary}"));
        }
        return None;
    }
    if ev.kind == "swarm" {
        let ev_name = ev.str_field("event").unwrap_or("");
        let what = match ev_name {
            "created" => "created".to_string(),
            "post" => {
                let from = ev.from_str().or_else(|| ev.str_field("from")).unwrap_or("");
                if from.is_empty() { "post".into() } else { format!("post from {from}") }
            }
            "paused" => "paused".into(),
            "resumed" => "resumed".into(),
            "stopped" => "stopped".into(),
            "done" => "settled".into(),
            "closed" => "closed".into(),
            other => other.to_string(),
        };
        let mut label = format!("swarm {what}");
        if ev_name == "post"
            && let Some(txt) = ev.text.as_deref().filter(|s| !s.is_empty())
        {
            let snippet: String = txt.chars().take(80).collect();
            label.push_str(&format!(": {snippet}"));
        }
        return Some(label);
    }
    None
}

fn status_badge_colors(status: &str, t: &SeimeiTheme) -> (Hsla, Hsla) {
    match status {
        "running" => (t.primary_container, t.on_primary_container),
        "paused" => (t.warn_container, t.on_warn_container),
        "done" => (t.ok_container, t.on_ok_container),
        "stopped" => (t.error_container, t.on_error_container),
        _ => (t.container_high, t.text_2),
    }
}

fn tile_colors(status: &str, t: &SeimeiTheme) -> (Hsla, Hsla) {
    match status {
        "paused" => (t.warn.with_alpha(0.18), t.warn),
        "done" => (t.container_high, t.text_3),
        "stopped" => (t.error.with_alpha(0.18), t.error),
        _ => (t.primary.with_alpha(0.18), t.primary),
    }
}

fn member_dot_color(state: &str, t: &SeimeiTheme) -> Hsla {
    match state {
        "starting" | "running" => t.primary,
        "asking" => t.warn,
        "done" | "idle" => t.ok,
        "failed" | "gone" => t.error,
        _ => t.text_3,
    }
}

fn render_status_badge(status: &str, t: &SeimeiTheme) -> Div {
    let (bg, fg) = status_badge_colors(status, t);
    let label = if status.is_empty() {
        "Running".to_string()
    } else {
        let mut chars = status.chars();
        match chars.next() {
            Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
            None => String::new(),
        }
    };
    div()
        .flex_none()
        .px(px(10.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::MEDIUM)
        .child(label)
}

/// Renders one swarm summary card (Agents page when `!in_chat`, Chat lane when `in_chat`).
pub(crate) fn render_swarm_card(
    app: &SeimeiApp,
    s: &SwarmInfo,
    in_chat: bool,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let reduced = is_reduced_motion();
    let title = if s.title.is_empty() { "Swarm" } else { s.title.as_str() };
    let (tile_bg, tile_fg) = tile_colors(&s.status, t);
    let shape_seed = if !s.title.is_empty() { s.title.as_str() } else { s.id.as_str() };
    let tile = shaped_badge(
        shape_of(shape_seed),
        44.0,
        tile_bg,
        tile_fg,
        Some((Icon::Swarm, 22.0)),
        s.status == "running" && !app.freeze_motion && !in_chat,
        phase_ms(shape_seed),
        app.freeze_motion,
    );

    let top = div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.0))
        .min_w_0()
        .child(tile)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    M3Type::TITLE_SM
                        .apply(div().w_full().font_weight(FontWeight::SEMIBOLD).text_color(t.text))
                        .child(title.to_string()),
                )
                .when(!s.goal.is_empty(), |el| {
                    // w_full() constrains the text to the titles column width so it wraps
                    // instead of clipping at the right edge (web: overflow-wrap: anywhere
                    // + -webkit-line-clamp: 2; GPUI has no overflow-wrap equivalent).
                    el.child(
                        M3Type::BODY_MD
                            .apply(div().w_full().text_color(t.text_2).line_clamp(2))
                            .child(s.goal.clone()),
                    )
                }),
        )
        .child(render_status_badge(&s.status, t));

    let mut meta_items: Vec<String> = Vec::new();
    let roll = member_roll(&s.members);
    if !roll.is_empty() {
        meta_items.push(roll);
    }
    if s.max_hops > 0 {
        meta_items.push(format!("hops {}/{}", s.hop_count, s.max_hops));
    }
    if s.cost_usd > 0.0 {
        meta_items.push(fmt_usd_short(s.cost_usd));
    }
    if s.tokens > 0 {
        meta_items.push(fmt_tokens_short(s.tokens));
    }

    let id_open = s.id.clone();
    let hover = state_layer_hover(t.text, t.container);
    let press = state_layer_press(t.text, t.container);
    let elem_id = if in_chat { format!("swarm-chat-{}", s.id) } else { format!("swarm-ag-{}", s.id) };

    let mut card = div()
        .id(ElementId::Name(SharedString::from(elem_id)))
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(M3Shape::LG_INC))
        .bg(t.container)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(top);

    if !meta_items.is_empty() {
        let mut meta = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap_x(px(12.0))
            .gap_y(px(4.0))
            .font(tabular_font())
            .text_size(px(13.0))
            .line_height(px(18.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text_3);
        for item in meta_items {
            meta = meta.child(item);
        }
        card = card.child(meta);
    }

    if in_chat {
        let btn = tonal_pill(ElementId::Name(SharedString::from(format!("swarm-go-{}", s.id))), "Open", t)
            .self_start()
            .h(px(40.0))
            .px(px(16.0))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.open_swarm_detail(id_open.clone(), cx);
            }));
        card = card.child(btn);
    } else {
        card = card
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover))
            .active(move |s| {
                let s = s.bg(press);
                if reduced { s } else { s.rounded(px(M3Shape::LG)) }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                app.open_swarm_detail(id_open.clone(), cx);
            }));
        if !reduced {
            card = card.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
    }

    card
}

/// Renders a `[swarm: title]` pill for approval and worker cards in Chat.
pub(crate) fn render_swarm_pill(
    app: &SeimeiApp,
    swarm_id: &str,
    title_hint: Option<&str>,
    id_key: String,
    cx: &mut Context<SeimeiApp>,
) -> Option<gpui::Stateful<Div>> {
    if swarm_id.is_empty() {
        return None;
    }
    let title = resolve_swarm_title(app, swarm_id, title_hint)?;
    let t = &app.theme;
    let sid = swarm_id.to_string();
    let hover = state_layer_hover(t.on_primary_container, t.primary_container);
    Some(
        div()
            .id(ElementId::Name(SharedString::from(format!("swpill-{id_key}"))))
            .flex_none()
            .min_h(px(24.0))
            .px(px(10.0))
            .py(px(1.0))
            .rounded_full()
            .bg(t.primary_container)
            .text_color(t.on_primary_container)
            .text_size(px(12.0))
            .line_height(px(16.0))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .items_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.open_swarm_detail(sid.clone(), cx);
            }))
            .child(format!("swarm: {title}")),
    )
}

/// Renders a compact swarm chip on a Tasks board row.
pub(crate) fn render_swarm_task_chip(
    app: &SeimeiApp,
    swarm_id: &str,
    title_hint: Option<&str>,
    id_key: String,
    cx: &mut Context<SeimeiApp>,
) -> Option<gpui::Stateful<Div>> {
    if swarm_id.is_empty() {
        return None;
    }
    let title = resolve_swarm_title(app, swarm_id, title_hint)?;
    let t = &app.theme;
    let sid = swarm_id.to_string();
    let hover = state_layer_hover(t.on_primary_container, t.primary_container);
    Some(
        div()
            .id(ElementId::Name(SharedString::from(format!("swchip-{id_key}"))))
            .flex_none()
            .min_h(px(22.0))
            .px(px(8.0))
            .py(px(1.0))
            .rounded_full()
            .bg(t.primary_container)
            .text_color(t.on_primary_container)
            .text_size(px(11.5))
            .line_height(px(16.0))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.open_swarm_detail(sid.clone(), cx);
            }))
            .child(icon(Icon::Swarm, 12.0, t.on_primary_container))
            .child(title),
    )
}

/// Renders a compact Trajectory row for a swarm tool call or `type == "swarm"` event.
pub(crate) fn render_swarm_traj_row(
    app: &SeimeiApp,
    ev: &EventRecord,
    cx: &mut Context<SeimeiApp>,
) -> Option<gpui::Stateful<Div>> {
    let label = swarm_traj_label(ev)?;
    let t = &app.theme;
    let swarm_id =
        ev.str_field("swarm_id").or_else(|| ev.str_field("swarm")).filter(|s| !s.is_empty()).map(String::from);
    let hover = state_layer_hover(t.text, t.container);
    let mut row = div()
        .id(ElementId::Name(SharedString::from(format!("swtraj-{}", ev.id_key()))))
        .self_start()
        .max_w_full()
        .min_h(px(44.0))
        .pl(px(14.0))
        .pr(px(8.0))
        .py(px(8.0))
        .rounded(px(M3Shape::MD))
        .bg(t.container)
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(icon(Icon::Swarm, 16.0, t.primary))
        .child(div().min_w_0().text_size(px(14.0)).line_height(px(20.0)).text_color(t.text_2).truncate().child(label))
        .child(icon(Icon::ChevronRight, 20.0, t.text_3));
    if let Some(sid) = swarm_id {
        row = row.cursor_pointer().hover(move |s| s.bg(hover)).on_click(cx.listener(move |app, _, _, cx| {
            app.open_swarm_detail(sid.clone(), cx);
        }));
    } else {
        row = row.opacity(0.7);
    }
    Some(row)
}

/// Renders the full-screen swarm page overlay (`#spage` equivalent).
pub(crate) fn render_swarm_page(
    app: &SeimeiApp,
    swarm: &SwarmInfo,
    wide_margins: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let reduced = is_reduced_motion();
    let margin_x = if wide_margins { 24.0 } else { 0.0 };
    let title = if swarm.title.is_empty() { "Swarm" } else { swarm.title.as_str() };

    let mut meta_parts = Vec::new();
    if swarm.max_hops > 0 {
        meta_parts.push(format!("hops {}/{}", swarm.hop_count, swarm.max_hops));
    }
    if swarm.cost_usd > 0.0 {
        meta_parts.push(fmt_usd_short(swarm.cost_usd));
    }
    if swarm.tokens > 0 {
        meta_parts.push(fmt_tokens_short(swarm.tokens));
    }

    let sub_row = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(8.0))
        .gap_y(px(4.0))
        .child(render_status_badge(&swarm.status, t))
        .when(!meta_parts.is_empty(), |el| {
            el.child(
                div()
                    .font(tabular_font())
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(t.text_3)
                    .child(meta_parts.join(" \u{00B7} ")),
            )
        })
        .when(!swarm.goal.is_empty(), |el| {
            el.child(
                div()
                    .w_full()
                    .text_size(px(13.0))
                    .line_height(px(18.0))
                    .text_color(t.text_2)
                    .truncate()
                    .child(swarm.goal.clone()),
            )
        });

    let bar = div()
        .flex_none()
        .w_full()
        .px(px(8.0))
        .py(px(8.0))
        .bg(t.surface)
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(icon_btn("swarm-back", Icon::Back, 22.0, t.text).on_click(cx.listener(|app, _, _, cx| {
            app.close_swarm_detail(cx);
        })))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(M3Type::TITLE_LG.apply(div().text_color(t.text).truncate()).child(title.to_string()))
                .child(sub_row),
        );

    let mut content = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col().gap(px(20.0));

    // Roster section: one pill per member with status dot; click opens its worker detail page.
    if !swarm.members.is_empty() {
        let mut pills = div().w_full().flex().flex_wrap().gap(px(8.0));
        let hover = state_layer_hover(t.text, t.container);
        let press = state_layer_press(t.text, t.container);
        for (mi, m) in swarm.members.iter().enumerate() {
            let wid = m.worker_id.clone();
            let dot_col = member_dot_color(&m.state, t);
            let mut pill = div()
                .id(ElementId::Name(SharedString::from(format!("sw-mem-{mi}-{}", m.worker_id))))
                .min_h(px(44.0))
                .pl(px(10.0))
                .pr(px(14.0))
                .py(px(6.0))
                .rounded_full()
                .bg(t.container)
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !wid.is_empty() {
                        app.open_worker_detail(wid.clone(), cx);
                    }
                }))
                .child(div().size(px(10.0)).flex_none().rounded_full().bg(dot_col))
                .child(M3Type::LABEL_LG.apply(div().text_color(t.text)).child(m.name.clone()))
                .when(!m.role.is_empty(), |el| {
                    el.child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child(m.role.clone()))
                });
            if !reduced {
                pill = pill.transitions(|tr| tr.bg(effects_fast()));
            }
            pills = pills.child(pill);
        }
        content = content.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    M3Type::TITLE_SM
                        .apply(div().px(px(4.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_3))
                        .child(format!("Roster ({})", swarm.members.len())),
                )
                .child(pills),
        );
    }

    // Board section: shared message feed with sender, timestamp, mention tags, and markdown body.
    let mut feed = div().w_full().flex().flex_col().gap(px(8.0));
    if swarm.board.is_empty() {
        feed = feed.child(
            div()
                .px(px(4.0))
                .py(px(8.0))
                .text_size(px(14.0))
                .text_color(t.text_3)
                .child("No posts yet. Say hello below."),
        );
    } else {
        for post in &swarm.board {
            let sender = if post.from == "coordinator" { "you" } else { post.from.as_str() };
            let head = div()
                .w_full()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(8.0))
                .child(
                    M3Type::LABEL_LG
                        .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text))
                        .child(sender.to_string()),
                )
                .when(post.ts > 0.0, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .font(tabular_font())
                            .text_size(px(12.0))
                            .text_color(t.text_3)
                            .child(clock_local(post.ts)),
                    )
                });
            let mut item = div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(M3Shape::LG))
                .bg(t.container)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(head);
            let visible_mentions: Vec<&String> = post.mentions.iter().filter(|m| m.as_str() != "coordinator").collect();
            if !visible_mentions.is_empty() {
                let mut mrow = div().w_full().flex().flex_wrap().gap(px(6.0));
                for m in visible_mentions {
                    mrow = mrow.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(M3Shape::XS))
                            .bg(t.primary_container)
                            .text_color(t.on_primary_container)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("@{m}")),
                    );
                }
                item = item.child(mrow);
            }
            item = item.child(render_markdown(
                &post.text,
                false,
                &format!("swp-{}-{}", swarm.id, post.id),
                t,
                &app.media,
                cx,
            ));
            feed = feed.child(item);
        }
    }
    content = content.child(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                M3Type::TITLE_SM
                    .apply(div().px(px(4.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_3))
                    .child(format!("Board ({})", swarm.board.len())),
            )
            .child(feed),
    );

    // Actions section: Pause, Resume (when paused), Stop, Close.
    let active = matches!(swarm.status.as_str(), "running" | "done");
    let can_pause = swarm.status == "running";
    let can_resume = swarm.status == "paused";
    let id_pause = swarm.id.clone();
    let id_resume = swarm.id.clone();
    let id_stop = swarm.id.clone();
    let id_close = swarm.id.clone();

    let mut pause_btn = tonal_pill("swarm-act-pause", "Pause", t);
    if can_pause {
        pause_btn = pause_btn.on_click(cx.listener(move |app, _, _, cx| {
            app.request_pause_swarm(id_pause.clone(), cx);
        }));
    } else {
        pause_btn = pause_btn.opacity(0.4).cursor_default();
    }

    let mut stop_btn = tonal_pill("swarm-act-stop", "Stop", t);
    if active {
        stop_btn = stop_btn.on_click(cx.listener(move |app, _, _, cx| {
            app.request_stop_swarm(id_stop.clone(), cx);
        }));
    } else {
        stop_btn = stop_btn.opacity(0.4).cursor_default();
    }

    let close_btn = text_btn("swarm-act-close", "Close", true, t).on_click(cx.listener(move |app, _, _, cx| {
        app.request_close_swarm(id_close.clone(), cx);
    }));

    let mut btns = div().w_full().flex().flex_wrap().items_center().gap(px(8.0)).child(pause_btn);
    if can_resume {
        btns = btns.child(tonal_pill("swarm-act-resume", "Resume", t).on_click(cx.listener(move |app, _, _, cx| {
            app.request_resume_swarm(id_resume.clone(), cx);
        })));
    }
    btns = btns.child(stop_btn).child(close_btn);
    content = content.child(btns);

    let main_scroll = crate::smooth_scroll::bind(
        div()
            .id("swarm-scroll")
            .flex_1()
            .min_h_0()
            .mx(px(margin_x))
            .rounded_t(px(M3Shape::XL))
            .bg(t.surface_low)
            .overflow_y_scroll()
            .px(px(16.0))
            .pt(px(16.0))
            .pb(px(40.0))
            .child(content),
        crate::smooth_scroll::SWARM,
        &app.swarm_scroll,
    );

    // Bottom composer dock: post as coordinator (@name or @all).
    let has_text = !app.swarm_composer_input.read(cx).value().trim().is_empty();
    let can_send = has_text && !app.state.swarm_posting;
    let send_bg = if can_send { t.primary } else { t.container_high };
    let send_fg = if can_send { t.on_primary } else { t.text_3 };
    let mut send_btn = div()
        .id("swarm-send")
        .size(px(48.0))
        .flex_none()
        .rounded_full()
        .bg(send_bg)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(Icon::Send, 20.0, send_fg));
    if can_send {
        let hover = state_layer_hover(send_fg, send_bg);
        let press = state_layer_press(send_fg, send_bg);
        send_btn = send_btn
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| {
                let s = s.bg(press);
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(|app, _, _, cx| {
                app.send_swarm_post(cx);
            }));
        if !reduced {
            send_btn = send_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
    }

    let foot = div()
        .flex_none()
        .w_full()
        .mx(px(margin_x))
        .bg(t.container)
        .rounded_t(px(M3Shape::XL))
        .px(px(16.0))
        .py(px(12.0))
        .child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .flex()
                .items_end()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(48.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(M3Shape::LG))
                        .bg(t.surface)
                        .child(app.swarm_composer_input.clone()),
                )
                .child(send_btn),
        );

    let page = div()
        .relative()
        .size_full()
        .bg(t.surface)
        .flex()
        .flex_col()
        .child(bar)
        .child(main_scroll)
        .child(foot)
        .with_animation(
            ElementId::Name(SharedString::from(format!("swarm-enter-{}", swarm.id))),
            fade_in_fast_animation(reduced),
            move |el, delta| {
                if reduced {
                    el
                } else {
                    let v = delta.clamp(0.0, 1.0);
                    el.opacity(v).mt(px((1.0 - v) * 10.0))
                }
            },
        );

    div().absolute().inset_0().occlude().child(page)
}

/// Modal sheet for closing a swarm that has worktree members (choose keep vs remove worktree folders).
pub(crate) fn render_close_swarm_sheet(app: &SeimeiApp, swarm_id: &str, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let title = resolve_swarm_title(app, swarm_id, None).unwrap_or_else(|| "swarm".into());
    let id_keep = swarm_id.to_string();
    let id_rm = swarm_id.to_string();
    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            M3Type::TITLE_LG
                .apply(div().text_color(t.text))
                .child(format!("Close \"{title}\"?")),
        )
        .child(
            M3Type::BODY_MD
                .apply(div().text_color(t.text_2))
                .child("The swarm leaves the board and its shikigami keep running outside it. Members with their own worktree have folders on disk; branches stay either way."),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(8.0))
                .child(text_btn("sw-close-cancel", "Cancel", false, t).on_click(cx.listener(|app, _, _, cx| {
                    app.state.sheet = None;
                    cx.notify();
                })))
                .child(tonal_pill("sw-close-keep", "Keep worktrees", t).on_click(cx.listener(move |app, _, _, cx| {
                    app.state.sheet = None;
                    app.execute_close_swarm(id_keep.clone(), false, cx);
                })))
                .child(
                    div()
                        .id("sw-close-rm")
                        .h(px(40.0))
                        .px(px(18.0))
                        .rounded_full()
                        .bg(t.error)
                        .text_color(t.on_error)
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(state_layer_hover(t.on_error, t.error)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.state.sheet = None;
                            app.execute_close_swarm(id_rm.clone(), true, cx);
                        }))
                        .child("Remove folders"),
                ),
        );

    modal_sheet(
        "close-swarm-sheet",
        460.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.sheet = None;
            cx.notify();
        }),
        body.into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_roll_formats_present_states_only() {
        let m = |state: &str| SwarmMemberInfo { state: state.into(), ..Default::default() };
        assert_eq!(member_roll(&[]), "");
        assert_eq!(member_roll(&[m("running"), m("starting"), m("done")]), "2 working \u{00B7} 1 done");
        assert_eq!(member_roll(&[m("asking"), m("failed"), m("gone")]), "1 asking \u{00B7} 1 done \u{00B7} 1 gone");
    }

    #[test]
    fn swarm_tool_name_matches_bare_and_mcp_names() {
        assert!(is_swarm_tool_name("swarm"));
        assert!(is_swarm_tool_name("swarm_post"));
        assert!(is_swarm_tool_name("mcp__seimei__swarm"));
        assert!(is_swarm_tool_name("mcp__seimei__swarm_read"));
        assert!(!is_swarm_tool_name("swarms_extra"));
        assert!(!is_swarm_tool_name("Bash"));
    }

    #[test]
    fn swarm_traj_label_formats_tool_and_board_events() {
        let tool_ev: EventRecord =
            serde_json::from_str(r#"{"id":1,"type":"tool","name":"mcp__seimei__swarm","summary":"create"}"#).unwrap();
        assert_eq!(swarm_traj_label(&tool_ev).as_deref(), Some("swarm: create"));

        let post_ev: EventRecord = serde_json::from_str(
            r#"{"id":2,"type":"swarm","event":"post","swarm":"sw1","from":"scout","text":"found the bug"}"#,
        )
        .unwrap();
        assert_eq!(swarm_traj_label(&post_ev).as_deref(), Some("swarm post from scout: found the bug"));

        let done_ev: EventRecord =
            serde_json::from_str(r#"{"id":3,"type":"swarm","event":"done","swarm":"sw1"}"#).unwrap();
        assert_eq!(swarm_traj_label(&done_ev).as_deref(), Some("swarm settled"));
    }

    #[test]
    fn compact_formatters_match_web_swarms() {
        assert_eq!(fmt_tokens_short(500), "500");
        assert_eq!(fmt_tokens_short(12_400), "12k");
        assert_eq!(fmt_tokens_short(2_500_000), "2.5M");
        assert_eq!(fmt_usd_short(0.42), "$0.42");
        assert_eq!(fmt_usd_short(142.6), "$143");
    }

    #[test]
    fn settled_swarm_statuses_are_filtered_from_chat_cards() {
        // Terminal states must not pin a card at the bottom of the chat timeline.
        assert!(is_swarm_settled("stopped"));
        assert!(is_swarm_settled("done"));
        assert!(is_swarm_settled("closed"));
        // Active/transient states keep their live card.
        assert!(!is_swarm_settled("running"));
        assert!(!is_swarm_settled("starting"));
        assert!(!is_swarm_settled("asking"));
        assert!(!is_swarm_settled("paused"));
        assert!(!is_swarm_settled(""));
    }

    #[test]
    fn chat_card_filter_excludes_settled_swarms() {
        let swarms = |statuses: &[&str]| -> Vec<SwarmInfo> {
            statuses
                .iter()
                .enumerate()
                .map(|(i, st)| SwarmInfo {
                    id: format!("sw{}", i),
                    status: st.to_string(),
                    ..Default::default()
                })
                .collect()
        };
        let list = swarms(&["running", "stopped", "done", "paused", "closed", "starting"]);
        let visible: Vec<&SwarmInfo> = list.iter().filter(|s| !is_swarm_settled(&s.status)).collect();
        let ids: Vec<&str> = visible.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["sw0", "sw3", "sw5"]);
        // All-settled list yields no chat cards (empty-state check uses the same filter).
        let all_settled = swarms(&["stopped", "done"]);
        assert!(!all_settled.iter().any(|s| !is_swarm_settled(&s.status)));
    }
}
