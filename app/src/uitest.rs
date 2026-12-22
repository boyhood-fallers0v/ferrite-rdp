//! Drives the interface in tests without a window: frames, painted texts, widget rects.

use egui::{Event, PointerButton, Pos2, RawInput, Rect, Shape, TextureId, Vec2};

/// One frame of a window of `size`, fed with `events`. Returns what was painted.
pub fn frame<A: eframe::App>(
    ctx: &egui::Context,
    app: &mut A,
    size: Vec2,
    events: Vec<Event>,
) -> Vec<Shape> {
    frame_raw(
        ctx,
        app,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
    )
}

/// One frame fed with the whole `input`: the keys held, the state of the window, the events.
pub fn frame_raw<A: eframe::App>(ctx: &egui::Context, app: &mut A, input: RawInput) -> Vec<Shape> {
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx(), &mut frame);
        app.ui(ui, &mut frame);
    });
    // No backend uploads the textures here.
    output.textures_delta.clear();
    output
        .shapes
        .into_iter()
        .map(|clipped| clipped.shape)
        .collect()
}

/// The pictures of the frame with the texture each one shows.
pub fn pictures(shapes: &[Shape]) -> Vec<(Rect, TextureId)> {
    fn walk(shape: &Shape, found: &mut Vec<(Rect, TextureId)>) {
        match shape {
            Shape::Rect(rect) => {
                if let Some(brush) = &rect.brush {
                    found.push((rect.rect, brush.fill_texture_id));
                }
            }
            Shape::Mesh(mesh) => {
                let rect = mesh.vertices.iter().fold(Rect::NOTHING, |rect, vertex| {
                    rect.union(Rect::from_min_size(vertex.pos, Vec2::ZERO))
                });
                if rect.is_positive() {
                    found.push((rect, mesh.texture_id));
                }
            }
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    shapes.iter().for_each(|shape| walk(shape, &mut found));
    found
}

/// Every text painted in a frame, and where.
pub fn texts(shapes: &[Shape]) -> Vec<(String, Rect)> {
    fn walk(shape: &Shape, found: &mut Vec<(String, Rect)>) {
        match shape {
            Shape::Text(text) => found.push((
                text.galley.job.text.clone(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    shapes.iter().for_each(|shape| walk(shape, &mut found));
    found
}

/// Where the text `needle` was painted.
pub fn text_rect(texts: &[(String, Rect)], needle: &str) -> Option<Rect> {
    texts
        .iter()
        .find(|(text, _)| text == needle)
        .map(|(_, rect)| *rect)
}

/// Answers to a click and is not dragged: a card, a button, a color swatch.
pub fn is_click_target(widget: &egui::WidgetRect) -> bool {
    widget.sense.senses_click() && !widget.sense.senses_drag()
}

/// Rects of the widgets of the painted frame that `pick`, top row first.
pub fn widget_rects(ctx: &egui::Context, pick: impl Fn(&egui::WidgetRect) -> bool) -> Vec<Rect> {
    // egui swaps the passes when a pass ends: the painted one is the previous pass.
    let mut rects: Vec<Rect> = ctx.viewport(|viewport| {
        viewport
            .prev_pass
            .widgets
            .layers()
            .flat_map(|(_, widgets)| widgets)
            .filter(|widget| pick(widget))
            .map(|widget| widget.rect)
            .collect()
    });
    rects.sort_by(|left, right| {
        left.top()
            .total_cmp(&right.top())
            .then(left.left().total_cmp(&right.left()))
    });
    rects
}

/// Whether a shape filled with `color` covers `pos`.
pub fn fill_at(shapes: &[Shape], pos: Pos2, color: egui::Color32) -> bool {
    fn walk(shape: &Shape, pos: Pos2, color: egui::Color32, found: &mut bool) {
        match shape {
            Shape::Rect(rect) => *found |= rect.fill == color && rect.rect.contains(pos),
            Shape::Vec(shapes) => shapes
                .iter()
                .for_each(|shape| walk(shape, pos, color, found)),
            _ => {}
        }
    }
    let mut found = false;
    shapes
        .iter()
        .for_each(|shape| walk(shape, pos, color, &mut found));
    found
}

fn button_event(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Default::default(),
    }
}

/// Moves the pointer onto `pos`, presses `button` and lets go, one frame each.
/// The move needs its own frame: egui matches a press against the widgets of the previous
/// frame, so a press in the frame the pointer arrives hits what was there before.
pub fn click_with<A: eframe::App>(
    ctx: &egui::Context,
    app: &mut A,
    size: Vec2,
    pos: Pos2,
    button: PointerButton,
) {
    frame(ctx, app, size, vec![Event::PointerMoved(pos)]);
    frame(ctx, app, size, vec![button_event(pos, button, true)]);
    frame(ctx, app, size, vec![button_event(pos, button, false)]);
}

/// Clicks `pos` with the left button.
pub fn click<A: eframe::App>(ctx: &egui::Context, app: &mut A, size: Vec2, pos: Pos2) {
    click_with(ctx, app, size, pos, PointerButton::Primary);
}

/// Moves the pointer to `pos`, lets egui's tooltip delay pass and says whether `text` appeared.
pub fn wait_for_tooltip<A: eframe::App>(
    ctx: &egui::Context,
    app: &mut A,
    size: Vec2,
    pos: Pos2,
    text: &str,
) -> bool {
    frame(ctx, app, size, vec![Event::PointerMoved(pos)]);
    let mut time = ctx.input(|input| input.time);
    for _ in 0..20 {
        time += 0.1;
        let shapes = frame_raw(
            ctx,
            app,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                ..Default::default()
            },
        );
        if texts(&shapes).iter().any(|(label, _)| label == text) {
            return true;
        }
    }
    false
}

/// Moves onto `from`, presses, moves to `to`, lets go.
pub fn drag<A: eframe::App>(ctx: &egui::Context, app: &mut A, size: Vec2, from: Pos2, to: Pos2) {
    frame(ctx, app, size, vec![Event::PointerMoved(from)]);
    frame(
        ctx,
        app,
        size,
        vec![button_event(from, PointerButton::Primary, true)],
    );
    frame(ctx, app, size, vec![Event::PointerMoved(to)]);
    frame(
        ctx,
        app,
        size,
        vec![button_event(to, PointerButton::Primary, false)],
    );
}
