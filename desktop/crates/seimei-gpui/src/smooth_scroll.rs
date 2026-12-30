//! Framerate-independent smooth scrolling for mouse wheels and programmatic scroll jumps.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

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
const SETTLE_EPS_PX: f32 = 0.75;
const INITIAL_STEP_SECS: f32 = 1.0 / 60.0;
const MIN_DT_SECS: f32 = 0.004;
const MAX_DT_SECS: f32 = 0.05;

#[derive(Clone, Copy, PartialEq)]
enum ScrollTarget {
    Offset(f32),
    Bottom,
}

enum ScrollAnim {
    Glide { handle: ScrollHandle, target_y: f32, last_t: Instant, track_bottom: bool },
    EaseTo { handle: ScrollHandle, start_y: f32, target: ScrollTarget, started_at: Instant, duration_s: f32 },
}

#[derive(Default, Clone, Copy)]
pub struct PumpResult {
    pub chat_changed: bool,
    pub traj_changed: bool,
    pub detail_changed: bool,
    pub page_changed: bool,
}

thread_local! {
    static SCROLL_ANIMS: RefCell<HashMap<&'static str, ScrollAnim>> = RefCell::new(HashMap::new());
    static STATIC_HANDLES: RefCell<HashMap<&'static str, ScrollHandle>> = RefCell::new(HashMap::new());
    static TRACKED_HANDLES: RefCell<HashMap<&'static str, ScrollHandle>> = RefCell::new(HashMap::new());
    static PRE_WHEEL_Y: RefCell<HashMap<&'static str, f32>> = RefCell::new(HashMap::new());
    static PUMP_ENTITY: RefCell<Option<EntityId>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static TEST_CLOCK: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

fn clock_now() -> Instant {
    #[cfg(test)]
    {
        TEST_CLOCK.with(|c| c.borrow().unwrap_or_else(Instant::now))
    }
    #[cfg(not(test))]
    {
        Instant::now()
    }
}

/// Scoped manual clock for deterministic smooth-scroll tests regardless of OS timer granularity.
#[cfg(test)]
pub(crate) struct TestClockGuard;

#[cfg(test)]
impl TestClockGuard {
    pub(crate) fn new() -> Self {
        TEST_CLOCK.with(|c| *c.borrow_mut() = Some(Instant::now()));
        Self
    }

    pub(crate) fn advance(&self, delta: Duration) {
        TEST_CLOCK.with(|c| {
            if let Some(t) = c.borrow_mut().as_mut() {
                *t += delta;
            }
        });
    }
}

#[cfg(test)]
impl Drop for TestClockGuard {
    fn drop(&mut self) {
        TEST_CLOCK.with(|c| *c.borrow_mut() = None);
    }
}

/// Clears retained smooth-scroll animations and handles when closing the window.
pub(crate) fn clear_caches() {
    SCROLL_ANIMS.with(|m| m.borrow_mut().clear());
    STATIC_HANDLES.with(|m| m.borrow_mut().clear());
    TRACKED_HANDLES.with(|m| m.borrow_mut().clear());
    PRE_WHEEL_Y.with(|m| m.borrow_mut().clear());
    PUMP_ENTITY.with(|slot| *slot.borrow_mut() = None);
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
    // Consume the exact pre-wheel offset captured before GPUI's built-in scroll listener mutated it.
    let (cur_y, delta_y) = match PRE_WHEEL_Y.with(|p| p.borrow_mut().remove(key)) {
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
    let now = clock_now();
    let step_y = delta_y * WHEEL_MULTIPLIER;
    let (target_y, track_bottom) = SCROLL_ANIMS.with(|m| {
        let map = m.borrow();
        let base = match map.get(key) {
            Some(ScrollAnim::Glide { target_y, track_bottom, .. }) => {
                let effective_target = if *track_bottom { -max_y } else { *target_y };
                let rem = effective_target - cur_y;
                if rem.abs() > 0.5 && rem.signum() == step_y.signum() { effective_target } else { cur_y }
            }
            _ => cur_y,
        };
        let raw = (base + step_y).round();
        // Downward wheel events hitting the bottom edge track live max_offset growth during streaming.
        let hit_bottom = step_y < 0.0 && raw <= -max_y + 1.0;
        (raw.clamp(-max_y, 0.0), hit_bottom)
    });

    if (target_y - cur_y).abs() < SETTLE_EPS_PX {
        if track_bottom {
            handle.scroll_to_bottom();
        } else {
            handle.set_offset(point(off.x, px(target_y)));
        }
        cancel(key);
        return;
    }

    // Undo GPUI's unsmoothed wheel jump and let the frame pump advance exactly once per frame.
    // Seeding a new glide with last_t = now - 16.67ms gives immediate motion on the wheel's own frame without double-stepping.
    handle.set_offset(point(off.x, px(cur_y)));
    cx.stop_propagation();
    SCROLL_ANIMS.with(|m| {
        let mut map = m.borrow_mut();
        match map.get_mut(key) {
            Some(ScrollAnim::Glide {
                handle: existing_handle,
                target_y: existing_target,
                track_bottom: existing_track_bottom,
                ..
            }) => {
                *existing_handle = handle.clone();
                *existing_target = target_y;
                *existing_track_bottom = track_bottom;
            }
            _ => {
                let seed_t = now.checked_sub(Duration::from_secs_f32(INITIAL_STEP_SECS)).unwrap_or(now);
                map.insert(key, ScrollAnim::Glide { handle: handle.clone(), target_y, last_t: seed_t, track_bottom });
            }
        }
    });
    // wake_pump notifies the scroll-pump entity without calling window.request_animation_frame() during event dispatch.
    wake_pump(cx);
}

/// Smoothly eases `handle` to a specific Y offset (0 at top, negative downward).
pub fn animate_to(key: &'static str, handle: &ScrollHandle, target_y: f32, cx: &mut App) {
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
                started_at: clock_now(),
                duration_s,
            },
        );
    });
    wake_pump(cx);
}

