//! Canvas painting and inline text editor helpers for [`super::edit_overlay`]:
//! word-wrapped WYSIWYG text preview, auto-focused inline `TextEdit`, and
//! UV-rotated image mesh rendering.

use eframe::egui::epaint::{Mesh, Vertex};
use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Color32, FontId, Pos2, Rect, TextFormat};
use rpg_model::{EditableTextBlock, TextAlign, TextFontFamily};

/// Render an auto-focused inline multiline editor over a selected native/new text block.
pub(super) fn show_inline_text_editor(
    ui: &mut egui::Ui,
    block: &EditableTextBlock,
    inner: Rect,
    clip: Rect,
    zoom: f32,
    focus_pending: &mut bool,
) -> Option<EditableTextBlock> {
    let mut buf = block.text.clone();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(Align::LEFT)),
    );
    child.set_clip_rect(inner.expand(4.0).intersect(clip));
    let font_px = (block.style.font_size_pt * zoom).clamp(9.0, 72.0);
    let color = Color32::from_rgb(
        block.style.color.r,
        block.style.color.g,
        block.style.color.b,
    );
    let resp = child.add(
        egui::TextEdit::multiline(&mut buf)
            .id_salt(("rpg_inline_edit", block.id.0))
            .font(FontId::proportional(font_px))
            .text_color(color)
            .frame(egui::Frame::NONE)
            .desired_width(inner.width()),
    );
    if *focus_pending {
        resp.request_focus();
        *focus_pending = false;
    }
    if resp.changed() {
        let mut next = block.clone();
        next.text = buf;
        return Some(next);
    }
    None
}

/// Paint a word-wrapped WYSIWYG preview of an edited or newly added text block.
pub(super) fn paint_wrapped_text_preview(
    ui: &egui::Ui,
    painter: &egui::Painter,
    block: &EditableTextBlock,
    sr: Rect,
    zoom: f32,
) {
    let fs = (block.style.font_size_pt * zoom).clamp(7.0, 96.0);
    let color = Color32::from_rgb(
        block.style.color.r,
        block.style.color.g,
        block.style.color.b,
    );
    let font = if block.style.family == TextFontFamily::Mono {
        FontId::monospace(fs)
    } else {
        FontId::proportional(fs)
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = sr.width().max(fs * 2.0);
    job.halign = match block.style.align {
        TextAlign::Left => Align::LEFT,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::RIGHT,
    };
    job.append(
        &block.text,
        0.0,
        TextFormat {
            font_id: font,
            color,
            italics: block.style.italic,
            line_height: Some(fs * block.style.line_height_ratio.clamp(1.0, 2.4)),
            ..Default::default()
        },
    );
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let anchor_x = match block.style.align {
        TextAlign::Left => sr.min.x,
        TextAlign::Center => sr.center().x,
        TextAlign::Right => sr.max.x,
    };
    painter.galley(Pos2::new(anchor_x, sr.min.y), galley, color);
}

/// Paint a preview texture rotated by 0°/90°/180°/270° via UV-mapped `Mesh`.
pub(super) fn paint_rotated_texture(
    painter: &egui::Painter,
    tex_id: egui::TextureId,
    rect: Rect,
    rot_deg: i16,
    tint: Color32,
) {
    let uvs = match rot_deg.rem_euclid(360) {
        90 => [
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
        ],
        180 => [
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
        ],
        270 => [
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
        ],
        _ => [
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
        ],
    };
    let mut mesh = Mesh::with_texture(tex_id);
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (pos, uv) in corners.into_iter().zip(uvs) {
        mesh.vertices.push(Vertex {
            pos,
            uv,
            color: tint,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}
