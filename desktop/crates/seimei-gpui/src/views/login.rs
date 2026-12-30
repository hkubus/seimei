//! Login screen matching login-desktop-dark.png.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::prelude::*;
use gpui::{AnimationExt, Context, Div, Focusable, FontWeight, KeyDownEvent, Window, div, px};

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::tonal_pill;
use crate::motion::{is_reduced_motion, rise_enter_animation};
use crate::theme::M3Shape;

static PENDING_PW_REFOCUS: AtomicBool = AtomicBool::new(false);

/// Flags the login password input to refocus after a 401 authentication failure.
pub(crate) fn request_password_refocus() {
    PENDING_PW_REFOCUS.store(true, Ordering::Relaxed);
}

/// Renders the login screen with window-aware 2px primary focus rings and password refocus on 401.
pub fn render_login_with_window(app: &SeimeiApp, window: &mut Window, cx: &mut Context<SeimeiApp>) -> Div {
    if PENDING_PW_REFOCUS.swap(false, Ordering::Relaxed) {
        let fh = app.login_password_input.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        app.login_password_input.update(cx, |i, cx| i.select_all(cx));
    }
    let t = &app.theme;
    let busy = app.state.auth_busy;
    let reduced = is_reduced_motion();

    let server_focused = app.login_server_input.read(cx).focus_handle(cx).is_focused(window);
    let pw_focused = app.login_password_input.read(cx).focus_handle(cx).is_focused(window);

    let field_box = |label: &'static str, focused: bool, input_el: gpui::AnyElement| {
        let wrap = div()
            .w_full()
            .min_h(px(52.0))
            .px(px(18.0))
            .rounded(px(M3Shape::LG))
            .bg(t.container)
            .flex()
            .items_center()
            .child(input_el);
        let styled_wrap = if focused {
            wrap.border_2().border_color(t.primary)
        } else {
            wrap.border_1().border_color(t.outline_variant)
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div().px(px(6.0)).text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child(label),
            )
            .child(styled_wrap)
    };

    let server_field = field_box("Server", server_focused, app.login_server_input.clone().into_any_element())
        .on_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
            let m = ev.keystroke.modifiers;
            if ev.keystroke.key.as_str() == "enter" && !m.control && !m.alt && !m.platform {
                cx.stop_propagation();
                app.submit_password_login(window, cx);
            }
        }));

    let mut form = div()
        .w_full()
        .max_w(px(360.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(14.0))
        .on_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key.as_str() == "tab" {
                cx.stop_propagation();
                app.focus_next_login_field(ev.keystroke.modifiers.shift, window, cx);
            }
        }))
        .child(icon(Icon::Mark, 40.0, t.primary))
        .child(
            div()
                .text_size(px(28.0))
                .line_height(px(36.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .child(app.state.brand.clone()),
        )
        .child(server_field)
        .child(field_box("Password", pw_focused, app.login_password_input.clone().into_any_element()))
        .child(
            tonal_pill("login-submit", if busy { "Signing in..." } else { "Log in" }, t)
                .w_full()
                .h(px(56.0))
                .rounded(px(28.0))
                .text_size(px(16.0))
                .when(busy, |el| el.opacity(0.6).cursor_default())
                .when(!busy, |el| el.on_click(cx.listener(|app, _, window, cx| app.submit_password_login(window, cx)))),
        );

    // Reserve a constant 21px error slot so the centered form never jumps when an error appears.
    let err_slot = div()
        .w_full()
        .min_h(px(21.0))
        .px(px(6.0))
        .text_size(px(14.0))
        .line_height(px(21.0))
        .text_color(t.error)
        .child(app.state.auth_error.clone().unwrap_or_default());
    form = form.child(err_slot);

    let animated_form = form.with_animation("login-form-rise", rise_enter_animation(reduced), move |el, delta| {
        if reduced { el } else { el.mt(px((1.0 - delta) * 16.0)).opacity(delta.clamp(0.0, 1.0)) }
    });

    div().size_full().flex().items_center().justify_center().p(px(24.0)).child(animated_form)
}