/// Smoothly eases `handle` to the top (`y = 0`).
pub fn animate_to_top(key: &'static str, handle: &ScrollHandle, cx: &mut App) {
    animate_to(key, handle, 0.0, cx);
}

/// Smoothly eases `handle` to the bottom while tracking dynamic height changes.
pub fn animate_to_bottom(key: &'static str, handle: &ScrollHandle, cx: &mut App) {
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
                started_at: clock_now(),
                duration_s,
            },
        );
    });
    wake_pump(cx);
}

/// Returns the intended Y offset, using the active glide target so upward scrolls unpin immediately.
pub fn effective_offset_y(key: &'static str, handle: &ScrollHandle) -> f32 {
    SCROLL_ANIMS.with(|m| match m.borrow().get(key) {
        Some(ScrollAnim::Glide { track_bottom: true, .. }) => -f32::from(handle.max_offset().y).max(0.0),
        Some(ScrollAnim::Glide { target_y, .. }) => *target_y,
        Some(ScrollAnim::EaseTo { target: ScrollTarget::Offset(y), .. }) => *y,
        Some(ScrollAnim::EaseTo { target: ScrollTarget::Bottom, .. }) => -f32::from(handle.max_offset().y).max(0.0),
        None => f32::from(handle.offset().y),
    })
}

/// Immediately jumps to the bottom after cancelling any active glide so stale glide targets cannot pull back up.
pub fn scroll_to_bottom(key: &'static str, handle: &ScrollHandle) {
    cancel(key);
    handle.scroll_to_bottom();
}

/// Keeps a pinned viewport following live growth without cancelling an active bottom-tracking glide or ease.
pub fn follow_bottom(key: &'static str, handle: &ScrollHandle) {
    if is_animating_to_bottom(key) {
        return;
    }
    cancel(key);
    handle.scroll_to_bottom();
}

/// Shifts any active smooth-scroll animation for `key` by `delta_y` when virtualized content above the viewport resizes.
pub fn shift_offset(key: &'static str, delta_y: f32) {
    if delta_y.abs() < 0.01 {
        return;
    }
    SCROLL_ANIMS.with(|m| {
        if let Some(anim) = m.borrow_mut().get_mut(key) {
            match anim {
                ScrollAnim::Glide { target_y, track_bottom, .. } => {
                    if !*track_bottom {
                        *target_y = (*target_y + delta_y).min(0.0);
                    }
                }
                ScrollAnim::EaseTo { start_y, target, .. } => {
                    *start_y = (*start_y + delta_y).min(0.0);
                    if let ScrollTarget::Offset(y) = target {
                        *y = (*y + delta_y).min(0.0);
                    }
                }
            }
        }
    });
}

