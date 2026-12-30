//! Detail page sheets (DetailInfo, ThreadTune) and project thread sheets (ThreadSettings, Create/Edit Thread).

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, FontWeight, SharedString, div, px};
use seimei_client::format::{
    at_local, capitalize_first, clock_local, duration, fmt_tokens, fmt_usd, home_path, human_effort, human_model,
    now_secs,
};
use serde_json::{Value, json};

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{
    apply_stateful_group_radii, connected_segmented_button, filled_pill, focus_ring_style, m3_switch, modal_sheet,
    text_btn, tonal_pill,
};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::state::{ActiveSheet, ConfirmAction, ConfirmDialog, DetailKind, RowMenuKind};
use crate::theme::{
    AlphaExt, M3Shape, M3Type, SeimeiTheme, mix_hsla, mono_font, state_layer_hover, state_layer_press, tabular_font,
};

fn mode_label(mode: &str) -> &str {
    match mode {
        "plan" => "Plan first",
        "default" | "" => "Ask first",
        "acceptEdits" => "Allow edits",
        "auto" => "Auto",
        "dontAsk" => "Allowed only",
        "bypassPermissions" => "Bypass",
        other => other,
    }
}

fn mode_note(mode: &str) -> &str {
    match mode {
        "plan" => "Propose a plan first",
        "default" | "" => "Ask before edits and commands",
        "acceptEdits" => "Commands still ask",
        "auto" => "Agent decides",
        "dontAsk" => "Never asks",
        "bypassPermissions" => "Deny rules still apply",
        _ => "",
    }
}

fn clean_card_label(card: &str) -> String {
    let trimmed = card.strip_prefix("wants to ").unwrap_or(card);
    trimmed.split(':').next().unwrap_or(trimmed).trim().to_string()
}

/// Returns true when a worker is in a non-active state and can be archived or unarchived.
fn worker_can_archive(state: &str) -> bool {
    !matches!(state, "starting" | "running" | "asking" | "released")
}

/// Returns true when a user session can be interrupted via `/stop`.
fn session_stoppable(meta: &Value) -> bool {
    let st = meta["status"].as_str().or_else(|| meta["state"].as_str()).unwrap_or("");
    if !matches!(st, "busy" | "running") {
        return false;
    }
    if let Some(flag) = meta["stoppable"].as_bool() {
        return flag;
    }
    let reach = meta["reach"].as_str().unwrap_or("");
    let kind = meta["kind"].as_str().unwrap_or("");
    reach.is_empty() || kind == "dsh"
}

fn lookup_harness<'a>(map: &'a serde_json::Map<String, Value>, raw: &str) -> Option<&'a Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let short = trimmed.strip_prefix("acp:").unwrap_or(trimmed);
    let acp_prefixed = format!("acp:{short}");
    for k in [trimmed, short, acp_prefixed.as_str()] {
        if let Some(v) = map.get(k) {
            return Some(v);
        }
    }
    None
}

fn harness_choices(harnesses: Option<&Value>) -> Vec<(String, String)> {
    let Some(h) = harnesses else { return Vec::new() };
    let Some(map) = h.get("list").and_then(Value::as_object).or_else(|| h.as_object()) else {
        return Vec::new();
    };
    let mut keys: Vec<(&String, &Value)> = map.iter().collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    keys.into_iter()
        .map(|(k, v)| {
            let label = v["label"]
                .as_str()
                .or_else(|| v["name"].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(k.strip_prefix("acp:").unwrap_or(k))
                .to_string();
            (k.clone(), label)
        })
        .collect()
}

fn resolve_harness_entry<'a>(
    harnesses: Option<&'a Value>,
    row: &Value,
    is_thread: bool,
    session_harness: Option<&str>,
) -> Option<&'a Value> {
    let h = harnesses?;
    let map = h.get("list").and_then(Value::as_object).or_else(|| h.as_object())?;
    if map.is_empty() {
        return None;
    }
    let explicit = row["harness"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| row["model"].as_str().filter(|m| m.starts_with("acp:")))
        .unwrap_or("");
    if let Some(e) = lookup_harness(map, explicit) {
        return Some(e);
    }
    if let Some(model) = row["model"].as_str().filter(|s| !s.is_empty()) {
        for v in map.values() {
            if v["models"].as_array().is_some_and(|arr| arr.iter().any(|x| x.as_str() == Some(model))) {
                return Some(v);
            }
        }
    }
    let fallback = (if is_thread { h.get("thread").and_then(Value::as_str) } else { None })
        .or_else(|| h.get("default").and_then(Value::as_str))
        .or(session_harness)
        .unwrap_or("");
    lookup_harness(map, fallback).or_else(|| map.get("default")).or_else(|| map.values().next())
}

/// Resolves model and effort lists matching `harnessModels`/`harnessEfforts` in `web/util.js`.
fn harness_options(
    harnesses: Option<&Value>,
    row: &Value,
    is_thread: bool,
    session_harness: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let default_models = || vec!["opus".into(), "sonnet".into(), "haiku".into()];
    let default_efforts = || vec!["low".into(), "medium".into(), "high".into(), "xhigh".into(), "max".into()];

    let cur_model = row["model"].as_str().filter(|s| !s.is_empty());
    let entry = resolve_harness_entry(harnesses, row, is_thread, session_harness);

    let models = if let Some(arr) = row["models"].as_array().filter(|a| !a.is_empty()) {
        arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
    } else if let Some(e) = entry
        && let Some(arr) = e["models"].as_array()
    {
        if arr.is_empty() {
            Vec::new()
        } else {
            let mut base: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(String::from)).collect();
            if let Some(m) = cur_model
                && !m.starts_with("acp:")
                && !base.iter().any(|x| x == m)
            {
                base.insert(0, m.to_string());
            }
            base
        }
    } else {
        let mut base = default_models();
        if let Some(m) = cur_model
            && !m.starts_with("acp:")
            && !base.iter().any(|x| x == m)
        {
            base.insert(0, m.to_string());
        }
        base
    };

    let efforts = if row["effort_supported"].as_bool() == Some(false) || row["supports_effort"].as_bool() == Some(false)
    {
        Vec::new()
    } else if let Some(arr) = row["efforts"].as_array() {
        arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
    } else if let Some(e) = entry {
        let supported = e["effort"].as_bool().unwrap_or(false) || e["supports_effort"].as_bool().unwrap_or(false);
        if !supported {
            Vec::new()
        } else if let Some(arr) = e["efforts"].as_array().filter(|a| !a.is_empty()) {
            arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
        } else {
            default_efforts()
        }
    } else {
        default_efforts()
    };

    (models, efforts)
}

