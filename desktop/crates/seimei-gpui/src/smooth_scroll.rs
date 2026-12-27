//! Framerate-independent smooth scrolling for mouse wheels and programmatic scroll jumps.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use gpui::prelude::*;
use gpui::{
    App, DispatchPhase, Div, EntityId, IsZero, ScrollHandle, ScrollWheelEvent, Stateful, Window, canvas, div, point, px,
};

use crate::motion::{ease_out_cubic, is_reduced_motion};

pub const CHAT: &str = "chat";
pub const TRAJ: &str = "traj";
pub const DETAIL: &str = "detail";
pub const SWARM: &str = "swarm";
pub const PAGE: &str = "page";
pub const MODAL: &str = "modal";
pub const DRAWER: &str = "drawer";
pub const AUDIT: &str = "audit";
pub const LOCAL_FILE: &str = "local-file";
pub const ARTIFACT: &str = "artifact";
pub const DIFF: &str = "diff";
pub const SLASH: &str = "slash";

/// Time constant for exponential wheel glide in seconds (~65ms feels crisp and avoids long sub-pixel tails).
const WHEEL_TAU_SECS: f32 = 0.065;
/// Scales GPUI's default ~54px line-wheel step up to ~120px per notch (matching browser smooth scroll).
const WHEEL_MULTIPLIER: f32 = 2.2;
const SETTLE_EPS_PX: f32 = 1.5;
const MIN_DT_SECS: f32 = 0.004;
const MAX_DT_SECS: f32 = 0.05;

#[derive(Clone, Copy, PartialEq)]
enum ScrollTarget {
    Offset(f32),
    Bottom,
}

enum ScrollAnim {
    Glide { handle: ScrollHandle, target_y: f32, last_t: Instant },
    EaseTo { handle: ScrollHandle, start_y: f32, target: ScrollTarget, started_at: Instant, duration_s: f32 },
}

#[derive(Default, Clone, Copy)]
pub struct PumpResult {
    pub chat_changed: bool,
    pub traj_changed: bool,
}

thread_local! {
    static SCROLL_ANIMS: RefCell<HashMap<&'static str, ScrollAnim>> = RefCell::new(HashMap::new());
    static STATIC_HANDLES: RefCell<HashMap<&'static str, ScrollHandle>> = RefCell::new(HashMap::new());
    static TRACKED_HANDLES: RefCell<HashMap<&'static str, ScrollHandle>> = RefCell::new(HashMap::new());
    static PRE_WHEEL_Y: RefCell<HashMap<&'static str, f32>> = RefCell::new(HashMap::new());
    static PUMP_ENTITY: RefCell<Option<EntityId>> = const { RefCell::new(None) };
}

/// Registers the isolated scroll-pump view entity so smooth-scroll ticks do not dirty `SeimeiApp`.
pub fn register_pump(entity_id: EntityId) {
    PUMP_ENTITY.with(|slot| *slot.borrow_mut() = Some(entity_id));
}

/// Wakes the registered scroll-pump view entity without invalidating the root app view.
pub fn wake_pump(cx: &mut App) {
    if let Some(id) = PUMP_ENTITY.with(|slot| *slot.borrow()) {
        cx.notify(id);
    }
}

/// Returns true while any smooth-scroll animation is active.
pub fn has_active() -> bool {
    SCROLL_ANIMS.with(|m| !m.borrow().is_empty())
}

/// Returns a persistent `ScrollHandle` for scroll containers that do not store one on `SeimeiApp`.
pub fn handle_for(key: &'static str) -> ScrollHandle {
    STATIC_HANDLES.with(|m| m.borrow_mut().entry(key).or_default().clone())
}

/// Registers a handle so its exact pre-wheel offset is snapshotted during Capture phase.
pub fn track(key: &'static str, handle: &ScrollHandle) {
    TRACKED_HANDLES.with(|m| {
        m.borrow_mut().insert(key, handle.clone());
    });
}

/// Zero-size overlay mounted once on the root view to snapshot scroll offsets before GPUI mutates them.
pub fn capture_layer() -> Div {
    div().absolute().size_0().child(canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &ScrollWheelEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    TRACKED_HANDLES.with(|handles| {
                        let handles = handles.borrow();
                        PRE_WHEEL_Y.with(|pre| {
                            let mut pre = pre.borrow_mut();
                            for (&key, handle) in handles.iter() {
                                pre.insert(key, f32::from(handle.offset().y));
                            }
                        });
                    });
                }
            });
        },
    ))
}

/// Attaches `track_scroll` and smooth mouse-wheel handling to a vertically scrollable container.
pub fn bind(el: Stateful<Div>, key: &'static str, handle: &ScrollHandle) -> Stateful<Div> {
    track(key, handle);
    let h = handle.clone();
    el.track_scroll(handle).on_scroll_wheel(move |ev, window, cx| {
        on_wheel(key, &h, ev, window, cx);
    })
}