/// Cancels any active smooth scroll on `key` so instant jumps or trackpads take over cleanly.
pub fn cancel(key: &'static str) {
    SCROLL_ANIMS.with(|m| {
        m.borrow_mut().remove(key);
    });
}

/// Returns true while `key` is gliding or easing toward the bottom so "Latest" badges do not flicker mid-flight.
pub fn is_animating_to_bottom(key: &'static str) -> bool {
    SCROLL_ANIMS.with(|m| {
        matches!(
            m.borrow().get(key),
            Some(
                ScrollAnim::EaseTo { target: ScrollTarget::Bottom, .. } | ScrollAnim::Glide { track_bottom: true, .. }
            )
        )
    })
}

/// Advances all active smooth scroll animations once per frame and schedules the next VSync frame if needed.
/// Must only be called from within `render()` (where `current_view()` is valid), not from event handlers.
pub fn pump(window: &mut Window) -> PumpResult {
    let now = clock_now();
    let mut result = PumpResult::default();
    let still_active = SCROLL_ANIMS.with(|m| {
        let mut map = m.borrow_mut();
        if map.is_empty() {
            return false;
        }
        let mut finished = Vec::new();
        for (&key, anim) in map.iter_mut() {
            match key {
                CHAT => result.chat_changed = true,
                TRAJ => result.traj_changed = true,
                DETAIL => result.detail_changed = true,
                PAGE => result.page_changed = true,
                _ => {}
            }
            let done = match anim {
                ScrollAnim::Glide { handle, target_y, last_t, track_bottom } => {
                    let dt = now.saturating_duration_since(*last_t).as_secs_f32().clamp(MIN_DT_SECS, MAX_DT_SECS);
                    *last_t = now;
                    let max_y = f32::from(handle.max_offset().y).max(0.0);
                    if *track_bottom {
                        *target_y = -max_y;
                    } else {
                        *target_y = target_y.clamp(-max_y, 0.0);
                    }
                    let off = handle.offset();
                    let cur_y: f32 = off.y.into();
                    let (next_y, settled) = step_glide(cur_y, *target_y, dt);
                    if settled && *track_bottom {
                        handle.scroll_to_bottom();
                    } else {
                        handle.set_offset(point(off.x, px(next_y.clamp(-max_y, 0.0))));
                    }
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
    let next_y = cur_y + rem * alpha;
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
    fn step_glide_settles_immediately_when_within_epsilon() {
        let (next, done) = step_glide(0.0, -0.3, 1.0 / 60.0);
        assert!(done);
        assert_eq!(next, -0.3);
    }

    #[test]
    fn step_glide_handles_zero_distance() {
        let (next, done) = step_glide(-100.0, -100.0, 1.0 / 60.0);
        assert!(done);
        assert_eq!(next, -100.0);
    }

    #[test]
    fn step_glide_positive_direction() {
        let mut y = -500.0f32;
        let target = 0.0f32;
        let mut steps = 0;
        loop {
            let (next, done) = step_glide(y, target, 1.0 / 60.0);
            assert!(next >= y);
            assert!(next <= target);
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
    fn step_glide_framerate_independence() {
        // At different frame rates, the total time to settle should be similar.
        // 60fps: dt = 16.67ms
        let mut y_60 = 0.0f32;
        let target = -200.0f32;
        let mut t_60 = 0.0f32;
        loop {
            let dt = 1.0 / 60.0;
            let (next, done) = step_glide(y_60, target, dt);
            y_60 = next;
            t_60 += dt;
            if done || t_60 > 2.0 {
                break;
            }
        }

        // 144fps: dt = 6.94ms
        let mut y_144 = 0.0f32;
        let mut t_144 = 0.0f32;
        loop {
            let dt = 1.0 / 144.0;
            let (next, done) = step_glide(y_144, target, dt);
            y_144 = next;
            t_144 += dt;
            if done || t_144 > 2.0 {
                break;
            }
        }

        // Both should settle at the target.
        assert_eq!(y_60, target);
        assert_eq!(y_144, target);
        // The time to settle should be within 2x of each other (exponential decay
        // is framerate-independent in continuous time, but discrete sampling
        // introduces small differences).
        assert!((t_60 - t_144).abs() < 0.1);
    }

    #[test]
    fn step_glide_large_dt_clamped_behavior() {
        // A very large dt should still make progress but not overshoot.
        let (next, _done) = step_glide(0.0, -100.0, 1.0);
        assert!(next < 0.0);
        assert!(next >= -100.0);
    }

    #[test]
    fn step_glide_tiny_dt_makes_tiny_progress() {
        let (next, done) = step_glide(0.0, -100.0, 0.0001);
        assert!(!done);
        assert!(next < 0.0);
        assert!(next > -1.0);
    }

    #[test]
    fn shift_offset_moves_active_glide_target_in_lockstep() {
        let h = ScrollHandle::new();
        SCROLL_ANIMS.with(|m| {
            m.borrow_mut().insert(
                CHAT,
                ScrollAnim::Glide { handle: h.clone(), target_y: -500.0, last_t: Instant::now(), track_bottom: false },
            );
        });
        assert_eq!(effective_offset_y(CHAT, &h), -500.0);
        shift_offset(CHAT, -200.0);
        assert_eq!(effective_offset_y(CHAT, &h), -700.0);
        shift_offset(CHAT, 900.0);
        assert_eq!(effective_offset_y(CHAT, &h), 0.0);
        cancel(CHAT);
    }

    #[test]
    fn follow_bottom_cancels_stale_fixed_glide_but_preserves_bottom_tracking() {
        let h = ScrollHandle::new();
        SCROLL_ANIMS.with(|m| {
            m.borrow_mut().insert(
                CHAT,
                ScrollAnim::Glide { handle: h.clone(), target_y: -500.0, last_t: Instant::now(), track_bottom: false },
            );
        });
        follow_bottom(CHAT, &h);
        assert!(!has_active(), "stale fixed glide must be cancelled before scroll_to_bottom");

        SCROLL_ANIMS.with(|m| {
            m.borrow_mut().insert(
                CHAT,
                ScrollAnim::Glide { handle: h.clone(), target_y: -500.0, last_t: Instant::now(), track_bottom: true },
            );
        });
        follow_bottom(CHAT, &h);
        assert!(is_animating_to_bottom(CHAT), "bottom-tracking glide should remain active");
        scroll_to_bottom(CHAT, &h);
        assert!(!has_active(), "explicit scroll_to_bottom must cancel any active animation");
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

    #[test]
    fn step_ease_to_settles_immediately_at_goal() {
        let (next, done) = step_ease_to(-500.0, -500.0, 0.0, 0.24);
        assert!(done);
        assert_eq!(next, -500.0);
    }

    #[test]
    fn step_ease_to_settles_immediately_within_epsilon() {
        let (next, done) = step_ease_to(0.0, -0.3, 0.0, 0.24);
        assert!(done);
        assert_eq!(next, -0.3);
    }

    #[test]
    fn step_ease_to_clamps_elapsed_to_duration() {
        // Elapsed > duration should clamp to goal.
        let (next, done) = step_ease_to(0.0, -500.0, 1.0, 0.24);
        assert!(done);
        assert_eq!(next, -500.0);
    }

    #[test]
    fn step_ease_to_zero_duration() {
        // Zero duration should be treated as instant.
        let (next, done) = step_ease_to(0.0, -500.0, 0.001, 0.0);
        assert!(done);
        assert_eq!(next, -500.0);
    }

    #[test]
    fn step_ease_to_positive_direction() {
        let (mid, done_mid) = step_ease_to(-500.0, 0.0, 0.12, 0.24);
        assert!(!done_mid);
        assert!(mid > -300.0 && mid < 0.0);

        let (end, done_end) = step_ease_to(-500.0, 0.0, 0.24, 0.24);
        assert!(done_end);
        assert_eq!(end, 0.0);
    }

    #[test]
    fn step_ease_to_monotonic() {
        let mut prev = 0.0f32;
        for i in 0..=24 {
            let t = i as f32 * 0.01;
            let (next, _) = step_ease_to(0.0, -500.0, t, 0.24);
            assert!(next <= prev);
            prev = next;
        }
    }

    #[test]
    fn jump_duration_scales_with_distance() {
        let short = jump_duration_secs(100.0);
        let long = jump_duration_secs(5000.0);
        assert!(short >= 0.22);
        assert!(long > short);
        assert!(long <= 0.32); // 0.22 + 0.10 max
    }

    #[test]
    fn jump_duration_has_minimum() {
        let d = jump_duration_secs(0.0);
        assert_eq!(d, 0.22);
    }

    #[test]
    fn jump_duration_has_maximum() {
        let d = jump_duration_secs(100000.0);
        assert_eq!(d, 0.32);
    }
}
