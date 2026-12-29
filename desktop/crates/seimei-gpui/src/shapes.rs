//! Material 3 Expressive polygon badges, 7-shape morphing loader, wavy progress bar, and usage rings.
//! Polygon coordinates match web/style.css and web/loader.js verbatim.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Element, ElementId, Entity, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, ParentElement, PathBuilder, Pixels, Render, Styled, Task, Window,
    canvas, div, point, px,
};

use crate::assets::{Icon, icon};
use crate::motion::{
    ease_in_out_cubic, effective_reduced_motion, pulse_opacity, spring_fast_eval, spring_standard_eval,
};
use crate::theme::AlphaExt;

/// 40-vertex normalized (0..100) M3E polygons from web/style.css.
const SHAPE_COOKIE4: [(f32, f32); 40] = [
    (50.58, 6.04),
    (57.78, 4.71),
    (66.58, 1.14),
    (76.26, 0.09),
    (85.39, 2.61),
    (92.95, 8.16),
    (98.05, 16.04),
    (99.95, 25.37),
    (98.26, 35.01),
    (94.87, 43.49),
    (93.96, 50.58),
    (95.29, 57.78),
    (98.86, 66.58),
    (99.91, 76.26),
    (97.39, 85.39),
    (91.84, 92.95),
    (83.96, 98.05),
    (74.63, 99.95),
    (64.99, 98.26),
    (56.51, 94.87),
    (49.42, 93.96),
    (42.22, 95.29),
    (33.42, 98.86),
    (23.74, 99.91),
    (14.61, 97.39),
    (7.05, 91.84),
    (1.95, 83.96),
    (0.05, 74.63),
    (1.74, 64.99),
    (5.13, 56.51),
    (6.04, 49.42),
    (4.71, 42.22),
    (1.14, 33.42),
    (0.09, 23.74),
    (2.61, 14.61),
    (8.16, 7.05),
    (16.04, 1.95),
    (25.37, 0.05),
    (35.01, 1.74),
    (43.49, 5.13),
];

const SHAPE_COOKIE6: [(f32, f32); 40] = [
    (50.65, 0.02),
    (58.35, 1.43),
    (65.24, 5.12),
    (71.08, 9.94),
    (77.59, 13.06),
    (84.75, 16.15),
    (90.66, 21.26),
    (94.75, 27.93),
    (96.59, 35.53),
    (96.03, 43.33),
    (95.18, 50.59),
    (96.34, 57.96),
    (96.47, 65.78),
    (94.21, 73.26),
    (89.78, 79.70),
    (83.60, 84.49),
    (76.38, 87.32),
    (70.11, 90.77),
    (64.18, 95.67),
    (57.10, 98.98),
    (49.35, 99.98),
    (41.65, 98.57),
    (34.76, 94.88),
    (28.92, 90.06),
    (22.41, 86.94),
    (15.25, 83.85),
    (9.34, 78.74),
    (5.25, 72.07),
    (3.41, 64.47),
    (3.97, 56.67),
    (4.82, 49.41),
    (3.66, 42.04),
    (3.53, 34.22),
    (5.79, 26.74),
    (10.22, 20.30),
    (16.40, 15.51),
    (23.62, 12.68),
    (29.89, 9.23),
    (35.82, 4.33),
    (42.90, 1.02),
];

const SHAPE_COOKIE9: [(f32, f32); 40] = [
    (50.65, 0.54),
    (58.11, 2.78),
    (64.52, 7.22),
    (71.74, 8.67),
    (79.56, 10.41),
    (85.37, 15.55),
    (88.09, 23.08),
    (91.08, 29.74),
    (96.78, 35.48),
    (99.83, 42.77),
    (98.95, 50.64),
    (95.66, 57.85),
    (95.58, 65.47),
    (94.98, 73.66),
    (90.52, 80.26),
    (83.22, 84.10),
    (77.36, 88.71),
    (72.41, 95.45),
    (65.25, 99.12),
    (57.06, 98.71),
    (49.38, 97.16),
    (41.56, 99.09),
    (33.44, 98.77),
    (26.60, 94.48),
    (21.82, 87.74),
    (15.52, 83.59),
    (8.50, 79.33),
    (4.64, 72.37),
    (4.68, 64.07),
    (3.99, 56.67),
    (0.62, 49.35),
    (0.40, 41.48),
    (4.10, 34.42),
    (9.62, 28.75),
    (12.14, 21.73),
    (15.41, 14.49),
    (21.63, 9.85),
    (29.62, 8.66),
    (36.55, 6.68),
    (43.06, 2.14),
];

const SHAPE_COOKIE12: [(f32, f32); 40] = [
    (50.65, 0.02),
    (57.92, 3.91),
    (64.83, 6.30),
    (73.20, 5.89),
    (79.00, 11.16),
    (82.66, 18.19),
    (90.10, 21.66),
    (94.44, 28.09),
    (93.71, 36.43),
    (97.16, 43.16),
    (99.98, 50.65),
    (96.09, 57.92),
    (93.70, 64.83),
    (94.11, 73.20),
    (88.84, 79.00),
    (81.81, 82.66),
    (78.34, 90.10),
    (71.91, 94.44),
    (63.57, 93.71),
    (56.84, 97.16),
    (49.35, 99.98),
    (42.08, 96.09),
    (35.17, 93.70),
    (26.80, 94.11),
    (21.00, 88.84),
    (17.34, 81.81),
    (9.90, 78.34),
    (5.56, 71.91),
    (6.29, 63.57),
    (2.84, 56.84),
    (0.02, 49.35),
    (3.91, 42.08),
    (6.30, 35.17),
    (5.89, 26.80),
    (11.16, 21.00),
    (18.19, 17.34),
    (21.66, 9.90),
    (28.09, 5.56),
    (36.43, 6.29),
    (43.16, 2.84),
];

const SHAPE_CLOVER4: [(f32, f32); 40] = [
    (50.56, 6.99),
    (58.18, 2.38),
    (66.92, 0.16),
    (75.97, 0.63),
    (84.50, 3.80),
    (91.70, 9.37),
    (96.91, 16.85),
    (99.64, 25.52),
    (99.65, 34.58),
    (97.00, 43.19),
    (93.01, 50.56),
    (97.62, 58.18),
    (99.84, 66.92),
    (99.37, 75.97),
    (96.20, 84.50),
    (90.63, 91.70),
    (83.15, 96.91),
    (74.48, 99.64),
    (65.42, 99.65),
    (56.81, 97.00),
    (49.44, 93.01),
    (41.82, 97.62),
    (33.08, 99.84),
    (24.03, 99.37),
    (15.50, 96.20),
    (8.30, 90.63),
    (3.09, 83.15),
    (0.36, 74.48),
    (0.35, 65.42),
    (3.00, 56.81),
    (6.99, 49.44),
    (2.38, 41.82),
    (0.16, 33.08),
    (0.63, 24.03),
    (3.80, 15.50),
    (9.37, 8.30),
    (16.85, 3.09),
    (25.52, 0.36),
    (34.58, 0.35),
    (43.19, 3.00),
];

