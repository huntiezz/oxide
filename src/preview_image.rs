//! Canvas and image controls. All decoding is off the UI thread.
use super::decode::{Loader, Texture};
use super::*;

#[derive(Default)]
pub(crate) struct Viewer {
    loader: Option<Loader>,
    media: Option<Texture>,
    error: Option<String>,
    revision: Option<u64>,
    checker: Option<TextureHandle>,
    camera: Camera,
}

#[derive(Default)]
struct Camera {
    target: Option<f32>,
    scale: f32,
    offset: Vec2,
    pivot: Vec2,
    fit: f32,
}
impl Camera {
    fn set(&mut self, scale: Option<f32>, pivot: Vec2) {
        self.target = scale.map(|s| s.clamp(0.01, 32.));
        self.pivot = pivot;
    }
    fn adjust(&mut self, increase: bool, pivot: Vec2) {
        const STEPS: &[f32] = &[
            0.01, 0.02, 0.05, 0.1, 0.125, 0.2, 0.25, 0.33, 0.5, 0.67, 0.75, 1., 1.5, 2., 3., 5.,
            7., 10., 15., 20., 32.,
        ];
        let current = self.target.unwrap_or(self.fit);
        let scale = if increase {
            STEPS
                .iter()
                .find(|s| **s > current + 0.001)
                .copied()
                .unwrap_or(32.)
        } else {
            STEPS
                .iter()
                .rev()
                .find(|s| **s < current - 0.001)
                .copied()
                .unwrap_or(0.01)
        };
        self.set(Some(scale), pivot);
    }
    fn label(&self) -> String {
        self.target
            .map_or_else(|| "Whole Image".into(), |z| format!("{:.0}%", z * 100.))
    }
    fn draw_rect(&mut self, ctx: &Context, canvas: Rect, dimensions: Vec2) -> Rect {
        let room = (canvas.size() - Vec2::splat(20.)).max(Vec2::splat(1.));
        self.fit = (room.x / dimensions.x).min(room.y / dimensions.y).min(1.);
        let target = self.target.unwrap_or(self.fit);
        let previous = self.scale;
        let dt = ctx.input(|i| i.stable_dt).clamp(0.001, 0.08);
        if previous <= 0. || (target - previous).abs() <= 0.0005 * target.max(0.1) {
            self.scale = target;
        } else {
            self.scale = egui::lerp(previous..=target, 1. - (-28. * dt).exp());
            ctx.request_repaint();
        }
        if previous > 0. && self.scale != previous {
            self.offset = self.pivot - (self.pivot - self.offset) * (self.scale / previous);
        }
        let size = dimensions * self.scale;
        let pan = ((size - room) * 0.5).max(Vec2::ZERO);
        self.offset = self.offset.clamp(-pan, pan);
        Rect::from_center_size(canvas.center() + self.offset, size)
    }
}

fn human_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2}MB", bytes as f64 / (1024. * 1024.))
    } else if bytes >= 1024 {
        format!("{:.2}KB", bytes as f64 / 1024.)
    } else {
        format!("{bytes}B")
    }
}