/// Smooths discrete mouse-wheel notches (`ScrollDelta::Lines`) while leaving trackpads (`ScrollDelta::Pixels`) native.
pub fn on_wheel(key: &'static str, handle: &ScrollHandle, event: &ScrollWheelEvent, window: &mut Window, cx: &mut App) {
    // High-precision touchpads already deliver per-frame pixel deltas; hand control back immediately.
    if event.delta.precise() || is_reduced_motion() {
        cancel(key);
        return;
    }

    let max_y = f32::from(handle.max_offset().y).max(0.0);
    if max_y <= 0.0 {
        cancel(key);
        return;
    }

    let off = handle.offset();
    let jumped_y: f32 = off.y.into();
    // Use the exact pre-wheel offset captured before GPUI's built-in scroll listener mutated it.
    let (cur_y, delta_y) = match PRE_WHEEL_Y.with(|p| p.borrow().get(key).copied()) {
        Some(pre_y) => (pre_y.clamp(-max_y, 0.0), jumped_y - pre_y),
        None => {
            let delta = event.delta.pixel_delta(window.line_height());
            let dy: f32 = if !delta.y.is_zero() { delta.y.into() } else { delta.x.into() };
            ((jumped_y - dy).clamp(-max_y, 0.0), dy)
        }
    };
    if delta_y.abs() < 0.01 {
        return;
    }
    let now = Instant::now();
    let step_y = delta_y * WHEEL_MULTIPLIER;
    let target_y = SCROLL_ANIMS.with(|m| {
        let base = match m.borrow().get(key) {
            Some(ScrollAnim::Glide { target_y, .. }) => {
                let rem = *target_y - cur_y;
                if rem.abs() > 0.5 && rem.signum() == step_y.signum() { *target_y } else { cur_y }
            }
            _ => cur_y,
        };
        (base + step_y).clamp(-max_y, 0.0)
    });

    if (target_y - cur_y).abs() < SETTLE_EPS_PX {
        handle.set_offset(point(off.x, px(target_y.round().clamp(-max_y, 0.0))));
        cancel(key);
        return;
    }

    // Advance the first glide step immediately so the wheel frame itself moves visually with zero 1-frame stall.
    let (first_y, settled) = step_glide(cur_y, target_y, 1.0 / 60.0);
    handle.set_offset(point(off.x, px(first_y.clamp(-max_y, 0.0))));
    cx.stop_propagation();
    if settled {
        cancel(key);
    } else {
        SCROLL_ANIMS.with(|m| {
            m.borrow_mut().insert(key, ScrollAnim::Glide { handle: handle.clone(), target_y, last_t: now });
        });
        wake_pump(cx);
    }
}

/// Smoothly eases `handle` to a specific Y offset (0 at top, negative downward).
pub fn animate_to(key: &'static str, handle: &ScrollHandle, target_y: f32) {
    let max_y = f32::from(handle.max_offset().y).max(0.0);
    let clamped = target_y.clamp(-max_y, 0.0);
    let off = handle.offset();
    let cur_y: f32 = off.y.into();
    if is_reduced_motion() || (clamped - cur_y).abs() < 1.0 {
        cancel(key);
        handle.set_offset(point(off.x, px(clamped)));
        return;
    }
    let duration_s = jump_duration_secs((clamped - cur_y).abs());
    SCROLL_ANIMS.with(|m| {
        m.borrow_mut().insert(
            key,
            ScrollAnim::EaseTo {
                handle: handle.clone(),
                start_y: cur_y,
                target: ScrollTarget::Offset(clamped),
                started_at: Instant::now(),
                duration_s,
            },
        );
    });
}

/// Smoothly eases `handle` to the top (`y = 0`).
pub fn animate_to_top(key: &'static str, handle: &ScrollHandle) {
    animate_to(key, handle, 0.0);
}

/// Smoothly eases `handle` to the bottom while tracking dynamic height changes.
pub fn animate_to_bottom(key: &'static str, handle: &ScrollHandle) {
    let max_y = f32::from(handle.max_offset().y).max(0.0);
    let cur_y: f32 = handle.offset().y.into();
    let goal_y = -max_y;
    if is_reduced_motion() || max_y <= 0.5 || (goal_y - cur_y).abs() < 1.0 {
        cancel(key);
        handle.scroll_to_bottom();
        return;
    }
    let duration_s = jump_duration_secs((goal_y - cur_y).abs());
    SCROLL_ANIMS.with(|m| {
        m.borrow_mut().insert(
            key,
            ScrollAnim::EaseTo {
                handle: handle.clone(),
                start_y: cur_y,
                target: ScrollTarget::Bottom,
                started_at: Instant::now(),
                duration_s,
            },
        );
    });
}

/// Cancels any active smooth scroll on `key` so instant jumps or trackpads take over cleanly.
pub fn cancel(key: &'static str) {
    SCROLL_ANIMS.with(|m| {
        m.borrow_mut().remove(key);
    });
}