const SHAPE_CLOVER8: [(f32, f32); 40] = [
    (50.61, 3.41),
    (58.53, 0.37),
    (66.77, 0.59),
    (74.23, 3.94),
    (79.88, 9.98),
    (83.38, 17.48),
    (91.12, 20.94),
    (96.80, 26.92),
    (99.71, 34.57),
    (99.43, 42.83),
    (96.59, 50.61),
    (99.63, 58.53),
    (99.41, 66.77),
    (96.06, 74.23),
    (90.02, 79.88),
    (82.52, 83.38),
    (79.06, 91.12),
    (73.08, 96.80),
    (65.43, 99.71),
    (57.17, 99.43),
    (49.39, 96.59),
    (41.47, 99.63),
    (33.23, 99.41),
    (25.77, 96.06),
    (20.12, 90.02),
    (16.62, 82.52),
    (8.88, 79.06),
    (3.20, 73.08),
    (0.29, 65.43),
    (0.57, 57.17),
    (3.41, 49.39),
    (0.37, 41.47),
    (0.59, 33.23),
    (3.94, 25.77),
    (9.98, 20.12),
    (17.48, 16.62),
    (20.94, 8.88),
    (26.92, 3.20),
    (34.57, 0.29),
    (42.83, 0.57),
];

const SHAPE_SUNNY: [(f32, f32); 40] = [
    (50.65, 0.03),
    (57.86, 4.23),
    (63.81, 9.30),
    (70.23, 11.55),
    (78.23, 12.19),
    (85.80, 15.13),
    (87.92, 23.20),
    (88.55, 30.99),
    (91.49, 37.12),
    (96.70, 43.23),
    (99.97, 50.65),
    (95.77, 57.86),
    (90.70, 63.81),
    (88.45, 70.23),
    (87.81, 78.23),
    (84.87, 85.80),
    (76.80, 87.92),
    (69.01, 88.55),
    (62.88, 91.49),
    (56.77, 96.70),
    (49.35, 99.97),
    (42.14, 95.77),
    (36.19, 90.70),
    (29.77, 88.45),
    (21.77, 87.81),
    (14.20, 84.87),
    (12.08, 76.80),
    (11.45, 69.01),
    (8.51, 62.88),
    (3.30, 56.77),
    (0.03, 49.35),
    (4.23, 42.14),
    (9.30, 36.19),
    (11.55, 29.77),
    (12.19, 21.77),
    (15.13, 14.20),
    (23.20, 12.08),
    (30.99, 11.45),
    (37.12, 8.51),
    (43.23, 3.30),
];

const SHAPE_VERY_SUNNY: [(f32, f32); 40] = [
    (50.65, 0.03),
    (57.75, 4.90),
    (62.77, 12.38),
    (68.74, 14.38),
    (78.20, 12.23),
    (85.80, 15.13),
    (87.37, 23.59),
    (85.63, 32.43),
    (88.44, 38.07),
    (96.65, 43.24),
    (99.97, 50.65),
    (95.10, 57.75),
    (87.62, 62.77),
    (85.62, 68.74),
    (87.77, 78.20),
    (84.87, 85.80),
    (76.41, 87.37),
    (67.57, 85.63),
    (61.93, 88.44),
    (56.76, 96.65),
    (49.35, 99.97),
    (42.25, 95.10),
    (37.23, 87.62),
    (31.26, 85.62),
    (21.80, 87.77),
    (14.20, 84.87),
    (12.63, 76.41),
    (14.37, 67.57),
    (11.56, 61.93),
    (3.35, 56.76),
    (0.03, 49.35),
    (4.90, 42.25),
    (12.38, 37.23),
    (14.38, 31.26),
    (12.23, 21.80),
    (15.13, 14.20),
    (23.59, 12.63),
    (32.43, 14.37),
    (38.07, 11.56),
    (43.24, 3.35),
];

const SHAPE_SOFT_BURST: [(f32, f32); 40] = [
    (50.65, 0.05),
    (57.36, 7.18),
    (62.67, 12.68),
    (70.88, 10.31),
    (79.89, 9.97),
    (81.12, 19.68),
    (82.18, 27.25),
    (90.23, 30.16),
    (97.71, 35.19),
    (93.00, 43.77),
    (89.41, 50.52),
    (94.20, 57.60),
    (97.30, 66.06),
    (88.45, 70.23),
    (81.58, 73.58),
    (81.30, 82.13),
    (78.83, 90.79),
    (69.22, 88.97),
    (61.69, 87.64),
    (56.44, 94.39),
    (49.35, 99.95),
    (42.64, 92.82),
    (37.33, 87.32),
    (29.12, 89.69),
    (20.11, 90.03),
    (18.88, 80.32),
    (17.82, 72.75),
    (9.77, 69.84),
    (2.29, 64.81),
    (7.00, 56.23),
    (10.59, 49.48),
    (5.80, 42.40),
    (2.70, 33.94),
    (11.55, 29.77),
    (18.42, 26.42),
    (18.70, 17.87),
    (21.17, 9.21),
    (30.78, 11.03),
    (38.31, 12.36),
    (43.56, 5.61),
];

const SHAPE_FLOWER: [(f32, f32); 40] = [
    (50.65, 0.01),
    (57.65, 5.47),
    (61.82, 15.19),
    (67.78, 16.21),
    (77.76, 12.82),
    (85.81, 15.12),
    (86.90, 23.92),
    (82.97, 33.74),
    (86.47, 38.68),
    (95.92, 43.34),
    (99.99, 50.65),
    (94.53, 57.65),
    (84.81, 61.82),
    (83.79, 67.78),
    (87.18, 77.76),
    (84.88, 85.81),
    (76.08, 86.90),
    (66.26, 82.97),
    (61.32, 86.47),
    (56.66, 95.92),
    (49.35, 99.99),
    (42.35, 94.53),
    (38.18, 84.81),
    (32.22, 83.79),
    (22.24, 87.18),
    (14.19, 84.88),
    (13.10, 76.08),
    (17.03, 66.26),
    (13.53, 61.32),
    (4.08, 56.66),
    (0.01, 49.35),
    (5.47, 42.35),
    (15.19, 38.18),
    (16.21, 32.22),
    (12.82, 22.24),
    (15.12, 14.19),
    (23.92, 13.10),
    (33.74, 17.03),
    (38.68, 13.53),
    (43.34, 4.08),
];