/// Formats worker or thread metrics rows matching `workerMetrics()` in `web/agents.js`.
fn format_worker_metrics(m: &Value, brand: &str) -> Vec<(&'static str, String)> {
    let mut rows = Vec::with_capacity(5);
    let usd = m["usd"].as_f64().unwrap_or(0.0);
    let adopted = m["adopted"].as_bool().unwrap_or(false);
    let cost_val = if adopted { format!("{}, with its time as your session", fmt_usd(usd)) } else { fmt_usd(usd) };
    rows.push(("Cost", cost_val));

    let tok = &m["tokens"];
    let tin = tok["input"].as_u64().unwrap_or(0);
    let cr = tok["cache_read"].as_u64().unwrap_or(0);
    let cw = tok["cache_write"].as_u64().unwrap_or(0);
    let tout = tok["output"].as_u64().unwrap_or(0);
    rows.push((
        "Tokens",
        format!("{} in, {} read, {} write, {} out", fmt_tokens(tin), fmt_tokens(cr), fmt_tokens(cw), fmt_tokens(tout)),
    ));

    let wall = m["wall"].as_f64().unwrap_or(0.0);
    let busy = m["busy"].as_f64().unwrap_or(0.0);
    if busy > 0.0 {
        rows.push(("Time", format!("{}, busy {}", duration(wall), duration(busy))));
    } else {
        rows.push(("Time", duration(wall)));
    }

    if m.get("followups_by").is_some_and(Value::is_object) {
        let followups = m["followups"].as_u64().unwrap_or(0);
        let by_seimei = m["followups_by"]["seimei"].as_u64().unwrap_or(0);
        let by_user = m["followups_by"]["user"].as_u64().unwrap_or(0);
        let asks = m["asks"].as_u64().unwrap_or(0);
        let mut by_parts = Vec::new();
        if by_seimei > 0 {
            by_parts.push(format!("{by_seimei} from {brand}"));
        }
        if by_user > 0 {
            by_parts.push(format!("{by_user} from you"));
        }
        let mut round_parts = Vec::new();
        if followups > 0 {
            let times = if followups == 1 { "Once".into() } else { format!("{followups} times") };
            if by_parts.is_empty() {
                round_parts.push(times);
            } else {
                round_parts.push(format!("{times} ({})", by_parts.join(", ")));
            }
        } else {
            round_parts.push("Never".into());
        }
        if asks > 0 {
            round_parts.push(if asks == 1 { "1 question".into() } else { format!("{asks} questions") });
        }
        rows.push(("Reopened", round_parts.join(", ")));
    }

    if let Some(tunes) = m["tunes"].as_array().filter(|a| !a.is_empty()) {
        let joined: Vec<String> = tunes
            .iter()
            .filter_map(|x| {
                let what = x["what"].as_str()?;
                let ts = x["t"].as_f64().unwrap_or(0.0);
                Some(format!("{what} at {}", clock_local(ts)))
            })
            .collect();
        if !joined.is_empty() {
            rows.push(("Changes", joined.join(", ")));
        }
    }
    rows
}

fn kv_row(label: &'static str, value: String, is_mono: bool, t: &SeimeiTheme) -> Div {
    let mut val_el = M3Type::BODY_MD.apply(div().flex_1().min_w_0().text_color(t.text)).child(value);
    if is_mono {
        val_el = val_el.font(mono_font()).text_size(px(12.5));
    } else {
        val_el = val_el.font(tabular_font());
    }
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.0))
        .py(px(3.0))
        .child(M3Type::BODY_MD.apply(div().w(px(108.0)).flex_none().text_color(t.text_3)).child(label))
        .child(val_el)
}

fn action_stack_btn(
    id: impl Into<ElementId>,
    ic: Icon,
    label: String,
    tone: ActionBtnTone,
    disabled: bool,
    t: &SeimeiTheme,
) -> gpui::Stateful<Div> {
    let (bg, fg) = if disabled {
        (t.text.with_alpha(0.08), t.text.with_alpha(0.38))
    } else {
        match tone {
            ActionBtnTone::Tonal => (t.tonal, t.on_tonal),
            ActionBtnTone::Neutral => (t.container_high, t.text),
            ActionBtnTone::Danger => (mix_hsla(t.error, t.container_high, 0.16), t.error),
        }
    };
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    let mut el = M3Type::LABEL_LG
        .apply(
            div()
                .id(id)
                .w_full()
                .h(px(48.0))
                .px(px(18.0))
                .rounded(px(24.0))
                .bg(bg)
                .text_color(fg)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.0)),
        )
        .child(icon(ic, 18.0, fg))
        .child(label);
    if !disabled {
        el = el.cursor_pointer().hover(move |s| s.bg(hover)).active(move |s| s.bg(press));
    }
    el
}

#[derive(Clone, Copy)]
enum ActionBtnTone {
    Tonal,
    Neutral,
    Danger,
}

fn format_when_started(ts: f64, now: f64) -> String {
    let raw_at = at_local(ts, now);
    if let Some(rest) = raw_at.strip_prefix("at ") { format!("Today at {rest}") } else { capitalize_first(&raw_at) }
}