impl Viewer {
    pub(super) fn copy(&self, ctx: &Context) {
        if let Some(image) = &self.media {
            image.copy(ctx);
        }
    }
    pub(super) fn status(&self) -> Option<(String, String, String)> {
        let image = &self.media.as_ref()?.image;
        Some((
            self.camera.label(),
            format!("{}x{}", image.width, image.height),
            human_bytes(image.bytes),
        ))
    }
    pub(super) fn command(&mut self, a: Action) {
        match a {
            ImageFit => self.camera.set(None, Vec2::ZERO),
            ImageActual => self.camera.set(Some(1.), Vec2::ZERO),
            ImageZoomIn | ImageZoomOut => self.camera.adjust(a == ImageZoomIn, Vec2::ZERO),
            _ => {}
        }
    }
    fn playback(&mut self) {
        if let Some(media) = &mut self.media
            && media.image.frames.len() > 1
        {
            media.playing = !media.playing;
        }
    }
    pub(super) fn key(&mut self, key: Key, mods: Modifiers) -> bool {
        if mods.alt {
            return false;
        }
        match key {
            Key::Num0 | Key::Home => self.command(ImageFit),
            Key::Num1 => self.command(ImageActual),
            Key::Plus | Key::Equals => self.command(ImageZoomIn),
            Key::Minus => self.command(ImageZoomOut),
            Key::Space => self.playback(),
            Key::ArrowUp => self.camera.offset.y += 32.,
            Key::ArrowDown => self.camera.offset.y -= 32.,
            Key::ArrowLeft => self.camera.offset.x += 32.,
            Key::ArrowRight => self.camera.offset.x -= 32.,
            _ => return false,
        }
        true
    }
    fn ready(&mut self, ctx: &Context, doc: &Doc) {
        if self.revision != Some(doc.b.revision) {
            self.loader = None;
            self.media = None;
            self.error = None;
            self.revision = Some(doc.b.revision);
            let result = if let Some(source) = &doc.binary {
                Loader::new(ctx, source.image_reader(decode::MAX_BYTES), false, false)
            } else if doc.ext.eq_ignore_ascii_case("svg")
                && doc.b.rope.len_bytes() <= decode::MAX_VECTOR
            {
                let source = doc.b.text().into_bytes();
                Loader::new(ctx, Box::new(move || Ok(source)), true, false)
            } else {
                Err("Preview supports SVG source up to 1 MiB.".into())
            };
            match result {
                Ok(loader) => self.loader = Some(loader),
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(answer) = self.loader.as_ref().and_then(Loader::poll) {
            self.loader = None;
            match answer.and_then(|picture| Texture::new(ctx, picture)) {
                Ok(bitmap) => self.media = Some(bitmap),
                Err(e) => self.error = Some(e),
            }
        }
    }
    fn controls(&mut self, ui: &mut Ui, doc: &Doc, active: bool) -> Option<Action> {
        let mut action = None;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
        let left = r.left_center();
        let reserve = 125.;
        let content =
            Rect::from_min_max(r.min, pos2((r.right() - reserve).max(r.left()), r.bottom()));
        let painter = ui.painter_at(content);
        if let Some(path) = &doc.path {
            paint_file(&painter, left + vec2(23., 0.), path, 16.);
        }
        painter.text(
            left + vec2(38., 0.),
            Align2::LEFT_CENTER,
            &doc.title,
            FontId::proportional(13.),
            if active { colors().text } else { colors().dim },
        );
        let mut area = ui.new_child(
            UiBuilder::new()
                .max_rect(r.shrink2(vec2(5., 0.)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        area.spacing_mut().item_spacing = Vec2::splat(1.);
        area.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        area.menu_button(
            RichText::new(format!("Image Preview {}", icons::CHEVRON_DOWN))
                .size(12.)
                .color(colors().dim),
            |ui| {
                ui.set_min_width(192.);
                if let Some(t) = &self.media {
                    ui.weak(format!(
                        "{}  ·  {} × {}",
                        t.image.format, t.image.width, t.image.height
                    ));
                    if t.image.frames.len() > 1 {
                        ui.weak(format!(
                            "{} frames{}",
                            t.image.frames.len(),
                            if t.image.limited {
                                " · limit reached"
                            } else {
                                ""
                            }
                        ));
                        if ui
                            .button(if t.playing {
                                "Pause Animation"
                            } else {
                                "Resume Animation"
                            })
                            .clicked()
                        {
                            self.playback();
                            ui.close();
                        }
                    }
                    ui.separator();
                }
                for (a, text) in [
                    (ImageFit, "Whole Image"),
                    (ImageActual, "Actual Size"),
                    (ImageZoomIn, "Zoom In"),
                    (ImageZoomOut, "Zoom Out"),
                ] {
                    if ui.button(text).clicked() {
                        action = Some(a);
                        ui.close();
                    }
                }
                ui.separator();
                if doc.binary.is_none() && ui.button("Open Source").clicked() {
                    action = Some(BinaryText);
                    ui.close();
                }
                if ui.button("Open Hex Editor").clicked() {
                    action = Some(BinaryHex);
                    ui.close();
                }
            },
        );
        if r.width() > 340. && ui.rect_contains_pointer(r) {
            for (icon, label, a) in [
                ("\u{eb81}", "Zoom In", ImageZoomIn),
                ("\u{eb82}", "Zoom Out", ImageZoomOut),
            ] {
                if btn(&mut area, icon, label) {
                    action = Some(a);
                }
            }
        }
        action
    }
    pub(super) fn render(&mut self, ui: &mut Ui, doc: &Doc, active: bool) -> Option<Action> {
        self.ready(ui.ctx(), doc);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let mut action = self.controls(ui, doc, active);
        let r = ui.available_rect_before_wrap();
        if r.width() < 1. || r.height() < 1. {
            return action;
        }
        if let Some(error) = self.error.as_ref() {
            let mut center = ui.new_child(
                UiBuilder::new()
                    .max_rect(r)
                    .layout(Layout::top_down(Align::Center)),
            );
            center.add_space((r.height() * 0.5 - 46.).max(0.));
            center.label(RichText::new("This image could not be displayed.").font(semibold(14.)));
            center.add_space(8.);
            center.weak(error);
            center.add_space(10.);
            let (label, fallback) = if doc.binary.is_some() {
                ("Open Hex Editor", BinaryHex)
            } else {
                ("Open Source", BinaryText)
            };
            if action_button(&mut center, label, true).clicked() {
                action = Some(fallback);
            }
            return action;
        }
        let Some(ref mut media) = self.media else {
            ui.put(
                Rect::from_center_size(r.center(), Vec2::splat(28.)),
                Spinner::new(),
            );
            ui.ctx().request_repaint_after(Duration::from_millis(45));
            return action;
        };
        media.tick(ui.ctx());
        let pressed = ui.interact(r, ui.id().with("image"), Sense::click_and_drag());
        let away = ui.input(|i| i.modifiers.alt || i.modifiers.shift);
        if pressed.hovered() {
            ui.ctx().set_cursor_icon(if pressed.dragged() {
                CursorIcon::Grabbing
            } else if away {
                CursorIcon::ZoomOut
            } else {
                CursorIcon::ZoomIn
            });
            let anchor = pressed.hover_pos().unwrap_or(r.center()) - r.center();
            let (zoom, wheel) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
            if zoom != 1. {
                let scale = self.camera.target.unwrap_or(self.camera.fit);
                self.camera.set(Some(scale * zoom), anchor);
                ui.ctx().request_repaint();
            } else if wheel != Vec2::ZERO {
                self.camera.offset += wheel;
                ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
            }
            if pressed.double_clicked() {
                self.camera.set(None, Vec2::ZERO);
            } else if pressed.clicked() {
                self.camera.adjust(!away, anchor);
            }
        }
        if pressed.dragged() {
            self.camera.offset += pressed.drag_delta();
        }
        let mut animate = false;
        pressed.context_menu(|ui| {
            if ui.button("Copy Image").clicked() {
                media.copy(ui.ctx());
                ui.close();
            }
            if media.image.frames.len() > 1
                && ui
                    .button(if media.playing {
                        "Pause Animation"
                    } else {
                        "Resume Animation"
                    })
                    .clicked()
            {
                animate = true;
                ui.close();
            }
            if let Some(a) = crate::panels::toolbar(
                ui,
                &[ImageFit, ImageActual, ImageZoomIn, ImageZoomOut, BinaryHex],
            ) {
                action = Some(a);
            }
        });
        if animate {
            media.playing = !media.playing;
        }
        let rect = self.camera.draw_rect(ui.ctx(), r, media.dimensions());
        let p = ui.painter_at(r);
        if media.image.transparent {
            let checker = self.checker.get_or_insert_with(|| {
                let a = Color32::TRANSPARENT;
                let b = Color32::from_white_alpha(2);
                ui.ctx().load_texture(
                    "transparency",
                    ColorImage::new([2, 2], vec![a, b, b, a]),
                    TextureOptions::NEAREST_REPEAT,
                )
            });
            let tint = if colors().dark {
                Color32::WHITE
            } else {
                Color32::BLACK
            };
            p.image(
                checker.id(),
                rect,
                Rect::from_min_size(Pos2::ZERO, rect.size() / 8.),
                tint,
            );
        }
        p.image(
            media.handle.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        if active {
            p.rect_stroke(
                r,
                0,
                Stroke::new(1f32, colors().focus.gamma_multiply(0.68)),
                StrokeKind::Inside,
            );
        }
        action
    }
}