const SHAPE_PENTAGON: [(f32, f32); 40] = [
    (50.62, 2.98),
    (57.76, 4.81),
    (63.94, 8.94),
    (69.53, 12.89),
    (74.89, 16.67),
    (80.30, 20.49),
    (86.03, 24.53),
    (92.45, 29.06),
    (98.02, 35.09),
    (100.00, 42.75),
    (98.31, 50.63),
    (95.88, 57.88),
    (93.58, 64.79),
    (91.27, 71.71),
    (88.83, 79.00),
    (86.07, 87.02),
    (80.82, 93.62),
    (73.11, 96.86),
    (64.61, 97.04),
    (56.82, 97.04),
    (49.38, 97.04),
    (41.92, 97.04),
    (34.03, 97.04),
    (25.49, 96.58),
    (18.09, 92.73),
    (13.39, 85.66),
    (10.75, 77.74),
    (8.34, 70.54),
    (6.04, 63.65),
    (3.72, 56.71),
    (1.27, 49.36),
    (0.07, 41.42),
    (2.67, 33.93),
    (8.68, 28.26),
    (14.96, 23.83),
    (20.62, 19.84),
    (26.00, 16.04),
    (31.38, 12.25),
    (37.04, 8.25),
    (43.37, 4.29),
];

const SHAPE_GEM: [(f32, f32); 40] = [
    (50.65, 0.01),
    (58.31, 1.67),
    (64.99, 5.84),
    (70.96, 10.15),
    (76.68, 14.28),
    (82.41, 18.42),
    (88.15, 23.04),
    (92.31, 29.13),
    (94.33, 36.24),
    (95.35, 43.42),
    (96.37, 50.61),
    (97.44, 58.15),
    (98.47, 66.45),
    (96.97, 74.71),
    (92.39, 81.65),
    (85.37, 86.31),
    (78.02, 89.65),
    (71.10, 92.79),
    (64.25, 95.89),
    (57.09, 98.92),
    (49.35, 99.99),
    (41.66, 98.52),
    (34.60, 95.36),
    (27.78, 92.24),
    (20.84, 89.05),
    (13.41, 85.64),
    (6.71, 80.59),
    (2.58, 73.38),
    (1.60, 65.03),
    (2.76, 56.85),
    (3.85, 49.40),
    (4.89, 42.25),
    (5.95, 35.05),
    (8.29, 28.06),
    (12.74, 22.18),
    (18.57, 17.73),
    (24.29, 13.63),
    (30.03, 9.51),
    (36.08, 5.18),
    (42.93, 1.25),
];

const SHAPE_PUFFY_DIAMOND: [(f32, f32); 40] = [
    (50.65, 0.02),
    (58.16, 2.49),
    (63.73, 9.55),
    (66.92, 17.85),
    (73.18, 18.96),
    (78.24, 22.49),
    (81.41, 27.80),
    (82.05, 34.19),
    (92.00, 36.96),
    (98.22, 43.01),
    (99.98, 50.65),
    (97.51, 58.16),
    (90.45, 63.73),
    (82.15, 66.92),
    (81.04, 73.18),
    (77.51, 78.24),
    (72.20, 81.41),
    (65.81, 82.05),
    (63.04, 92.00),
    (56.99, 98.22),
    (49.35, 99.98),
    (41.84, 97.51),
    (36.27, 90.45),
    (33.08, 82.15),
    (26.82, 81.04),
    (21.76, 77.51),
    (18.59, 72.20),
    (17.95, 65.81),
    (8.00, 63.04),
    (1.78, 56.99),
    (0.02, 49.35),
    (2.49, 41.84),
    (9.55, 36.27),
    (17.85, 33.08),
    (18.96, 26.82),
    (22.49, 21.76),
    (27.80, 18.59),
    (34.19, 17.95),
    (36.96, 8.00),
    (43.01, 1.78),
];

pub fn polygon_for(name: &str) -> &'static [(f32, f32)] {
    match name {
        "cookie4" => &SHAPE_COOKIE4,
        "cookie6" => &SHAPE_COOKIE6,
        "cookie9" => &SHAPE_COOKIE9,
        "cookie12" => &SHAPE_COOKIE12,
        "clover4" => &SHAPE_CLOVER4,
        "clover8" => &SHAPE_CLOVER8,
        "sunny" => &SHAPE_SUNNY,
        "very-sunny" => &SHAPE_VERY_SUNNY,
        "soft-burst" => &SHAPE_SOFT_BURST,
        "flower" => &SHAPE_FLOWER,
        "pentagon" => &SHAPE_PENTAGON,
        "gem" => &SHAPE_GEM,
        "puffy-diamond" => &SHAPE_PUFFY_DIAMOND,
        _ => &SHAPE_COOKIE9,
    }
}

/// Computes the breathing scale for a working badge at normalized cycle position `frac` in `[0, 1)`.
/// Produces 4 dips (`1.0 -> 0.92 -> 1.0`) per 9s full rotation, matching `@keyframes tile-work` in web/style.css.
pub fn working_badge_scale(frac: f32) -> f32 {
    let dip = (1.0 - (frac * 8.0 * std::f32::consts::PI).cos()) * 0.04;
    1.0 - dip
}

/// Computes the inner polygon pixel size for `morph_loader` matching web/loading.css (`48->38, 40->30, 32->24`).
pub fn morph_loader_inner_size(size: f32) -> f32 {
    if size >= 44.0 {
        38.0
    } else if size >= 36.0 {
        30.0
    } else if size > 24.0 {
        24.0
    } else {
        (size * 0.80).round().max(12.0)
    }
}

fn badge_frame(size: f32, canvas_el: impl IntoElement, glyph: Option<(Icon, f32)>, fg: Hsla) -> impl IntoElement {
    let mut box_el = div()
        .relative()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(div().absolute().inset_0().child(canvas_el));
    if let Some((ic, ic_size)) = glyph {
        box_el = box_el.child(div().relative().child(icon(ic, ic_size, fg)));
    }
    box_el
}

type PaintFn = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

struct PacedAnimView {
    paint_fn: Rc<RefCell<PaintFn>>,
    _ticker: Task<()>,
}

impl Render for PacedAnimView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let shared = self.paint_fn.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                (shared.borrow())(bounds, window, cx);
            },
        )
        .size_full()
    }
}

struct PacedAnimSlotState {
    entity: Entity<PacedAnimView>,
    paint_fn: Rc<RefCell<PaintFn>>,
}

/// Hosts a self-ticking `PacedAnimView` entity so ambient animations repaint in isolation without dirtying `SeimeiApp`.
struct PacedAnimElement {
    id: ElementId,
    active_ms: u64,
    inactive_ms: u64,
    paint_fn: PaintFn,
}