pub fn render_detail_info_sheet(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let mut box_el = div().flex().flex_col().gap(px(12.0));

    if let Some(detail) = &app.state.detail {
        let default_name = match &detail.kind {
            DetailKind::Worker(_) => "Shikigami",
            DetailKind::Session(_) => "Session",
        };
        let name = detail.meta["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(default_name).to_string();
        let role_sub = match &detail.kind {
            DetailKind::Worker(_) => "Shikigami".to_string(),
            DetailKind::Session(_) => {
                let k = detail.meta["kind"].as_str().unwrap_or("");
                if k.is_empty() { "Session".into() } else { format!("Session {k}") }
            }
        };

        box_el = box_el.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child(name.clone()))
                .child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(role_sub)),
        );

        let model = detail.meta["model"].as_str().unwrap_or("");
        let effort = detail.meta["effort"].as_str().or_else(|| detail.meta["effort_now"].as_str()).unwrap_or("");
        let effort_next = detail.meta["effort_next"].as_str().unwrap_or("");
        let mode = detail.meta["mode"].as_str().unwrap_or("default");
        let cwd = detail.meta["cwd"].as_str().unwrap_or("");
        let card = detail.meta["card"].as_str().unwrap_or("");
        let state = detail.meta["state"].as_str().or_else(|| detail.meta["status"].as_str()).unwrap_or("idle");
        let archived = detail.meta["archived"].as_bool().unwrap_or(false);
        let quiet = detail.meta["quiet"].as_bool().unwrap_or(false);
        let ctx_pct = detail.meta["context"].as_f64().or_else(|| detail.meta["context_pct"].as_f64());

        if !card.is_empty() {
            box_el = box_el.child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.warn_container)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(Icon::Lock, 16.0, t.on_warn_container))
                    .child(
                        M3Type::BODY_MD
                            .apply(div().flex_1().min_w_0().text_color(t.on_warn_container))
                            .child(format!("Needs you: {}", clean_card_label(card))),
                    ),
            );
        }

        let is_worker = matches!(detail.kind, DetailKind::Worker(_));
        let tunable = is_worker && !matches!(state, "released" | "laptop");
        let (models, efforts) = if tunable {
            harness_options(app.state.harnesses.as_ref(), &detail.meta, false, app.state.session.harness.as_deref())
        } else {
            (Vec::new(), Vec::new())
        };

        let effort_display = if !effort_next.is_empty() {
            format!("{} -> {} (next turn)", human_effort(effort), human_effort(effort_next))
        } else if !effort.is_empty() {
            if is_worker && detail.meta["effort"].as_str().is_none() {
                format!("{} (default)", human_effort(effort))
            } else {
                human_effort(effort)
            }
        } else {
            "Default".into()
        };

        if tunable {
            let mut tune_rows: Vec<(&'static str, String)> = Vec::with_capacity(3);
            if !models.is_empty() {
                tune_rows.push(("Model", human_model(model)));
            }
            if !efforts.is_empty() {
                tune_rows.push(("Effort", effort_display.clone()));
            }
            tune_rows.push(("Permissions", mode_label(mode).to_string()));
            let total_rows = tune_rows.len() + usize::from(is_worker);

            let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
            for (idx, (k, v)) in tune_rows.into_iter().enumerate() {
                let bg = t.surface_low;
                let hover = state_layer_hover(t.text, bg);
                let row = apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("det-tune-row-{idx}"))))
                        .w_full()
                        .h(px(48.0))
                        .px(px(16.0))
                        .bg(bg),
                    idx,
                    total_rows,
                    M3Shape::LG,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(|app, _, _, cx| app.open_tune_sheet(cx)))
                .child(M3Type::BODY_MD.apply(div().text_color(t.text_2)).child(k))
                .child(
                    M3Type::BODY_MD.apply(div().flex_1().min_w_0().text_color(t.text).text_right().truncate()).child(v),
                )
                .child(icon(Icon::ChevronRight, 18.0, t.text_3));
                grp = grp.child(row);
            }
            if let DetailKind::Worker(id) = &detail.kind {
                let wid = id.clone();
                let bg = t.surface_low;
                let idx = total_rows - 1;
                let quiet_row = apply_stateful_group_radii(
                    div().id("det-tune-quiet").w_full().h(px(48.0)).px(px(16.0)).bg(bg),
                    idx,
                    total_rows,
                    M3Shape::LG,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(M3Type::BODY_MD.apply(div().flex_1().text_color(t.text_2)).child("Wakeups"))
                .child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(if quiet { "Muted" } else { "On" }))
                .child(m3_switch("det-quiet-sw", !quiet, t).on_click(cx.listener(
                    move |app, _, _, cx| {
                        app.toggle_worker_quiet(wid.clone(), !quiet, cx);
                    },
                )));
                grp = grp.child(quiet_row);
            }
            box_el = box_el.child(grp);
        }

        let mut fact_rows: Vec<(&'static str, String, bool)> = Vec::new();
        let mut push_fact = |k: &'static str, v: String, mono: bool| {
            if !v.is_empty() {
                fact_rows.push((k, v, mono));
            }
        };

        if !cwd.is_empty() {
            push_fact("Folder", home_path(cwd), true);
        }
        let has_wt = detail.meta["worktree"].is_object();
        if let Some(wt) = detail.meta["worktree"].as_object() {
            let br = wt.get("branch").and_then(Value::as_str).unwrap_or("");
            let repo = wt.get("repo").and_then(Value::as_str).map(home_path).unwrap_or_default();
            let rem = if wt.get("removed").and_then(Value::as_bool).unwrap_or(false) { " (removed)" } else { "" };
            if !br.is_empty() {
                push_fact("Worktree", format!("{br} of {repo}{rem}"), true);
            }
        }
        if matches!(detail.kind, DetailKind::Session(_))
            && let Some(d) = &detail.diff
        {
            if !has_wt && let Some(br) = d["branch"].as_str().filter(|s| !s.is_empty()) {
                push_fact("Branch", br.to_string(), true);
            }
            let total_files = d["total_files"].as_u64().unwrap_or(0);
            if total_files > 0 {
                let adds = d["total_additions"].as_u64().unwrap_or(0);
                let dels = d["total_deletions"].as_u64().unwrap_or(0);
                let ui_n = d["ui_files_changed"].as_array().map(Vec::len).unwrap_or(0)
                    + d["ui_files_truncated"].as_u64().unwrap_or(0) as usize;
                let ui_part = if ui_n > 0 { format!(", {ui_n} UI") } else { String::new() };
                let noun = if total_files == 1 { "file" } else { "files" };
                push_fact("Changes", format!("{total_files} {noun} (+{adds}/-{dels}{ui_part})"), false);
            }
        }
        if (!tunable || models.is_empty()) && !model.is_empty() {
            push_fact("Model", human_model(model), false);
        }
        if !tunable {
            if !effort.is_empty() {
                push_fact("Effort", effort_display, false);
            }
            if is_worker {
                push_fact("Permissions", mode_label(mode).to_string(), false);
                push_fact("Wakeups", if quiet { "Muted".into() } else { "On".into() }, false);
            }
        }
        if let Some(cap) = detail.meta["context_cap"].as_str().filter(|s| !s.is_empty()) {
            push_fact("Compacts at", cap.to_string(), false);
        } else if let Some(cap) = detail.meta["context_cap"].as_u64() {
            push_fact("Compacts at", format!("{cap}%"), false);
        }
        if let Some(subs) = detail.meta["subagents"].as_u64().filter(|&n| n > 0) {
            push_fact("Subagents", subs.to_string(), false);
        } else if let Some(subs) = detail.meta["subagents"].as_str().filter(|s| !s.is_empty()) {
            push_fact("Subagents", subs.to_string(), false);
        }
        if let Some(pct) = ctx_pct {
            push_fact("Context", format!("{}% used", pct.round() as u32), false);
        }
        let ts_field = if matches!(detail.kind, DetailKind::Session(_)) {
            detail.meta["active"].as_f64().or_else(|| detail.meta["updated"].as_f64()).unwrap_or(0.0)
        } else {
            detail.meta["created"].as_f64().unwrap_or(0.0)
        };
        if ts_field > 0.0 {
            let lbl = if matches!(detail.kind, DetailKind::Session(_)) { "Last active" } else { "Started" };
            push_fact(lbl, format_when_started(ts_field, now), false);
        }
        if let Some(m) = &detail.metrics {
            for (k, v) in format_worker_metrics(m, &app.state.brand) {
                push_fact(k, v, false);
            }
        }
        if !fact_rows.is_empty() {
            let mut facts = div().w_full().flex().flex_col().gap(px(2.0));
            for (k, v, mono) in fact_rows {
                facts = facts.child(kv_row(k, v, mono, t));
            }
            box_el = box_el.child(facts);
        }

        let mut acts = div().w_full().flex().flex_col().gap(px(8.0)).mt(px(4.0));
        let mut has_acts = false;
        if let DetailKind::Worker(id) = &detail.kind {
            let is_active = matches!(state, "starting" | "running" | "asking");
            let can_laptop = !matches!(state, "laptop" | "released") && detail.meta["started"] != Value::Bool(false);
            if can_laptop {
                has_acts = true;
                let wid_term = id.clone();
                let armed = detail.laptop_confirm_pending && is_active;
                let lbl = if armed { "Stop and open in terminal".into() } else { "Open in terminal".into() };
                let tone = if armed { ActionBtnTone::Danger } else { ActionBtnTone::Tonal };
                acts = acts.child(action_stack_btn("det-term", Icon::Laptop, lbl, tone, false, t).on_click(
                    cx.listener(move |app, _, _, cx| {
                        if is_active && !armed {
                            if let Some(d) = &mut app.state.detail {
                                d.laptop_confirm_pending = true;
                            }
                            cx.notify();
                        } else {
                            app.open_worker_in_terminal(wid_term.clone(), cx);
                        }
                    }),
                ));
            }
            if is_active {
                has_acts = true;
                let wid_stop = id.clone();
                acts = acts.child(
                    action_stack_btn(
                        "det-stop",
                        Icon::StopSquare,
                        format!("Stop {name}"),
                        ActionBtnTone::Danger,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.confirm = Some(ConfirmDialog {
                            headline: "Stop agent?".into(),
                            body: "Interrupts the running shikigami immediately.".into(),
                            confirm_label: "Stop".into(),
                            danger: true,
                            action: ConfirmAction::StopWorker(wid_stop.clone()),
                        });
                        cx.notify();
                    })),
                );
            }
            if worker_can_archive(state) {
                has_acts = true;
                acts = acts.child(
                    action_stack_btn(
                        "det-arch",
                        Icon::Archive,
                        if archived { "Unarchive".into() } else { "Archive".into() },
                        ActionBtnTone::Tonal,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.archive_detail_target(!archived, cx))),
                );
            }
        } else if let DetailKind::Session(pid) = detail.kind {
            if session_stoppable(&detail.meta) {
                has_acts = true;
                acts = acts.child(
                    action_stack_btn(
                        "det-stop-sess",
                        Icon::StopSquare,
                        format!("Stop {name}"),
                        ActionBtnTone::Danger,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.stop_detail_session(pid, cx))),
                );
            }
            let can_archive_session = archived || !matches!(state, "busy" | "running" | "waiting");
            if can_archive_session {
                has_acts = true;
                acts = acts.child(
                    action_stack_btn(
                        "det-arch",
                        Icon::Archive,
                        if archived { "Unarchive".into() } else { "Archive".into() },
                        ActionBtnTone::Tonal,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.archive_detail_target(!archived, cx))),
                );
            }
        }
        if has_acts {
            box_el = box_el.child(acts);
        }

        if is_worker && let Some(task_text) = detail.meta["task"].as_str().filter(|s| !s.is_empty()) {
            let now_title = detail.meta["now"]["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|id| format!("Now on {id}"))
                .unwrap_or_else(|| "Task".into());
            let task_open = detail.diff_open;
            let mut task_card =
                div().w_full().rounded(px(M3Shape::MD)).bg(t.surface_low).overflow_hidden().flex().flex_col().child(
                    div()
                        .id("det-task-toggle")
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(d) = &mut app.state.detail {
                                d.diff_open = !d.diff_open;
                            }
                            cx.notify();
                        }))
                        .child(M3Type::LABEL_LG.apply(div().text_color(t.text_2)).child(now_title))
                        .child(icon(if task_open { Icon::ChevronDown } else { Icon::ChevronRight }, 16.0, t.text_3)),
                );
            if task_open {
                task_card = task_card.child(
                    div()
                        .px(px(14.0))
                        .pb(px(12.0))
                        .text_size(px(13.0))
                        .line_height(px(19.0))
                        .text_color(t.text_2)
                        .child(task_text.to_string()),
                );
            }
            box_el = box_el.child(task_card);
        }

        if matches!(detail.kind, DetailKind::Session(_)) {
            let via = detail.meta["via"].as_str();
            let reach = detail.meta["reach"].as_str().filter(|s| !s.is_empty());
            let note = match via {
                Some("seimei") => format!("Relayed via {} (terminal is read-only).", app.state.brand),
                Some("job") => "Messages go to its background job as your replies, as in the agent view.".into(),
                _ => reach.unwrap_or("Typed into its terminal on the server.").to_string(),
            };
            box_el = box_el.child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(note));
        }
    }

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            if let Some(d) = &mut app.state.detail {
                d.laptop_confirm_pending = false;
            }
            app.state.sheet = None;
            cx.notify();
        }),
        box_el.into_any_element(),
    )
}

