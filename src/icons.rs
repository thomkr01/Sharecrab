//! Icons beside text, centred on it. Icon and emoji fonts place their pictures at all kinds of
//! heights, so the picture itself (what's actually drawn) is measured and put on the middle of
//! the text's capital letters.

use eframe::egui::{self, Align2, Button, Color32, FontId, Pos2, Rect, Response, TextStyle, Ui};

/// "🎥  Screen recording" → the icon and the text.
pub fn split(label: &str) -> (&str, &str) {
    match label.split_once(' ') {
        Some((i, t)) => (i, t.trim_start()),
        None => (label, ""),
    }
}

/// How far the middle of capital letters is below the middle of their row.
pub fn cap_offset(p: &egui::Painter, font: &FontId) -> f32 {
    let g = p.layout_no_wrap("H".into(), font.clone(), Color32::WHITE);
    g.mesh_bounds.center().y - g.rect.center().y
}

/// Draw an icon so that what's visible of it is centred on `at`.
pub fn draw(p: &egui::Painter, at: Pos2, icon: &str, font: FontId, color: Color32) {
    // Windows' own icons (Segoe MDL2: the mouse pointer, the grid...) live in the icon font
    // only; text fonts would show an empty box for them.
    let font = if icon.chars().next().is_some_and(|c| ('\u{E000}'..='\u{F8FF}').contains(&c)) {
        FontId::new(font.size, egui::FontFamily::Name(crate::ui::ICONS.into()))
    } else {
        font
    };
    let g = p.layout_no_wrap(icon.into(), font, color);
    if g.mesh_bounds.is_finite() {
        p.galley(at - g.mesh_bounds.center().to_vec2(), g, color);
    }
}

/// The text of a row with its icon: the icon centred at `x`, the text from `text_x`, both on `y`.
pub fn line(p: &egui::Painter, x: f32, text_x: f32, y: f32, icon: (&str, FontId, Color32), text: (&str, FontId, Color32)) -> Rect {
    let r = p.text(Pos2::new(text_x, y), Align2::LEFT_CENTER, text.0, text.1.clone(), text.2);
    draw(p, Pos2::new(x, y + cap_offset(p, &text.1)), icon.0, icon.1, icon.2);
    r
}

/// Room kept for an icon beside text of this font, and the spaces that keep it.
fn room(ui: &Ui, font: &FontId) -> (f32, String) {
    let cell = font.size * 1.25;
    let space = ui.painter().layout_no_wrap("          ".into(), font.clone(), Color32::WHITE).size().x / 10.0;
    (cell, " ".repeat(((cell + font.size * 0.45) / space.max(0.5)).ceil() as usize))
}

/// A button-like widget made by `make` from its text, with the icon in front.
fn place(ui: &mut Ui, label: &str, style: TextStyle, pad: f32, color: Option<Color32>, make: impl FnOnce(&mut Ui, String) -> Response) -> Response {
    let font = style.resolve(ui.style());
    let (icon, text) = split(label);
    let (cell, space) = room(ui, &font);
    let only = text.is_empty();
    let resp = make(ui, if only { " ".repeat(4) } else { format!("{space}{text}") });
    if ui.is_rect_visible(resp.rect) {
        let color = color.or(ui.visuals().override_text_color).unwrap_or_else(|| ui.style().interact(&resp).text_color());
        let color = if resp.enabled() { color } else { color.gamma_multiply(0.45) };
        let p = ui.painter();
        // On the first row when the text has several.
        let row = p.layout_no_wrap("H".into(), font.clone(), color).size().y;
        let y = if resp.rect.height() < row * 1.9 { resp.rect.center().y } else { resp.rect.top() + row / 2.0 };
        let at = if only { resp.rect.center() } else { Pos2::new(resp.rect.left() + pad + cell / 2.0, y + cap_offset(p, &font)) };
        draw(p, at, icon, font, color);
    }
    resp
}

pub fn button(ui: &mut Ui, label: &str) -> Response {
    enabled(ui, true, label)
}

pub fn enabled(ui: &mut Ui, on: bool, label: &str) -> Response {
    let pad = ui.spacing().button_padding.x;
    place(ui, label, TextStyle::Button, pad, None, |ui, t| ui.add_enabled(on, Button::new(t)))
}