/// Returns true while `key` is easing toward the bottom so "Latest" badges do not flicker mid-flight.
pub fn is_animating_to_bottom(key: &'static str) -> bool {
    SCROLL_ANIMS.with(|m| matches!(m.borrow().get(key), Some(ScrollAnim::EaseTo { target: ScrollTarget::Bottom, .. })))
}

/// Advances all active smooth scroll animations once per frame and schedules the next VSync frame if needed.
pub fn pump(window: &mut Window) -> PumpResult {
    let now = Instant::now();
    let mut result = PumpResult::default();
    let still_active = SCROLL_ANIMS.with(|m| {
        let mut map = m.borrow_mut();
        if map.is_empty() {
            return false;
        }
        let mut finished = Vec::new();
        for (&key, anim) in map.iter_mut() {
            if key == CHAT {
                result.chat_changed = true;
            } else if key == TRAJ {
                result.traj_changed = true;
            }
            let done = match anim {
                ScrollAnim::Glide { handle, target_y, last_t } => {
                    let dt = now.saturating_duration_since(*last_t).as_secs_f32().clamp(MIN_DT_SECS, MAX_DT_SECS);
                    *last_t = now;
                    let max_y = f32::from(handle.max_offset().y).max(0.0);
                    *target_y = target_y.clamp(-max_y, 0.0);
                    let off = handle.offset();
                    let cur_y: f32 = off.y.into();
                    let (next_y, settled) = step_glide(cur_y, *target_y, dt);
                    handle.set_offset(point(off.x, px(next_y.clamp(-max_y, 0.0))));
                    settled
                }
                ScrollAnim::EaseTo { handle, start_y, target, started_at, duration_s } => {
                    let max_y = f32::from(handle.max_offset().y).max(0.0);
                    let goal_y = match *target {
                        ScrollTarget::Offset(y) => y.clamp(-max_y, 0.0),
                        ScrollTarget::Bottom => -max_y,
                    };
                    let elapsed = now.saturating_duration_since(*started_at).as_secs_f32();
                    let (next_y, settled) = step_ease_to(*start_y, goal_y, elapsed, *duration_s);
                    let off = handle.offset();
                    if settled && *target == ScrollTarget::Bottom {
                        handle.scroll_to_bottom();
                    } else {
                        handle.set_offset(point(off.x, px(next_y.clamp(-max_y, 0.0))));
                    }
                    settled
                }
            };
            if done {
                finished.push(key);
            }
        }
        for key in finished {
            map.remove(key);
        }
        !map.is_empty()
    });
    if still_active {
        window.request_animation_frame();
    }
    result
}

/// Computes exponential decay for a single wheel-glide step; returns `(next_y, settled)`.
pub(crate) fn step_glide(cur_y: f32, target_y: f32, dt_secs: f32) -> (f32, bool) {
    let rem = target_y - cur_y;
    if rem.abs() < SETTLE_EPS_PX {
        return (target_y, true);
    }
    let alpha = 1.0 - (-dt_secs / WHEEL_TAU_SECS).exp();
    let mut next_y = (cur_y + rem * alpha).round();
    if (next_y - cur_y).abs() < 1.0 {
        next_y = cur_y + rem.signum();
    }
    if (target_y - next_y).abs() < SETTLE_EPS_PX || (next_y - target_y).signum() == rem.signum() {
        (target_y, true)
    } else {
        (next_y, false)
    }
}

/// Computes cubic ease-out for a programmatic scroll jump; returns `(next_y, settled)`.
fn step_ease_to(start_y: f32, goal_y: f32, elapsed_secs: f32, duration_secs: f32) -> (f32, bool) {
    let t = (elapsed_secs / duration_secs.max(0.001)).clamp(0.0, 1.0);
    if t >= 1.0 || (goal_y - start_y).abs() < SETTLE_EPS_PX {
        return (goal_y, true);
    }
    let next_y = start_y + (goal_y - start_y) * ease_out_cubic(t);
    if (goal_y - next_y).abs() < SETTLE_EPS_PX { (goal_y, true) } else { (next_y, false) }
}

fn jump_duration_secs(dist_px: f32) -> f32 {
    0.22 + (dist_px / 4000.0).min(0.10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_glide_approaches_target_monotonically_and_settles() {
        let mut y = 0.0f32;
        let target = -180.0f32;
        let mut steps = 0;
        loop {
            let (next, done) = step_glide(y, target, 1.0 / 60.0);
            assert!(next <= y);
            assert!(next >= target);
            y = next;
            steps += 1;
            if done || steps > 120 {
                break;
            }
        }
        assert_eq!(y, target);
        assert!(steps > 5 && steps < 45);
    }

    #[test]
    fn step_ease_to_lands_at_goal_by_duration() {
        let (mid, done_mid) = step_ease_to(0.0, -500.0, 0.12, 0.24);
        assert!(!done_mid);
        assert!(mid < -300.0 && mid > -500.0);

        let (end, done_end) = step_ease_to(0.0, -500.0, 0.24, 0.24);
        assert!(done_end);
        assert_eq!(end, -500.0);
    }
}