/// Transactional `Change <name>` sheet for Worker model/effort/permissions.
pub fn render_tune_sheet(app: &SeimeiApp, _kind: &DetailKind, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let mut body = div().flex().flex_col().gap(px(12.0));

    if let Some(detail) = &app.state.detail {
        let name = detail.meta["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("shikigami");
        let (models, efforts) =
            harness_options(app.state.harnesses.as_ref(), &detail.meta, false, app.state.session.harness.as_deref());

        body = body.child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child(format!("Change {name}")));

        if !efforts.is_empty() {
            let n = efforts.len();
            let mut row = div().w_full().flex().gap(px(2.0));
            for (i, ef) in efforts.into_iter().enumerate() {
                let selected = detail.tune_effort == ef;
                let pick = ef.clone();
                row = row.child(
                    connected_segmented_button(
                        ElementId::Name(SharedString::from(format!("tune-ef-{i}"))),
                        human_effort(&ef),
                        i,
                        n,
                        selected,
                        false,
                        t.surface_low,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(d) = &mut app.state.detail {
                            d.tune_effort = pick.clone();
                        }
                        cx.notify();
                    })),
                );
            }
            body = body.child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Effort")).child(row);
        }

        if !models.is_empty() {
            let n = models.len();
            let mut row = div().w_full().flex().gap(px(2.0));
            for (i, m) in models.into_iter().enumerate() {
                let selected = detail.tune_model == m;
                let pick = m.clone();
                row = row.child(
                    connected_segmented_button(
                        ElementId::Name(SharedString::from(format!("tune-mod-{i}"))),
                        human_model(&m),
                        i,
                        n,
                        selected,
                        false,
                        t.surface_low,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(d) = &mut app.state.detail {
                            d.tune_model = pick.clone();
                        }
                        cx.notify();
                    })),
                );
            }
            body = body.child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Model")).child(row);
        }

        body = body.child(
            M3Type::BODY_SM
                .apply(div().text_color(t.text_3))
                .child("From its next turn. A new model rebuilds the cache once."),
        );

        let mut shown_modes: Vec<String> =
            vec!["plan".into(), "default".into(), "acceptEdits".into(), "bypassPermissions".into()];
        let cur_mode = detail.meta["mode"].as_str().unwrap_or("default");
        if !cur_mode.is_empty() && !shown_modes.iter().any(|m| m == cur_mode) {
            shown_modes.insert(3, cur_mode.to_string());
        }
        let n_modes = shown_modes.len();
        let mut mlist = div().w_full().flex().flex_col().gap(px(2.0));
        for (i, m) in shown_modes.into_iter().enumerate() {
            let selected = detail.tune_mode == m;
            let pick = m.clone();
            let bg = if selected { t.primary_container } else { t.surface_low };
            let fg = if selected { t.on_primary_container } else { t.text };
            let sub = if selected { t.on_primary_container.with_alpha(0.8) } else { t.text_3 };
            let note = mode_note(&m);
            let dot = div()
                .size(px(18.0))
                .flex_none()
                .rounded_full()
                .border_2()
                .border_color(if selected { t.primary } else { t.outline })
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| el.child(div().size(px(8.0)).rounded_full().bg(t.primary)));
            let row = apply_stateful_group_radii(
                div()
                    .id(ElementId::Name(SharedString::from(format!("tune-mode-{i}"))))
                    .w_full()
                    .min_h(px(52.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .bg(bg),
                i,
                n_modes,
                M3Shape::LG,
                M3Shape::XS,
            )
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.tune_mode = pick.clone();
                }
                cx.notify();
            }))
            .child(dot)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        M3Type::BODY_MD
                            .apply(div().font_weight(FontWeight::MEDIUM).text_color(fg))
                            .child(mode_label(&m).to_string()),
                    )
                    .when(!note.is_empty(), |el| {
                        el.child(M3Type::BODY_SM.apply(div().text_color(sub)).child(note.to_string()))
                    }),
            );
            mlist = mlist.child(row);
        }
        body = body.child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Permissions")).child(mlist);

        if let Some(err) = &app.state.summary_error {
            body = body.child(M3Type::BODY_SM.apply(div().text_color(t.error)).child(err.clone()));
        }

        let saving = detail.tune_saving;
        body = body.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(tonal_pill("tune-cancel", "Cancel", t).h(px(40.0)).on_click(cx.listener(|app, _, _, cx| {
                    app.state.summary_error = None;
                    app.state.sheet = Some(ActiveSheet::DetailInfo);
                    cx.notify();
                })))
                .child(if saving {
                    div()
                        .id("tune-apply-busy")
                        .h(px(40.0))
                        .px(px(24.0))
                        .rounded(px(20.0))
                        .bg(t.text.with_alpha(0.12))
                        .text_color(t.text.with_alpha(0.38))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .child("Saving\u{2026}")
                } else {
                    filled_pill("tune-apply", "Apply", t)
                        .h(px(40.0))
                        .on_click(cx.listener(|app, _, _, cx| app.apply_tune_sheet(cx)))
                }),
        );
    }

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.summary_error = None;
            app.state.sheet = Some(ActiveSheet::DetailInfo);
            cx.notify();
        }),
        body.into_any_element(),
    )
}