pub fn small_button(ui: &mut Ui, label: &str) -> Response {
    let pad = ui.spacing().button_padding.x;
    place(ui, label, TextStyle::Button, pad, None, |ui, t| ui.add(Button::new(t).small()))
}

pub fn strong_button(ui: &mut Ui, label: &str, fill: Color32) -> Response {
    let pad = ui.spacing().button_padding.x;
    place(ui, label, TextStyle::Button, pad, None, |ui, t| ui.add(Button::new(egui::RichText::new(t).strong()).fill(fill)))
}

pub fn selectable(ui: &mut Ui, on: bool, label: &str) -> Response {
    let pad = ui.spacing().button_padding.x;
    place(ui, label, TextStyle::Button, pad, None, |ui, t| ui.add(Button::selectable(on, t)))
}

pub fn menu_button(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) -> Response {
    let pad = ui.spacing().button_padding.x;
    place(ui, label, TextStyle::Button, pad, None, |ui, t| ui.menu_button(t, add).response)
}

pub fn label(ui: &mut Ui, text: &str, color: Option<Color32>) -> Response {
    place(ui, text, TextStyle::Body, 0.0, color, |ui, t| {
        let t = egui::RichText::new(t);
        ui.label(match color {
            Some(c) => t.color(c),
            None => t,
        })
    })
}

pub fn link(ui: &mut Ui, text: &str) -> Response {
    let c = ui.visuals().hyperlink_color;
    place(ui, text, TextStyle::Body, 0.0, Some(c), |ui, t| ui.add(egui::Link::new(t)))
}

/// A web link. (egui's own hyperlinks need a part of eframe that isn't built in, and do nothing
/// without it, so it's opened here.)
pub fn hyperlink(ui: &mut Ui, text: &str, url: &str) -> Response {
    let r = link(ui, text);
    if r.clicked() {
        crate::tasks::open_url(url);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A click on a link is noticed, icon and text alike.
    #[test]
    fn links_notice_clicks() {
        let ctx = egui::Context::default();
        let mut place = Rect::NOTHING;
        for x in [4.0f32, 40.0] {
            let mut clicked = false;
            let frame = |events: Vec<egui::Event>, place: &mut Rect, clicked: &mut bool| {
                let mut out = ctx.run_ui(egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() }, |ui| {
                    let r = link(ui, "\u{1F310} example.com");
                    *place = r.rect;
                    *clicked |= r.clicked();
                });
                out.textures_delta.clear();
            };
            frame(vec![], &mut place, &mut clicked);
            let at = Pos2::new(place.left() + x, place.center().y);
            let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(at)], &mut place, &mut clicked);
            frame(vec![press(true)], &mut place, &mut clicked);
            frame(vec![press(false)], &mut place, &mut clicked);
            assert!(clicked, "a click {x} pixels into the link wasn't noticed");
        }
    }

    /// With the real fonts: whatever the icon, its drawn middle is the capitals' middle.
    #[test]
    fn icons_sit_in_the_middle_of_the_text() {
        let ctx = egui::Context::default();
        crate::ui::apply_fonts(&ctx);
        let mut seen = 0;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let p = ui.painter();
                for icon in ["\u{E8FD}", "\u{E722}", "\u{E945}", "\u{E80F}", "🎥", "📋", "⏹", "⚠", "✔"] {
                    for size in [14.0, 16.0, 20.0] {
                        let font = FontId::new(size, egui::FontFamily::Name(crate::ui::ICONS.into()));
                        let g = p.layout_no_wrap(icon.into(), font.clone(), Color32::WHITE);
                        if !g.mesh_bounds.is_finite() || g.mesh_bounds.height() < 2.0 {
                            continue;
                        }
                        let at = Pos2::new(100.0, 100.0);
                        let drawn = g.mesh_bounds.translate((at - g.mesh_bounds.center().to_vec2()).to_vec2());
                        assert!((drawn.center() - at).length() < 0.01, "{icon}");
                        draw(p, at, icon, font, Color32::WHITE);
                        seen += 1;
                    }
                }
            });
            out.textures_delta.clear();
        }
        assert!(seen > 10, "fonts not loaded");
        assert_eq!(split("🎥  Screen recording"), ("🎥", "Screen recording"));
        assert_eq!(split("✖"), ("✖", ""));
    }
}