impl IntoElement for PacedAnimElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for PacedAnimElement {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let active_ms = self.active_ms;
        let inactive_ms = self.inactive_ms;
        let paint_fn = self.paint_fn.clone();
        let entity = window.with_element_state(global_id.unwrap(), |state: Option<PacedAnimSlotState>, window| {
            if let Some(slot) = state {
                *slot.paint_fn.borrow_mut() = paint_fn;
                let entity = slot.entity.clone();
                (entity, slot)
            } else {
                let shared = Rc::new(RefCell::new(paint_fn));
                let shared_view = shared.clone();
                let entity = cx.new(|cx| {
                    let weak = cx.entity().downgrade();
                    let ticker = window.spawn(cx, async move |cx| {
                        let mut is_active = true;
                        loop {
                            let delay = if is_active { active_ms } else { inactive_ms };
                            cx.background_executor().timer(Duration::from_millis(delay)).await;
                            let next = cx
                                .update(|window, cx| {
                                    let active = window.is_window_active();
                                    let alive = weak.update(cx, |_, cx| cx.notify()).is_ok();
                                    (active, alive)
                                })
                                .ok();
                            match next {
                                Some((active, true)) => is_active = active,
                                _ => break,
                            }
                        }
                    });
                    PacedAnimView { paint_fn: shared_view, _ticker: ticker }
                });
                (entity.clone(), PacedAnimSlotState { entity, paint_fn: shared })
            }
        });
        let mut inner = div().size_full().child(entity).into_any_element();
        let layout_id = inner.request_layout(window, cx);
        (layout_id, inner)
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        inner: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        inner.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        inner: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        inner.paint(window, cx);
    }
}

fn paced_anim_canvas(
    id: impl Into<ElementId>,
    active_ms: u64,
    inactive_ms: u64,
    paint_fn: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> PacedAnimElement {
    PacedAnimElement { id: id.into(), active_ms, inactive_ms, paint_fn: Rc::new(paint_fn) }
}

/// Renders an M3E polygon badge with an optional centered icon and optional working breathing spin.
#[allow(clippy::too_many_arguments)]
pub fn shaped_badge(
    shape_name: &'static str,
    size: f32,
    bg: Hsla,
    fg: Hsla,
    glyph: Option<(Icon, f32)>,
    spinning: bool,
    phase_ms: u32,
    freeze_motion: bool,
) -> impl IntoElement {
    let poly = polygon_for(shape_name);
    let frozen = effective_reduced_motion(freeze_motion);
    let canvas_el: AnyElement = if spinning && !frozen {
        // 9s slow rotation on a small badge moves <0.7px/frame at 15fps; 4fps while unfocused avoids idle GPU burn.
        paced_anim_canvas(
            ElementId::Name(gpui::SharedString::from(format!("spin-{shape_name}-{phase_ms}-{}", size as u32))),
            66,
            250,
            move |bounds, window, _cx| {
                let elapsed_ms = anim_clock_ms().wrapping_add(u64::from(phase_ms));
                let frac = (elapsed_ms % 9000) as f32 / 9000.0;
                paint_polygon(window, bounds, poly, bg, frac * TAU, working_badge_scale(frac));
            },
        )
        .into_any_element()
    } else {
        canvas(
            move |_bounds, _window, _cx| (),
            move |bounds: Bounds<Pixels>, _, window, _cx| {
                paint_polygon(window, bounds, poly, bg, 0.0, 1.0);
            },
        )
        .size_full()
        .into_any_element()
    };
    badge_frame(size, canvas_el, glyph, fg)
}

thread_local! {
    static ARRIVE_ANIM_STARTS: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
}

/// Renders an M3E polygon badge that springs in from 0.4 to 1.0 scale over 570ms (`@keyframes arrive`).
#[allow(clippy::too_many_arguments)]
pub fn shaped_badge_arrive(
    key: impl Into<String>,
    shape_name: &'static str,
    size: f32,
    bg: Hsla,
    fg: Hsla,
    glyph: Option<(Icon, f32)>,
    freeze_motion: bool,
) -> impl IntoElement {
    let poly = polygon_for(shape_name);
    let key = key.into();
    let frozen = effective_reduced_motion(freeze_motion);
    let canvas_el = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let scale = if frozen {
                1.0
            } else {
                let now = anim_clock_ms();
                let started = ARRIVE_ANIM_STARTS.with(|m| {
                    let mut map = m.borrow_mut();
                    if let Some(&s) = map.get(key.as_str()) {
                        return s;
                    }
                    if map.len() >= 64 {
                        map.retain(|_, &mut s| now.saturating_sub(s) < 60_000);
                        if map.len() >= 64 {
                            map.clear();
                        }
                    }
                    map.insert(key.clone(), now);
                    now
                });
                let elapsed = now.saturating_sub(started);
                let t = (elapsed as f32 / 570.0).clamp(0.0, 1.0);
                if t < 1.0 {
                    window.request_animation_frame();
                }
                0.4 + 0.6 * spring_standard_eval(t)
            };
            paint_polygon(window, bounds, poly, bg, 0.0, scale);
        },
    )
    .size_full();
    badge_frame(size, canvas_el, glyph, fg)
}

/// Renders the M3 7-shape morphing loader (from web/loader.js) using GPU vector paths.
/// Under reduced motion, rests on `cookie-9` (index 1) matching web/loading.css.
pub fn morph_loader(size: f32, bg: Hsla, fg: Hsla, freeze_motion: bool) -> impl IntoElement {
    let inner = morph_loader_inner_size(size);
    let frozen = effective_reduced_motion(freeze_motion);
    let shape_canvas: AnyElement = if frozen {
        canvas(
            move |_bounds, _window, _cx| (),
            move |bounds: Bounds<Pixels>, _, window, _cx| {
                paint_polygon(window, bounds, &LOADER_SHAPES[1], fg, 0.0, 1.0);
            },
        )
        .size_full()
        .into_any_element()
    } else {
        paced_anim_canvas(
            ElementId::Name(gpui::SharedString::from(format!("morph-loader-{}", size as u32))),
            33,
            125,
            move |bounds, window, _cx| {
                let t_ms = anim_clock_ms();
                let cycle = (t_ms % 4900) as f32 / 4900.0;
                let stage = cycle * 7.0;
                let idx = (stage.floor() as usize) % 7;
                let next = (idx + 1) % 7;
                let local = spring_standard_eval(stage.fract());
                let angle = cycle * TAU * 2.0;
                let a = &LOADER_SHAPES[idx];
                let b = &LOADER_SHAPES[next];
                let mut pts = [(0.0_f32, 0.0_f32); 48];
                for i in 0..48 {
                    pts[i] = (a[i].0 + (b[i].0 - a[i].0) * local, a[i].1 + (b[i].1 - a[i].1) * local);
                }
                paint_polygon(window, bounds, &pts, fg, angle, 1.0);
            },
        )
        .into_any_element()
    };

    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(div().size(px(inner)).child(shape_canvas))
}