/// Settings and lifecycle sheet for a persistent per-project thread.
pub fn render_thread_settings_sheet(app: &SeimeiApp, thread_id: &str, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let mut box_el = div().flex().flex_col().gap(px(12.0));

    if let Some(th) = app.state.find_thread(thread_id).cloned() {
        let mut sub_parts = Vec::new();
        if let Some(proj) = th.project.as_deref().filter(|s| !s.is_empty()) {
            sub_parts.push(format!("Project: {proj}"));
        }
        if th.spawned_by.as_deref() == Some("main") {
            sub_parts.push("Project lead".into());
        }
        let subtitle = if sub_parts.is_empty() { "Project thread".into() } else { sub_parts.join(" - ") };

        box_el = box_el.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child(th.name.clone()))
                .child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(subtitle)),
        );

        if let Some(card) = th.card.as_deref().filter(|s| !s.is_empty()) {
            box_el = box_el.child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.warn_container)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(Icon::Lock, 16.0, t.on_warn_container))
                    .child(
                        M3Type::BODY_MD
                            .apply(div().flex_1().min_w_0().text_color(t.on_warn_container))
                            .child(format!("Needs you: {}", clean_card_label(card))),
                    ),
            );
        }

        if let Some(goal) = th.goal.as_deref().filter(|s| !s.is_empty()) {
            box_el = box_el.child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.surface_low)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Goal"))
                    .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child(goal.to_string())),
            );
        }

        let model_val = {
            let m = th.model.as_deref().map(human_model).unwrap_or_else(|| "Default".into());
            match th.effort.as_deref().filter(|s| !s.is_empty()) {
                Some(ef) => format!("{m} ({})", human_effort(ef)),
                None => m,
            }
        };
        let mode_val = mode_label(th.mode.as_deref().unwrap_or("default")).to_string();
        let folder_val = th.cwd.as_deref().filter(|s| !s.is_empty()).map(home_path).unwrap_or_else(|| "Default".into());
        let rows = [("Model", model_val), ("Permissions", mode_val), ("Folder & Settings", folder_val)];
        let total = rows.len();
        let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
        for (idx, (k, v)) in rows.into_iter().enumerate() {
            let tid_edit = th.id.clone();
            let bg = t.surface_low;
            let hover = state_layer_hover(t.text, bg);
            grp = grp.child(
                apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("th-set-row-{idx}"))))
                        .w_full()
                        .h(px(48.0))
                        .px(px(16.0))
                        .bg(bg),
                    idx,
                    total,
                    M3Shape::LG,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |app, _, _, cx| app.open_edit_thread_sheet(tid_edit.clone(), cx)))
                .child(M3Type::BODY_MD.apply(div().text_color(t.text_2)).child(k))
                .child(
                    M3Type::BODY_MD.apply(div().flex_1().min_w_0().text_color(t.text).text_right().truncate()).child(v),
                )
                .child(icon(Icon::ChevronRight, 18.0, t.text_3)),
            );
        }
        box_el = box_el.child(grp);

        let tid_icon = th.id.clone();
        box_el = box_el.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Icon"))
                .child(crate::views::threads::render_project_icon_picker(
                    "th-set-icon",
                    th.icon.as_deref(),
                    t,
                    cx,
                    move |app, next_icon, cx| {
                        app.patch_thread_icon(tid_icon.clone(), next_icon, cx);
                    },
                )),
        );

        let mut fact_rows: Vec<(&'static str, String, bool)> = Vec::new();
        if let Some(h) = th.harness.as_deref().filter(|s| !s.is_empty()) {
            fact_rows.push(("Harness", h.to_string(), true));
        }
        if let Some(b) = th.worker_budget.filter(|&n| n > 0) {
            fact_rows.push(("Worker budget", format!("{b} max"), false));
        }
        if let Some(pct) = th.context_pct {
            fact_rows.push(("Context", format!("{}% used", pct.round() as u32), false));
        }
        if th.created > 0.0 {
            fact_rows.push(("Created", format_when_started(th.created, now), false));
        }
        if let Some(m) = &app.state.thread_metrics {
            for (k, v) in format_worker_metrics(m, &app.state.brand) {
                fact_rows.push((k, v, false));
            }
        }
        if !fact_rows.is_empty() {
            let mut facts = div().w_full().flex().flex_col().gap(px(2.0));
            for (k, v, mono) in fact_rows {
                facts = facts.child(kv_row(k, v, mono, t));
            }
            box_el = box_el.child(facts);
        }

        let is_busy = th.busy || matches!(th.state.as_str(), "running" | "starting");
        let tid_pin = th.id.clone();
        let tid_new = th.id.clone();
        let tid_cmp = th.id.clone();
        let tid_arch = th.id.clone();
        let tid_del = th.id.clone();
        let arch_name = th.name.clone();
        let del_name = th.name.clone();
        let pinned = th.pinned;
        let archived = th.archived;

        let mut new_btn = action_stack_btn(
            "th-set-rollover",
            Icon::Refresh,
            "Start fresh session (/new)".into(),
            ActionBtnTone::Tonal,
            is_busy,
            t,
        );
        if !is_busy {
            new_btn = new_btn.on_click(cx.listener(move |app, _, _, cx| app.rollover_thread(tid_new.clone(), cx)));
        }

        let mut cmp_btn = action_stack_btn(
            "th-set-compact",
            Icon::Expand,
            "Compact context".into(),
            ActionBtnTone::Neutral,
            is_busy,
            t,
        );
        if !is_busy {
            cmp_btn = cmp_btn.on_click(cx.listener(move |app, _, _, cx| app.compact_thread(tid_cmp.clone(), cx)));
        }

        let acts = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .mt(px(4.0))
            .child(
                action_stack_btn(
                    "th-set-pin",
                    Icon::Pin,
                    if pinned { "Unpin thread".into() } else { "Pin thread".into() },
                    ActionBtnTone::Tonal,
                    false,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| app.toggle_thread_pinned(tid_pin.clone(), !pinned, cx))),
            )
            .child(new_btn)
            .child(cmp_btn)
            .child(
                action_stack_btn(
                    "th-set-arch",
                    Icon::Archive,
                    if archived { "Unarchive".into() } else { "Archive".into() },
                    ActionBtnTone::Neutral,
                    false,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.archive_target(RowMenuKind::Thread(tid_arch.clone()), arch_name.clone(), !archived, true, cx);
                })),
            )
            .child(
                action_stack_btn("th-set-del", Icon::Close, "Delete thread".into(), ActionBtnTone::Danger, false, t)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.confirm = Some(ConfirmDialog {
                            headline: format!("Delete {del_name}?"),
                            body: "Removes this project thread and its log permanently. Running shikigami, swarms, and watches move back to Main.".into(),
                            confirm_label: "Delete".into(),
                            danger: true,
                            action: ConfirmAction::DeleteThread(tid_del.clone()),
                        });
                        cx.notify();
                    })),
            );
        box_el = box_el.child(acts);
    } else {
        box_el = box_el.child(M3Type::BODY_MD.apply(div().text_color(t.text_3)).child("Thread not found."));
    }

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.sheet = None;
            cx.notify();
        }),
        box_el.into_any_element(),
    )
}

/// Create or edit sheet for a persistent per-project thread.
pub fn render_thread_form_sheet(app: &SeimeiApp, editing_id: Option<&str>, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let form = &app.state.thread_form;
    let is_edit = editing_id.is_some();
    let edit_tid = editing_id.map(String::from);
    let reduced = is_reduced_motion();
    let title = if let Some(tid) = editing_id {
        let name = app.state.find_thread(tid).map(|th| th.name.as_str()).filter(|s| !s.is_empty()).unwrap_or("thread");
        format!("Edit {name}")
    } else {
        "New project".into()
    };

    let row_probe = json!({
        "harness": form.harness,
        "model": form.model,
    });
    let (models, efforts) =
        harness_options(app.state.harnesses.as_ref(), &row_probe, true, app.state.session.harness.as_deref());
    let harnesses = harness_choices(app.state.harnesses.as_ref());

    let cur_project = app.thread_project_input.read(cx).value().trim().to_string();
    let has_ident = !cur_project.is_empty()
        || !app.thread_cwd_input.read(cx).value().trim().is_empty()
        || !app.thread_name_input.read(cx).value().trim().is_empty();
    let can_submit = has_ident && !form.submitting;

    let mut body =
        div().flex().flex_col().gap(px(14.0)).child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child(title));

    if !is_edit {
        let open_projects: Vec<_> = app.state.threads_projects.iter().filter(|p| !p.has_thread).take(6).collect();
        if !open_projects.is_empty() {
            let mut chips = div().w_full().flex().flex_wrap().gap(px(8.0));
            for (i, proj) in open_projects.into_iter().enumerate() {
                let pname = proj.name.clone();
                let pcwd = proj.cwd.as_deref().map(home_path);
                let selected = !cur_project.is_empty() && cur_project.eq_ignore_ascii_case(&proj.name);
                let (bg, fg, border_col) = if selected {
                    (t.primary_container, t.on_primary_container, t.primary_container)
                } else {
                    (t.surface_low, t.text_2, t.outline_variant)
                };
                let hover = state_layer_hover(fg, bg);
                let press = state_layer_press(fg, bg);
                let mut chip = M3Type::LABEL_MD
                    .apply(
                        div()
                            .id(ElementId::Name(SharedString::from(format!("tf-proj-chip-{i}"))))
                            .h(px(32.0))
                            .px(px(12.0))
                            .rounded(px(M3Shape::SM))
                            .bg(bg)
                            .border_1()
                            .border_color(border_col)
                            .text_color(fg)
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .focus_visible(|s| focus_ring_style(s, t))
                            .hover(move |s| s.bg(hover))
                            .active(move |s| s.bg(press)),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.thread_form.project_touched = true;
                        app.thread_project_input.update(cx, |inp, cx| inp.set_value(pname.clone(), cx));
                        app.thread_name_input.update(cx, |inp, cx| inp.set_value(pname.clone(), cx));
                        if let Some(c) = &pcwd {
                            app.thread_cwd_input.update(cx, |inp, cx| inp.set_value(c.clone(), cx));
                        }
                        cx.notify();
                    }));
                if selected {
                    chip = chip.child(icon(Icon::Check, 14.0, fg));
                }
                chip = chip.child(proj.name.clone());
                let chip = if reduced { chip } else { chip.transitions(|tr| tr.bg(effects_fast())) };
                chips = chips.child(chip);
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Suggestions"))
                    .child(chips),
            );
        }
    }

    let field_box = |label: &'static str, input: gpui::Entity<crate::components::input::TextInput>| {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child(label))
            .child(
                div()
                    .w_full()
                    .min_h(px(48.0))
                    .px(px(16.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.surface_low)
                    .border_1()
                    .border_color(t.outline_variant)
                    .flex()
                    .items_center()
                    .child(input),
            )
    };

    body = body
        .child(field_box("Project", app.thread_project_input.clone()))
        .child(field_box("Folder", app.thread_cwd_input.clone()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Icon"))
                .child(crate::views::threads::render_project_icon_picker(
                    "tf-icon",
                    form.icon.as_deref(),
                    t,
                    cx,
                    |app, next_icon, cx| {
                        app.state.thread_form.icon = next_icon;
                        cx.notify();
                    },
                )),
        );

    if is_edit {
        body = body.child(field_box("Display name", app.thread_name_input.clone()));
    } else {
        let model_lbl = if !form.model.is_empty() {
            human_model(&form.model)
        } else if let Some(first) = models.first() {
            human_model(first)
        } else {
            "Default".into()
        };
        let mut summary_parts = vec![model_lbl];
        if !form.effort.is_empty() && !efforts.is_empty() {
            summary_parts.push(human_effort(&form.effort));
        }
        summary_parts.push(mode_label(&form.mode).to_string());
        let summary = summary_parts.join(" - ");
        let open = form.options_open;
        let opt_bg = t.surface_low;
        let opt_hover = state_layer_hover(t.text, opt_bg);
        let opt_press = state_layer_press(t.text, opt_bg);
        let opt_row = div()
            .id("tf-options-toggle")
            .w_full()
            .min_h(px(52.0))
            .px(px(16.0))
            .rounded(px(M3Shape::LG))
            .bg(opt_bg)
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(opt_hover))
            .active(move |s| {
                let s = s.bg(opt_press);
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(|app, _, _, cx| {
                app.state.thread_form.options_open = !app.state.thread_form.options_open;
                cx.notify();
            }))
            .child(M3Type::LABEL_LG.apply(div().text_color(t.text)).child("Options"))
            .child(
                M3Type::BODY_SM
                    .apply(div().flex_1().min_w_0().text_color(t.text_3).text_right().truncate())
                    .child(summary),
            )
            .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, 18.0, t.text_3));
        let opt_row =
            if reduced { opt_row } else { opt_row.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast())) };
        body = body.child(opt_row);
    }

    if is_edit || form.options_open {
        let mut opts = div().flex().flex_col().gap(px(12.0));
        if harnesses.len() > 1 {
            let n = harnesses.len();
            let mut row = div().w_full().flex().gap(px(2.0));
            for (i, (key, label)) in harnesses.into_iter().enumerate() {
                let sel = form.harness == key || (form.harness.is_empty() && i == 0);
                let pick = key.clone();
                row = row.child(
                    connected_segmented_button(
                        ElementId::Name(SharedString::from(format!("tf-har-{i}"))),
                        label,
                        i,
                        n,
                        sel,
                        false,
                        t.surface_low,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.thread_form.harness = pick.clone();
                        let probe = json!({ "harness": pick });
                        let (ms, es) = harness_options(
                            app.state.harnesses.as_ref(),
                            &probe,
                            true,
                            app.state.session.harness.as_deref(),
                        );
                        if !ms.iter().any(|m| m == &app.state.thread_form.model) {
                            app.state.thread_form.model = ms.into_iter().next().unwrap_or_default();
                        }
                        if es.is_empty() {
                            app.state.thread_form.effort.clear();
                        } else if !es.iter().any(|e| e == &app.state.thread_form.effort) {
                            app.state.thread_form.effort = es.into_iter().next().unwrap_or_default();
                        }
                        cx.notify();
                    })),
                );
            }
            opts = opts.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Harness"))
                    .child(row),
            );
        }

        if !models.is_empty() {
            let n = models.len();
            let mut row = div().w_full().flex().gap(px(2.0));
            for (i, m) in models.into_iter().enumerate() {
                let sel = form.model == m || (form.model.is_empty() && i == 0);
                let pick = m.clone();
                row = row.child(
                    connected_segmented_button(
                        ElementId::Name(SharedString::from(format!("tf-mod-{i}"))),
                        human_model(&m),
                        i,
                        n,
                        sel,
                        false,
                        t.surface_low,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.thread_form.model = pick.clone();
                        cx.notify();
                    })),
                );
            }
            opts = opts.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Model"))
                    .child(row),
            );
        }

        if !efforts.is_empty() {
            let n = efforts.len();
            let mut row = div().w_full().flex().gap(px(2.0));
            for (i, ef) in efforts.into_iter().enumerate() {
                let sel = form.effort == ef;
                let pick = ef.clone();
                row = row.child(
                    connected_segmented_button(
                        ElementId::Name(SharedString::from(format!("tf-ef-{i}"))),
                        human_effort(&ef),
                        i,
                        n,
                        sel,
                        false,
                        t.surface_low,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.thread_form.effort = pick.clone();
                        cx.notify();
                    })),
                );
            }
            opts = opts.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Effort"))
                    .child(row),
            );
        }

        let mut shown_modes: Vec<String> =
            vec!["plan".into(), "default".into(), "acceptEdits".into(), "bypassPermissions".into()];
        if !form.mode.is_empty() && !shown_modes.iter().any(|m| m == &form.mode) {
            shown_modes.insert(3, form.mode.clone());
        }
        let n_modes = shown_modes.len();
        let mut mlist = div().w_full().flex().flex_col().gap(px(2.0));
        for (i, m) in shown_modes.into_iter().enumerate() {
            let selected = form.mode == m || (form.mode.is_empty() && m == "default");
            let pick = m.clone();
            let bg = if selected { t.primary_container } else { t.surface_low };
            let fg = if selected { t.on_primary_container } else { t.text };
            let sub = if selected { t.on_primary_container.with_alpha(0.8) } else { t.text_3 };
            let hover = state_layer_hover(fg, bg);
            let press = state_layer_press(fg, bg);
            let note = mode_note(&m);
            let dot = div()
                .size(px(18.0))
                .flex_none()
                .rounded_full()
                .border_2()
                .border_color(if selected { t.primary } else { t.outline })
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| el.child(div().size(px(8.0)).rounded_full().bg(t.primary)));
            let mrow = apply_stateful_group_radii(
                div()
                    .id(ElementId::Name(SharedString::from(format!("tf-mode-{i}"))))
                    .w_full()
                    .min_h(px(48.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .bg(bg),
                i,
                n_modes,
                M3Shape::LG,
                M3Shape::XS,
            )
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| {
                let s = s.bg(press);
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                app.state.thread_form.mode = pick.clone();
                cx.notify();
            }))
            .child(dot)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        M3Type::BODY_MD
                            .apply(div().font_weight(FontWeight::MEDIUM).text_color(fg))
                            .child(mode_label(&m).to_string()),
                    )
                    .when(!note.is_empty(), |el| {
                        el.child(M3Type::BODY_SM.apply(div().text_color(sub)).child(note.to_string()))
                    }),
            );
            let mrow =
                if reduced { mrow } else { mrow.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast())) };
            mlist = mlist.child(mrow);
        }
        opts = opts
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Permissions"))
                    .child(mlist),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Instructions"))
                    .child(
                        div()
                            .w_full()
                            .min_h(px(72.0))
                            .p(px(14.0))
                            .rounded(px(M3Shape::MD))
                            .bg(t.surface_low)
                            .border_1()
                            .border_color(t.outline_variant)
                            .child(app.thread_instructions_input.clone()),
                    ),
            );
        body = body.child(opts);
    }

    if let Some(err) = &form.error {
        body = body.child(M3Type::BODY_SM.apply(div().text_color(t.error)).child(err.clone()));
    }

    let submit_label = if form.submitting {
        if is_edit { "Saving\u{2026}" } else { "Creating\u{2026}" }
    } else if is_edit {
        "Save"
    } else {
        "Create"
    };
    let submit_btn = if can_submit {
        filled_pill("tf-submit", submit_label, t)
            .h(px(40.0))
            .on_click(cx.listener(|app, _, _, cx| app.submit_thread_form(cx)))
    } else {
        div()
            .id("tf-submit-disabled")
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
            .child(submit_label)
    };

    let cancel_tid = edit_tid.clone();
    let scrim_tid = edit_tid;
    body = body.child(
        div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .pt(px(4.0))
            .child(text_btn("tf-cancel", "Cancel", false, t).h(px(40.0)).on_click(cx.listener(move |app, _, _, cx| {
                app.state.thread_form.error = None;
                app.state.sheet = cancel_tid.clone().map(|thread_id| ActiveSheet::ThreadSettings { thread_id });
                cx.notify();
            })))
            .child(submit_btn),
    );

    modal_sheet(
        "sec-sheet-scrim",
        520.0,
        t,
        cx.listener(move |app, _, _, cx| {
            app.state.thread_form.error = None;
            app.state.sheet = scrim_tid.clone().map(|thread_id| ActiveSheet::ThreadSettings { thread_id });
            cx.notify();
        }),
        body.into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn worker_can_archive_excludes_active_and_released_states() {
        assert!(!worker_can_archive("starting"));
        assert!(!worker_can_archive("running"));
        assert!(!worker_can_archive("asking"));
        assert!(!worker_can_archive("released"));
        assert!(worker_can_archive("done"));
        assert!(worker_can_archive("stopped"));
        assert!(worker_can_archive("failed"));
        assert!(worker_can_archive("interrupted"));
        assert!(worker_can_archive("laptop"));
    }

    #[test]
    fn harness_options_resolves_acp_supports_effort_and_prepends_custom_model() {
        let h = json!({
            "default": "claude",
            "list": {
                "claude": { "models": ["opus", "sonnet"], "supports_effort": true },
                "acp:codex": { "models": ["gpt-5"], "effort": false }
            }
        });
        let row_acp = json!({ "harness": "codex", "model": "gpt-5" });
        let (m, e) = harness_options(Some(&h), &row_acp, false, None);
        assert_eq!(m, vec!["gpt-5"]);
        assert!(e.is_empty());

        let row_custom = json!({ "harness": "claude", "model": "haiku" });
        let (m2, e2) = harness_options(Some(&h), &row_custom, true, None);
        assert_eq!(m2, vec!["haiku", "opus", "sonnet"]);
        assert_eq!(e2.len(), 5);
    }

    #[test]
    fn format_worker_metrics_handles_worker_and_thread_shapes() {
        let m = json!({
            "usd": 1.25,
            "adopted": true,
            "tokens": { "input": 1200, "cache_read": 50000, "cache_write": 3000, "output": 900 },
            "wall": 120.0,
            "busy": 45.0,
            "followups": 2,
            "followups_by": { "seimei": 1, "user": 1 },
            "asks": 1,
            "tunes": [{ "what": "opus", "t": 1700000000.0 }]
        });
        let rows = format_worker_metrics(&m, "seimei");
        assert_eq!(rows.len(), 5);
        assert!(rows[0].1.contains("with its time as your session"));
        assert!(rows[1].1.contains("write"));
        assert_eq!(rows[2].1, "2m, busy 45s");
        assert!(rows[3].1.contains("2 times"));
        assert!(rows[3].1.contains("1 question"));
        assert!(rows[4].1.starts_with("opus at "));

        // Thread metrics omit followups_by and busy.
        let tm = json!({
            "usd": 0.40,
            "tokens": { "input": 100, "cache_read": 200, "cache_write": 0, "output": 50 },
            "wall": 90.0
        });
        let trows = format_worker_metrics(&tm, "seimei");
        assert_eq!(trows.len(), 3);
        assert_eq!(trows[2].1, "2m");
    }
}