/// Renders the animated wavy progress bar from web/style.css (.tr.k-run .prog).
pub fn wavy_progress(
    fraction: Option<f32>,
    active_color: Hsla,
    track_color: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let frozen = effective_reduced_motion(freeze_motion);
    let paint_wave = move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        if w <= 2.0 || h <= 2.0 {
            return;
        }
        let ox: f32 = bounds.origin.x.into();
        let oy: f32 = bounds.origin.y.into();
        let cy = oy + h * 0.5;
        let now_ms = if frozen { 0 } else { anim_clock_ms() };
        let phase = if frozen { 0.0 } else { (now_ms % 1200) as f32 / 1200.0 };

        let (wave_start, wave_end) = match fraction {
            Some(f) if f > 0.0 => (0.0, (w * f.clamp(0.0, 1.0)).max(8.0)),
            _ => {
                let raw = if frozen { 0.25 } else { (now_ms % 1800) as f32 / 1800.0 };
                let ind = ease_in_out_cubic(raw);
                let seg = w * 0.36;
                let start = (ind * (w + seg) - seg).clamp(0.0, w);
                let end = (ind * (w + seg)).clamp(0.0, w);
                (start, end)
            }
        };

        // Split the flat track around the active wave with 4px gaps so the track never runs behind the wave.
        let left_end = (wave_start - 4.0).min(w);
        if left_end > 2.0 {
            paint_rounded_segment(window, ox, cy, ox + left_end, cy, 4.0, track_color);
        }
        let right_start = (wave_end + 4.0).max(0.0);
        if w - right_start > 2.0 {
            paint_rounded_segment(window, ox + right_start, cy, ox + w, cy, 4.0, track_color);
        }

        // Sine wave active segment (40px wavelength, 3.0px amplitude, 4.0px stroke).
        if wave_end - wave_start > 2.0 {
            let mut wb = PathBuilder::stroke(px(4.0));
            let steps = (((wave_end - wave_start) / 2.5).ceil() as usize).max(8);
            let mut first_pt = (ox + wave_start, cy);
            let mut last_pt = (ox + wave_end, cy);
            for i in 0..=steps {
                let x = wave_start + (wave_end - wave_start) * (i as f32 / steps as f32);
                let y = cy + ((x / 40.0 - phase) * TAU).sin() * 3.0;
                let p = point(px(ox + x), px(y));
                if i == 0 {
                    first_pt = (ox + x, y);
                    wb.move_to(p);
                } else {
                    last_pt = (ox + x, y);
                    wb.line_to(p);
                }
            }
            if let Ok(path) = wb.build() {
                window.paint_path(path, active_color);
            }
            paint_round_cap(window, first_pt.0, first_pt.1, 2.0, active_color);
            paint_round_cap(window, last_pt.0, last_pt.1, 2.0, active_color);
        }
    };
    let inner: AnyElement = if frozen {
        canvas(|_, _, _| (), move |bounds, _, window, cx| paint_wave(bounds, window, cx)).size_full().into_any_element()
    } else {
        paced_anim_canvas("wavy-progress", 33, 125, paint_wave).into_any_element()
    };
    div().h(px(10.0)).w_full().child(inner)
}

struct RingAnimState {
    from: f32,
    target: f32,
    started_ms: u64,
}

thread_local! {
    static RING_ANIM_STATES: RefCell<HashMap<String, RingAnimState>> = RefCell::new(HashMap::new());
    static QUOTA_BAR_STATES: RefCell<HashMap<String, RingAnimState>> = RefCell::new(HashMap::new());
    static CHEVRON_ANIM_STATES: RefCell<HashMap<String, RingAnimState>> = RefCell::new(HashMap::new());
}

/// Clears cached shape spring and arrival animation states when closing the window.
pub(crate) fn clear_caches() {
    ARRIVE_ANIM_STARTS.with(|m| m.borrow_mut().clear());
    RING_ANIM_STATES.with(|m| m.borrow_mut().clear());
    QUOTA_BAR_STATES.with(|m| m.borrow_mut().clear());
    CHEVRON_ANIM_STATES.with(|m| m.borrow_mut().clear());
}

fn step_spring_state(
    table: &'static std::thread::LocalKey<RefCell<HashMap<String, RingAnimState>>>,
    key: &str,
    target: f32,
    duration_ms: f32,
    eval: fn(f32) -> f32,
    frozen: bool,
) -> (f32, bool) {
    if frozen {
        return (target, false);
    }
    let now = anim_clock_ms();
    let mut animating = false;
    let current = table.with(|m| {
        let mut map = m.borrow_mut();
        let entry = if let Some(e) = map.get_mut(key) {
            e
        } else {
            if map.len() >= 256 {
                map.retain(|_, v| now.saturating_sub(v.started_ms) < 60_000);
                if map.len() >= 256 {
                    map.clear();
                }
            }
            map.entry(key.to_string()).or_insert(RingAnimState { from: target, target, started_ms: now })
        };
        let elapsed = now.saturating_sub(entry.started_ms);
        let t = (elapsed as f32 / duration_ms).clamp(0.0, 1.0);
        let cur = entry.from + (entry.target - entry.from) * eval(t);
        if (entry.target - target).abs() > 0.002 {
            entry.from = cur;
            entry.target = target;
            entry.started_ms = now;
            animating = true;
            cur
        } else if t < 1.0 && (entry.target - entry.from).abs() > 0.002 {
            animating = true;
            cur
        } else {
            entry.from = target;
            target
        }
    });
    (current, animating)
}

/// M3 Expressive segmented quota bar that smoothly springs its fill width over 410ms (`#usage .ubar .ufill`).
pub fn usage_quota_bar(
    key: impl Into<String>,
    fraction: f32,
    active_color: Hsla,
    track_color: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let key = key.into();
    let target = fraction.clamp(0.0, 1.0);
    let frozen = effective_reduced_motion(freeze_motion);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if w <= 2.0 || h <= 2.0 {
                return;
            }
            let (raw_frac, animating) =
                step_spring_state(&QUOTA_BAR_STATES, &key, target, 410.0, spring_standard_eval, frozen);
            if animating {
                window.request_animation_frame();
            }
            let frac = raw_frac.clamp(0.0, 1.0);
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let cy = oy + h * 0.5;
            let r = h * 0.5;

            let pct = frac * 100.0;
            let fill_w = if pct > 0.05 { (w * frac).max(h).min(w) } else { 0.0 };
            if fill_w > 0.0 {
                paint_rounded_segment(window, ox + r, cy, ox + (fill_w - r).max(r), cy, h, active_color);
            }
            if pct < 99.5 {
                let track_start = if fill_w > 0.0 { (fill_w + 4.0).min(w) } else { 0.0 };
                if w - track_start >= h {
                    paint_rounded_segment(window, ox + track_start + r, cy, ox + w - r, cy, h, track_color);
                }
                if pct < 98.5 && w - track_start >= 10.0 {
                    paint_round_cap(window, ox + w - 5.0, cy, 2.0, active_color);
                }
            }
        },
    )
    .h(px(10.0))
    .w_full()
}

/// Rotating M3E chevron (`M6 9l6 6 6-6`) that springs between 0 and 180 degrees over 370ms.
pub fn animated_chevron(
    key: impl Into<String>,
    open: bool,
    size: f32,
    color: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let key = key.into();
    let target = if open { 1.0 } else { 0.0 };
    let frozen = effective_reduced_motion(freeze_motion);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let (raw, animating) =
                step_spring_state(&CHEVRON_ANIM_STATES, &key, target, 370.0, spring_fast_eval, frozen);
            if animating {
                window.request_animation_frame();
            }
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            let cx = ox + w * 0.5;
            let cy = oy + h * 0.5;
            let scale = w.min(h) / 24.0;
            let stroke = (2.0 * scale).max(1.25);
            let angle = raw * std::f32::consts::PI;
            let (sin_a, cos_a) = angle.sin_cos();

            let xform = |vx: f32, vy: f32| -> (f32, f32) {
                let lx = (vx - 12.0) * scale;
                let ly = (vy - 12.0) * scale;
                (cx + lx * cos_a - ly * sin_a, cy + lx * sin_a + ly * cos_a)
            };
            let p0 = xform(6.0, 9.0);
            let p1 = xform(12.0, 15.0);
            let p2 = xform(18.0, 9.0);

            let mut pb = PathBuilder::stroke(px(stroke));
            pb.move_to(point(px(p0.0), px(p0.1)));
            pb.line_to(point(px(p1.0), px(p1.1)));
            pb.line_to(point(px(p2.0), px(p2.1)));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
            let cap_r = stroke * 0.5;
            paint_round_cap(window, p0.0, p0.1, cap_r, color);
            paint_round_cap(window, p1.0, p1.1, cap_r, color);
            paint_round_cap(window, p2.0, p2.1, cap_r, color);
        },
    )
    .size(px(size))
    .flex_none()
}

/// Three staggered pulsing dots (`.field .live .wait i`) for live dictation waiting states.
pub fn pulsing_dots(color: Hsla, freeze_motion: bool) -> impl IntoElement {
    let frozen = effective_reduced_motion(freeze_motion);
    let paint_dots = move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
        let ox: f32 = bounds.origin.x.into();
        let oy: f32 = bounds.origin.y.into();
        let h: f32 = bounds.size.height.into();
        let cy = oy + h * 0.5;
        let now = anim_clock_ms();
        for i in 0..3_u64 {
            let alpha = if frozen {
                0.8
            } else {
                let frac = (now.wrapping_add(1200 - i * 200) % 1200) as f32 / 1200.0;
                pulse_opacity(frac)
            };
            paint_round_cap(window, ox + 2.5 + (i as f32) * 9.0, cy, 2.5, color.with_alpha(alpha));
        }
    };
    let inner: AnyElement = if frozen {
        canvas(|_, _, _| (), move |bounds, _, window, cx| paint_dots(bounds, window, cx)).size_full().into_any_element()
    } else {
        paced_anim_canvas("pulsing-dots", 50, 200, paint_dots).into_any_element()
    };
    div().w(px(23.0)).h(px(10.0)).flex_none().child(inner)
}

/// Circular progress ring that smoothly interpolates fill changes over 570ms M3E spring (unless reduced motion).
pub fn circular_ring_animated(
    key: impl Into<String>,
    size: f32,
    stroke: f32,
    fraction: f32,
    track: Hsla,
    fill: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let key = key.into();
    let target = fraction.clamp(0.0, 1.0);
    let frozen = effective_reduced_motion(freeze_motion);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let (raw_frac, animating) =
                step_spring_state(&RING_ANIM_STATES, &key, target, 570.0, spring_standard_eval, frozen);
            if animating {
                window.request_animation_frame();
            }
            paint_ring_bounds(window, bounds, stroke, raw_frac.clamp(0.0, 1.0), track, fill);
        },
    )
    .size(px(size))
    .flex_none()
}

fn paint_ring_bounds(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    stroke: f32,
    fraction: f32,
    track: Hsla,
    fill: Hsla,
) {
    let cx: f32 = bounds.origin.x.into();
    let cy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let mid_x = cx + w * 0.5;
    let mid_y = cy + h * 0.5;
    let r = (w.min(h) * 0.5 - stroke * 0.65).max(2.0);

    paint_arc(window, mid_x, mid_y, r, stroke, 0.0, TAU, track, false);
    let clamped = fraction.clamp(0.0, 1.0);
    if clamped > 0.005 {
        let start = -std::f32::consts::FRAC_PI_2;
        paint_arc(window, mid_x, mid_y, r, stroke, start, start + clamped * TAU, fill, clamped < 0.995);
    }
}

fn paint_rounded_segment(window: &mut gpui::Window, x0: f32, y0: f32, x1: f32, y1: f32, stroke: f32, color: Hsla) {
    let mut pb = PathBuilder::stroke(px(stroke));
    pb.move_to(point(px(x0), px(y0)));
    pb.line_to(point(px(x1), px(y1)));
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
    paint_round_cap(window, x0, y0, stroke * 0.5, color);
    paint_round_cap(window, x1, y1, stroke * 0.5, color);
}

const CAP_UNIT: [(f32, f32); 12] = [
    (1.0, 0.0),
    (0.866_025_4, 0.5),
    (0.5, 0.866_025_4),
    (0.0, 1.0),
    (-0.5, 0.866_025_4),
    (-0.866_025_4, 0.5),
    (-1.0, 0.0),
    (-0.866_025_4, -0.5),
    (-0.5, -0.866_025_4),
    (0.0, -1.0),
    (0.5, -0.866_025_4),
    (0.866_025_4, -0.5),
];

fn paint_round_cap(window: &mut gpui::Window, cx: f32, cy: f32, r: f32, color: Hsla) {
    if r <= 0.25 {
        return;
    }
    let mut pb = PathBuilder::fill();
    for (i, &(ux, uy)) in CAP_UNIT.iter().enumerate() {
        let p = point(px(cx + r * ux), px(cy + r * uy));
        if i == 0 {
            pb.move_to(p);
        } else {
            pb.line_to(p);
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_arc(
    window: &mut gpui::Window,
    cx: f32,
    cy: f32,
    r: f32,
    stroke: f32,
    start: f32,
    end: f32,
    color: Hsla,
    round_caps: bool,
) {
    let steps = (((end - start).abs() / TAU) * 40.0).ceil().clamp(4.0, 40.0) as usize;
    let mut pb = PathBuilder::stroke(px(stroke));
    for i in 0..=steps {
        let a = start + (end - start) * (i as f32 / steps as f32);
        let (sin_a, cos_a) = a.sin_cos();
        let p = point(px(cx + r * cos_a), px(cy + r * sin_a));
        if i == 0 {
            pb.move_to(p);
        } else {
            pb.line_to(p);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
    if round_caps {
        let cap_r = stroke * 0.5;
        let (ss, sc) = start.sin_cos();
        let (es, ec) = end.sin_cos();
        paint_round_cap(window, cx + r * sc, cy + r * ss, cap_r, color);
        paint_round_cap(window, cx + r * ec, cy + r * es, cap_r, color);
    }
}

fn paint_polygon(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    pts: &[(f32, f32)],
    color: Hsla,
    angle: f32,
    scale: f32,
) {
    if pts.is_empty() {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let mut pb = PathBuilder::fill();
    if angle == 0.0 && scale == 1.0 {
        let sx = w * 0.01;
        let sy = h * 0.01;
        for (i, &(nx, ny)) in pts.iter().enumerate() {
            let p = point(px(ox + nx * sx), px(oy + ny * sy));
            if i == 0 {
                pb.move_to(p);
            } else {
                pb.line_to(p);
            }
        }
    } else {
        let cx = ox + w * 0.5;
        let cy = oy + h * 0.5;
        let (sin_a, cos_a) = angle.sin_cos();
        let sw = w * scale;
        let sh = h * scale;
        for (i, &(nx, ny)) in pts.iter().enumerate() {
            let lx = (nx * 0.01 - 0.5) * sw;
            let ly = (ny * 0.01 - 0.5) * sh;
            let p = point(px(lx * cos_a - ly * sin_a + cx), px(lx * sin_a + ly * cos_a + cy));
            if i == 0 {
                pb.move_to(p);
            } else {
                pb.line_to(p);
            }
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn anim_clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// 7 48-vertex M3 loader shapes verbatim from web/loader.js.
const LOADER_SHAPES: [[(f32, f32); 48]; 7] = [
    [
        (50.0, 17.0),
        (55.1, 11.0),
        (62.6, 2.8),
        (68.2, 6.1),
        (68.6, 17.7),
        (70.3, 23.6),
        (79.3, 20.7),
        (89.4, 19.7),
        (89.6, 27.1),
        (82.8, 36.4),
        (83.0, 41.2),
        (93.3, 44.3),
        (100.0, 50.0),
        (93.3, 55.7),
        (83.0, 58.8),
        (82.8, 63.6),
        (89.6, 72.9),
        (89.4, 80.3),
        (79.3, 79.3),
        (70.3, 76.4),
        (68.6, 82.3),
        (68.2, 93.9),
        (62.6, 97.2),
        (55.1, 89.0),
        (50.0, 83.0),
        (44.9, 89.0),
        (37.4, 97.2),
        (31.8, 93.9),
        (31.4, 82.3),
        (29.7, 76.4),
        (20.7, 79.3),
        (10.6, 80.3),
        (10.4, 72.9),
        (17.2, 63.6),
        (17.0, 58.8),
        (6.7, 55.7),
        (0.0, 50.0),
        (6.7, 44.3),
        (17.0, 41.2),
        (17.2, 36.4),
        (10.4, 27.1),
        (10.6, 19.7),
        (20.7, 20.7),
        (29.7, 23.6),
        (31.4, 17.7),
        (31.8, 6.1),
        (37.4, 2.8),
        (44.9, 11.0),
    ],
    [
        (50.0, 5.5),
        (56.5, 0.8),
        (62.5, 3.3),
        (66.2, 10.8),
        (69.5, 16.2),
        (75.8, 16.4),
        (84.2, 15.8),
        (89.3, 19.8),
        (88.5, 27.7),
        (86.4, 34.9),
        (89.2, 39.5),
        (96.2, 43.9),
        (100.0, 50.0),
        (96.2, 56.1),
        (89.2, 60.5),
        (86.4, 65.1),
        (88.5, 72.2),
        (89.3, 80.2),
        (84.2, 84.2),
        (75.8, 83.6),
        (69.5, 83.8),
        (66.2, 89.2),
        (62.5, 96.7),
        (56.5, 99.2),
        (50.0, 94.5),
        (44.9, 89.1),
        (39.5, 89.2),
        (32.2, 93.1),
        (25.0, 93.3),
        (21.6, 87.0),
        (21.3, 78.7),
        (18.7, 74.0),
        (11.5, 72.2),
        (4.2, 69.0),
        (3.3, 62.5),
        (8.0, 55.5),
        (11.0, 50.0),
        (8.0, 44.5),
        (3.3, 37.5),
        (4.2, 31.0),
        (11.5, 27.7),
        (18.7, 26.0),
        (21.3, 21.3),
        (21.6, 13.0),
        (25.0, 6.7),
        (32.2, 6.9),
        (39.5, 10.8),
        (44.9, 10.9),
    ],
    [
        (50.0, 0.0),
        (56.2, 3.0),
        (61.8, 5.9),
        (67.0, 8.9),
        (72.0, 11.9),
        (76.7, 15.2),
        (81.2, 18.8),
        (85.6, 22.7),
        (90.1, 26.9),
        (94.7, 31.5),
        (97.2, 37.4),
        (96.2, 43.9),
        (95.1, 50.0),
        (93.9, 55.8),
        (92.3, 61.3),
        (90.5, 66.8),
        (88.4, 72.2),
        (86.0, 77.6),
        (83.2, 83.2),
        (80.1, 89.2),
        (73.9, 91.4),
        (67.6, 92.5),
        (61.6, 93.2),
        (55.7, 93.6),
        (50.0, 93.8),
        (44.3, 93.6),
        (38.4, 93.2),
        (32.4, 92.5),
        (26.1, 91.4),
        (19.9, 89.2),
        (16.8, 83.2),
        (14.0, 77.6),
        (11.6, 72.2),
        (9.5, 66.8),
        (7.7, 61.3),
        (6.1, 55.8),
        (4.9, 50.0),
        (3.8, 43.9),
        (2.8, 37.4),
        (5.3, 31.5),
        (9.9, 26.9),
        (14.4, 22.7),
        (18.8, 18.8),
        (23.3, 15.2),
        (28.0, 11.9),
        (33.0, 8.9),
        (38.2, 5.9),
        (43.8, 3.0),
    ],
    [
        (50.0, 19.0),
        (54.1, 19.0),
        (58.3, 19.0),
        (62.8, 19.1),
        (67.7, 19.4),
        (73.1, 19.8),
        (79.2, 20.8),
        (85.6, 22.7),
        (91.6, 26.0),
        (96.3, 30.8),
        (99.0, 36.9),
        (99.9, 43.4),
        (100.0, 50.0),
        (99.9, 56.6),
        (99.0, 63.1),
        (96.3, 69.2),
        (91.6, 74.0),
        (85.6, 77.3),
        (79.2, 79.2),
        (73.1, 80.2),
        (67.7, 80.6),
        (62.8, 80.9),
        (58.3, 81.0),
        (54.1, 81.0),
        (50.0, 81.0),
        (45.9, 81.0),
        (41.7, 81.0),
        (37.2, 80.9),
        (32.3, 80.6),
        (26.9, 80.2),
        (20.8, 79.2),
        (14.4, 77.3),
        (8.4, 74.0),
        (3.7, 69.2),
        (1.0, 63.1),
        (0.1, 56.6),
        (0.0, 50.0),
        (0.1, 43.4),
        (1.0, 36.9),
        (3.7, 30.8),
        (8.4, 26.0),
        (14.4, 22.7),
        (20.8, 20.8),
        (26.9, 19.8),
        (32.3, 19.4),
        (37.2, 19.1),
        (41.7, 19.0),
        (45.9, 19.0),
    ],
    [
        (50.0, 0.0),
        (56.3, 1.9),
        (61.8, 6.1),
        (66.8, 9.3),
        (72.8, 10.6),
        (79.5, 11.5),
        (85.4, 14.6),
        (88.5, 20.5),
        (89.4, 27.3),
        (90.7, 33.2),
        (93.9, 38.2),
        (98.1, 43.7),
        (100.0, 50.0),
        (98.1, 56.3),
        (93.9, 61.8),
        (90.7, 66.8),
        (89.4, 72.7),
        (88.5, 79.5),
        (85.4, 85.4),
        (79.5, 88.5),
        (72.8, 89.4),
        (66.8, 90.7),
        (61.8, 93.9),
        (56.3, 98.1),
        (50.0, 100.0),
        (43.7, 98.1),
        (38.2, 93.9),
        (33.2, 90.7),
        (27.3, 89.4),
        (20.5, 88.5),
        (14.6, 85.4),
        (11.5, 79.5),
        (10.6, 72.8),
        (9.3, 66.8),
        (6.1, 61.8),
        (1.9, 56.3),
        (0.0, 50.0),
        (1.9, 43.7),
        (6.1, 38.2),
        (9.3, 33.2),
        (10.6, 27.2),
        (11.5, 20.5),
        (14.6, 14.6),
        (20.5, 11.5),
        (27.2, 10.6),
        (33.2, 9.3),
        (38.2, 6.1),
        (43.7, 1.9),
    ],
    [
        (50.0, 0.0),
        (56.4, 1.3),
        (62.1, 4.8),
        (66.6, 9.8),
        (70.1, 15.1),
        (73.1, 20.0),
        (76.2, 23.8),
        (80.0, 26.9),
        (84.9, 29.9),
        (90.2, 33.4),
        (95.2, 37.9),
        (98.7, 43.6),
        (100.0, 50.0),
        (98.7, 56.4),
        (95.2, 62.1),
        (90.2, 66.6),
        (84.9, 70.1),
        (80.0, 73.1),
        (76.2, 76.2),
        (73.1, 80.0),
        (70.1, 84.9),
        (66.6, 90.2),
        (62.1, 95.2),
        (56.4, 98.7),
        (50.0, 100.0),
        (43.6, 98.7),
        (37.9, 95.2),
        (33.4, 90.2),
        (29.9, 84.9),
        (26.9, 80.0),
        (23.8, 76.2),
        (20.0, 73.1),
        (15.1, 70.1),
        (9.8, 66.6),
        (4.8, 62.1),
        (1.3, 56.4),
        (0.0, 50.0),
        (1.3, 43.6),
        (4.8, 37.9),
        (9.8, 33.4),
        (15.1, 29.9),
        (20.0, 26.9),
        (23.8, 23.8),
        (26.9, 20.0),
        (29.9, 15.1),
        (33.4, 9.8),
        (37.9, 4.8),
        (43.6, 1.3),
    ],
    [
        (50.0, 11.0),
        (55.1, 11.2),
        (60.2, 11.8),
        (65.4, 12.9),
        (70.5, 14.4),
        (75.7, 16.5),
        (80.8, 19.2),
        (85.6, 22.6),
        (90.2, 26.8),
        (94.2, 31.7),
        (97.3, 37.3),
        (99.3, 43.5),
        (100.0, 50.0),
        (99.3, 56.5),
        (97.3, 62.7),
        (94.2, 68.3),
        (90.2, 73.2),
        (85.6, 77.4),
        (80.8, 80.8),
        (75.7, 83.5),
        (70.5, 85.6),
        (65.4, 87.1),
        (60.2, 88.2),
        (55.1, 88.8),
        (50.0, 89.0),
        (44.9, 88.8),
        (39.8, 88.2),
        (34.6, 87.1),
        (29.5, 85.6),
        (24.3, 83.5),
        (19.2, 80.8),
        (14.4, 77.4),
        (9.8, 73.2),
        (5.8, 68.3),
        (2.7, 62.7),
        (0.7, 56.5),
        (0.0, 50.0),
        (0.7, 43.5),
        (2.7, 37.3),
        (5.8, 31.7),
        (9.8, 26.8),
        (14.4, 22.6),
        (19.2, 19.2),
        (24.3, 16.5),
        (29.5, 14.4),
        (34.6, 12.9),
        (39.8, 11.8),
        (44.9, 11.2),
    ],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_badge_scale_dips_four_times_per_turn() {
        for peak in [0.0, 0.25, 0.5, 0.75] {
            assert!((working_badge_scale(peak) - 1.0).abs() < 1e-5, "peak at {peak}");
        }
        for dip in [0.125, 0.375, 0.625, 0.875] {
            assert!((working_badge_scale(dip) - 0.92).abs() < 1e-5, "dip at {dip}");
        }
    }

    #[test]
    fn morph_loader_inner_sizes_match_web_breakpoints() {
        assert_eq!(morph_loader_inner_size(48.0), 38.0);
        assert_eq!(morph_loader_inner_size(40.0), 30.0);
        assert_eq!(morph_loader_inner_size(32.0), 24.0);
        assert_eq!(morph_loader_inner_size(24.0), 19.0);
        assert_eq!(morph_loader_inner_size(22.0), 18.0);
    }
}
