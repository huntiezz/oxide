//! Inline language widgets, anchored to the shaped source row.
//! The picker returns a choice. Only provider.rs can dispatch an edit.
use super::*;
use crate::{language_ui as popup, style::palette as colors};
use egui::text::{CCursor, CCursorRange, LayoutJob};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Stay,
    Cancel,
    Accept(usize, bool),
}

pub(super) struct Preview {
    index: usize,
    diff: Box<diff::Diff>,
}

pub(super) struct Peek {
    title: &'static str,
    doc: Option<Box<Doc>>,
    displayed: Option<usize>,
    split: f32,
    height: f32,
}
impl Peek {
    pub fn new(action: Action) -> Self {
        Self {
            title: match action {
                Action::References => "References",
                Action::Implementations => "Implementations",
                Action::TypeDefinition => "Type Definitions",
                Action::Declaration => "Declarations",
                _ => "Locations",
            },
            doc: None,
            displayed: None,
            split: 0.70,
            height: 0.,
        }
    }
    #[cfg(feature = "visual-tests")]
    pub(super) fn ready(&self) -> bool {
        self.doc.as_ref().is_some_and(|doc| {
            doc.view.settled()
                && doc
                    .syntax
                    .cached_line(doc.b.row_col(doc.b.primary().head).0, doc.b.revision)
                    .is_some()
        })
    }

    fn select(&mut self, app: &App, n: usize, target: &Target) {
        if self.displayed == Some(n) {
            return;
        }
        self.displayed = Some(n);
        if self.doc.as_ref().and_then(|d| d.path.as_ref()) != Some(&target.path) {
            self.doc = None;
            let mut doc = if let Some(source) = app
                .docs
                .iter()
                .find(|d| d.path.as_ref() == Some(&target.path))
            {
                if source.b.rope.len_bytes() > 4 * 1024 * 1024 {
                    return;
                }
                let mut d = Doc::new(source.title.clone(), &source.b.text(), source.path.clone());
                d.ext = source.ext.clone();
                d.b.tab_size = source.b.tab_size;
                d
            } else if app.trusted_file()
                && contained(&app.project, &target.path)
                && target
                    .path
                    .metadata()
                    .is_ok_and(|m| m.len() <= 4 * 1024 * 1024)
                && let Ok(d) = Doc::open(&target.path)
            {
                d
            } else {
                return;
            };
            doc.b.read_only = true;
            self.doc = Some(Box::new(doc));
        }
        if let Some(doc) = &mut self.doc {
            doc.go(target.line, target.column);
            doc.view.reveal_range(target.line, target.line, 1);
        }
    }
}

struct Keys {
    cancel: bool,
    enter: bool,
    preview: bool,
    delta: isize,
}
impl Keys {
    fn take(ctx: &Context, first: bool, editing: bool) -> Self {
        ctx.input_mut(|input| {
            let cancel = input.consume_key(Modifiers::NONE, Key::Escape);
            let preview = !first && input.consume_key(Modifiers::COMMAND, Key::Enter);
            let enter = !first && (preview || input.consume_key(Modifiers::NONE, Key::Enter));
            let mut delta = 0;
            if !editing {
                delta += input.count_and_consume_key(Modifiers::NONE, Key::ArrowDown) as isize;
                delta -= input.count_and_consume_key(Modifiers::NONE, Key::ArrowUp) as isize;
                delta += input.count_and_consume_key(Modifiers::NONE, Key::F4) as isize;
                delta -= input.count_and_consume_key(Modifiers::SHIFT, Key::F4) as isize;
            }
            Self {
                cancel,
                enter,
                preview,
                delta,
            }
        })
    }
    fn index(&self, old: usize, count: usize) -> usize {
        (old as isize + self.delta).rem_euclid(count.max(1) as isize) as usize
    }
}
fn outside(ctx: &Context, rect: Rect) -> bool {
    ctx.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p))
    })
}

pub(super) fn show(ctx: &Context, app: &App, state: &mut State) -> Choice {
    let Some(mode) = state.mode.take() else {
        return Choice::Cancel;
    };
    let first = std::mem::take(&mut state.focus);
    let keys = Keys::take(ctx, first, matches!(mode, Mode::Rename));
    if keys.cancel {
        return Choice::Cancel;
    }
    let result = match &mode {
        Mode::Rename => rename(ctx, app, state, first, &keys),
        Mode::Fixes(actions) => fixes(ctx, app, state, actions, first, &keys),
        Mode::Locations(locations) if state.peek.is_some() => {
            references(ctx, app, state, locations, first, &keys)
        }
        Mode::Locations(locations) => selector(ctx, app, state, Some(locations), first, &keys),
        Mode::MoveTo(_) => selector(ctx, app, state, None, first, &keys),
        Mode::Preview(edit) => preview(ctx, app, state, edit, &keys),
    };
    state.mode = Some(mode);
    result
}

fn rename(ctx: &Context, app: &App, state: &mut State, first: bool, keys: &Keys) -> Choice {
    let doc = app.doc();
    let token = popup::symbol(doc);
    let Some(anchor) = doc.view.text_rect(token.start, token.end) else {
        return Choice::Cancel;
    };
    let p = popup::tokens();
    let chars = state.query.chars().count().min(64);
    let width = ((chars + 3) as f32 * app.prefs.size * 0.55).clamp(200., 590.);
    let height = (app.prefs.size * 1.38).round() + 8.;
    let rect = popup::place(
        ctx.content_rect().shrink(4.),
        anchor,
        vec2(width + 10., height + 24.),
        false,
    );
    let id = Id::new("rename-input");
    popup::area(id, rect).show(ctx, |ui| {
        popup::surface(ui, p.bg, p.border).show(ui, |ui| {
            ui.set_min_size((rect.size() - Vec2::splat(2.)).max(Vec2::ZERO));
            ui.set_clip_rect(rect);
            let field = Rect::from_min_size(
                rect.min + vec2(5., 5.),
                vec2((rect.width() - 10.).max(1.), height),
            );
            ui.painter().rect(
                field,
                4,
                colors().input_bg,
                Stroke::new(1f32, p.outline),
                StrokeKind::Inside,
            );
            let selection = &mut ui.style_mut().visuals.selection;
            selection.bg_fill = if colors().dark {
                Color32::from_rgb(5, 57, 163)
            } else {
                Color32::from_rgb(0, 103, 192)
            };
            selection.stroke = Stroke::new(1f32, Color32::WHITE);
            let resp = ui.place(
                field.shrink2(vec2(4., 2.)),
                TextEdit::singleline(&mut state.query)
                    .id(id.with(state.serial))
                    .font(FontId::monospace(app.prefs.size))
                    .char_limit(1024)
                    .vertical_align(Align::Center)
                    .text_color(colors().input_fg)
                    .frame(false)
                    .margin(0)
                    .desired_width((field.width() - 8.).max(1.)),
            );
            if first {
                resp.request_focus();
                if let Some(mut text) = TextEdit::load_state(ctx, resp.id) {
                    text.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(0),
                        CCursor::new(state.query.chars().count()),
                    )));
                    text.store(ctx, resp.id);
                }
                ctx.request_repaint();
            }
            let hint = if cfg!(target_os = "macos") {
                "Enter to Rename, ⌘+Enter to Preview"
            } else {
                "Enter to Rename, Ctrl+Enter to Preview"
            };
            ui.painter().text(
                field.left_bottom() + vec2(0., 8.),
                Align2::LEFT_CENTER,
                hint,
                FontId::proportional(11.),
                p.fg.gamma_multiply(0.84),
            );
        });
    });
    if !first && outside(ctx, rect) {
        return Choice::Cancel;
    }
    if keys.enter && !state.query.trim().is_empty() {
        return Choice::Accept(0, keys.preview);
    }
    Choice::Stay
}

fn group(action: &EditAction) -> &'static str {
    let Some(r) = &action.refactor else {
        return "Quick Fix";
    };
    match r.kind.split('.').nth(1) {
        Some("move") => "Move",
        Some("extract") => "Extract",
        Some("rewrite") => "Rewrite",
        Some("inline") => "Inline",
        Some("surround") => "Surround With",
        _ => "Refactor",
    }
}

fn fixes(
    ctx: &Context,
    app: &App,
    state: &mut State,
    actions: &[EditAction],
    first: bool,
    keys: &Keys,
) -> Choice {
    let doc = app.doc();
    let b = &doc.b;
    let Some(mut anchor) = doc.view.text_rect(b.primary().head, b.primary().head) else {
        return Choice::Cancel;
    };
    if let Some(body) = doc.view.code {
        let at = pos2(body.left() + 8., anchor.center().y);
        ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("lightbulb")))
            .text(
                at,
                Align2::CENTER_CENTER,
                icons::LIGHTBULB,
                FontId::proportional(16.),
                popup::tokens().bulb,
            );
    }
    let p = popup::tokens();
    let docs = actions.iter().any(|a| a.refactor.is_some());
    let groups = actions
        .iter()
        .enumerate()
        .filter(|(i, a)| *i == 0 || group(a) != group(&actions[*i - 1]))
        .count();
    let max = actions
        .iter()
        .map(|a| a.title.chars().count())
        .max()
        .unwrap_or_default();
    let width = (max as f32 * 7. + 50.).clamp(if docs { 262. } else { 190. }, 590.);
    let height = (actions.len() + groups) as f32 * 24. + if docs { 39. } else { 10. };
    anchor.min.y -= 2.;
    anchor.max.y += 2.;
    let screen = ctx.content_rect().shrink(4.);
    let rect = popup::place(
        screen,
        anchor,
        vec2(width, height.min(screen.height().max(80.) * 0.64)),
        false,
    );
    state.index = keys.index(state.index, actions.len());
    let mut result = Choice::Stay;
    let moved = ctx.input(|i| i.pointer.delta().length_sq() > 0.);
    popup::area(Id::new("code-actions"), rect).show(ctx, |ui| {
        popup::surface(ui, p.bg, p.border)
            .inner_margin(4)
            .show(ui, |ui| {
                let width = (rect.width() - 10.).max(1.);
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                popup::floating_scroll(ui);
                ScrollArea::vertical()
                    .id_salt(state.serial)
                    .max_height((rect.height() - 10.).max(1.))
                    .show(ui, |ui| {
                        let mut prev = "";
                        for (i, action) in actions.iter().enumerate() {
                            let group = group(action);
                            if group != prev {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(width, 24.), Sense::hover());
                                ui.painter_at(r).text(
                                    r.left_center() + vec2(6., 0.),
                                    Align2::LEFT_CENTER,
                                    group,
                                    style::semibold(11.),
                                    colors().dim,
                                );
                                prev = group;
                            }
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(width, 24.), Sense::click());
                            if resp.hovered() && moved {
                                state.index = i;
                            }
                            let paint = ui.painter_at(r);
                            if i == state.index {
                                paint.rect(
                                    r,
                                    4,
                                    p.list_focus.lerp_to_gamma(p.bg, 0.42),
                                    Stroke::new(1f32, colors().focus),
                                    StrokeKind::Inside,
                                );
                                if keys.delta != 0 {
                                    resp.scroll_to_me(None);
                                }
                            }
                            paint.text(
                                r.left_center() + vec2(12., 0.),
                                Align2::CENTER_CENTER,
                                if action.refactor.is_some() {
                                    "\u{eb65}"
                                } else {
                                    icons::LIGHTBULB
                                },
                                FontId::proportional(13.),
                                p.fg,
                            );
                            paint.text(
                                r.left_center() + vec2(24., 0.),
                                Align2::LEFT_CENTER,
                                &action.title,
                                FontId::proportional(13.),
                                p.fg,
                            );
                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
                                || keys.enter && state.index == i
                            {
                                result = Choice::Accept(i, keys.preview);
                            }
                        }
                        if docs {
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(width, 29.), Sense::click());
                            ui.painter().hline(
                                r.x_range(),
                                r.top() + 4.,
                                Stroke::new(1f32, p.border),
                            );
                            ui.painter_at(r).text(
                                r.left_center() + vec2(26., 3.),
                                Align2::LEFT_CENTER,
                                "Learn more about JS/TS refactorings",
                                FontId::proportional(12.),
                                colors().link,
                            );
                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(
                                    if matches!(doc.ext.as_str(), "ts" | "tsx" | "mts" | "cts") {
                                        "https://go.microsoft.com/fwlink/?linkid=2114477"
                                    } else {
                                        "https://go.microsoft.com/fwlink/?linkid=2116761"
                                    },
                                ));
                                result = Choice::Cancel;
                            }
                        }
                    });
            });
    });
    if !first && outside(ctx, rect) {
        Choice::Cancel
    } else {
        result
    }
}

fn selector(
    ctx: &Context,
    app: &App,
    state: &mut State,
    locations: Option<&Vec<Target>>,
    first: bool,
    keys: &Keys,
) -> Choice {
    let mut result = Choice::Stay;
    let title = if locations.is_some() {
        "Go to Symbol"
    } else {
        "Move to File"
    };
    let width = (ctx.content_rect().width() - 28.).clamp(120., 588.);
    let id = Id::new("language-files");
    let modal = egui::Modal::new(id)
        .area(Modal::default_area(id).anchor(Align2::CENTER_TOP, [1., 6.]))
        .show(ctx, |ui| {
            ui.set_width(width);
            let field = ui.add(
                TextEdit::singleline(&mut state.query)
                    .desired_width(width)
                    .hint_text(title),
            );
            if first {
                field.request_focus();
            }
            if field.changed() {
                state.index = 0;
            }
            let mut rows = Vec::new();
            if let Some(targets) = locations {
                for (i, target) in targets.iter().enumerate() {
                    if let Some(score) = project::fuzzy_score(&state.query, &target.label) {
                        rows.push((
                            std::cmp::Reverse(score),
                            i,
                            target.label.clone(),
                            style::symbol(target.kind).0,
                        ));
                    }
                }
            } else {
                for (i, path) in app.project.files.iter().enumerate() {
                    if app.doc().path.as_ref() == Some(path)
                        || !path
                            .extension()
                            .and_then(|s| s.to_str())
                            .is_some_and(intelligence::js)
                    {
                        continue;
                    }
                    let label = app.project.relative_path(path).display().to_string();
                    if let Some(score) = project::fuzzy_score(&state.query, &label) {
                        rows.push((std::cmp::Reverse(score), i, label, icons::SYMBOL_FILE));
                        if state.query.is_empty() && rows.len() >= 256 {
                            break;
                        }
                    }
                }
            }
            rows.sort_by_key(|r| (r.0, r.1));
            state.index = keys.index(state.index, rows.len());
            if rows.is_empty() {
                ui.weak("No matching files or symbols");
            }
            ui.spacing_mut().item_spacing.y = 0.;
            ScrollArea::vertical()
                .max_height((ctx.content_rect().height() * 0.406).max(44.))
                .show_rows(ui, 22., rows.len(), |ui, visible| {
                    for n in visible {
                        let (_, ix, label, icon) = &rows[n];
                        let row = ui.add(
                            Button::selectable(n == state.index, format!("{icon}  {label}"))
                                .truncate()
                                .min_size(vec2(width, 22.)),
                        );
                        if n == state.index && keys.delta != 0 {
                            row.scroll_to_me(None);
                        }
                        if row.clicked() || keys.enter && state.index == n {
                            result = Choice::Accept(*ix, false);
                        }
                    }
                });
        });
    if modal.should_close() && result == Choice::Stay {
        Choice::Cancel
    } else {
        result
    }
}

fn preview(ctx: &Context, app: &App, state: &mut State, edit: &EditAction, keys: &Keys) -> Choice {
    if edit.files.is_empty() {
        return Choice::Cancel;
    }
    let mut result = Choice::Stay;
    let bounds = ctx.content_rect().size() - Vec2::splat(40.);
    let size = bounds.min(vec2(1080., 710.)).max(vec2(180., 120.));
    let modal = egui::Modal::new(Id::new("language-edit-preview")).show(ctx, |ui| {
        ui.set_width(size.x);
        ui.set_height(size.y);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Refactor Preview").font(style::semibold(14.)));
            ui.label(&edit.title);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Cancel").clicked() {
                    result = Choice::Cancel;
                }
                if ui.add(Button::new("Apply").fill(colors().blue)).clicked() || keys.enter {
                    result = Choice::Accept(0, false);
                }
            });
        });
        ui.separator();
        let body = ui.available_rect_before_wrap();
        let left = (body.width() * 0.27).min(260.);
        let files = Rect::from_min_size(body.min, vec2(left, body.height()));
        state.index = keys.index(state.index, edit.files.len());
        ui.scope_builder(UiBuilder::new().max_rect(files), |ui| {
            ui.set_clip_rect(files);
            ScrollArea::vertical().show(ui, |ui| {
                for (n, item) in edit.files.iter().enumerate() {
                    let label = if item.create {
                        format!("+  {}", name(&item.path))
                    } else {
                        name(&item.path)
                    };
                    let row = ui
                        .add(
                            Button::selectable(n == state.index, label)
                                .min_size(vec2(left - 8., 24.))
                                .truncate(),
                        )
                        .on_hover_text(app.project.relative_path(&item.path).display().to_string());
                    if row.clicked() {
                        state.index = n;
                    }
                    if n == state.index && keys.delta != 0 {
                        row.scroll_to_me(None);
                    }
                }
            });
        });
        let file = &edit.files[state.index];
        if state.preview.as_ref().map(|p| p.index) != Some(state.index) {
            let title = name(&file.path);
            let before = Doc::new(title.clone(), &file.before, None);
            let after = Doc::new(title, &file.after, None);
            state.preview = diff::Diff::proposed(&after, before)
                .ok()
                .map(|diff| Preview {
                    index: state.index,
                    diff: Box::new(diff),
                });
        }
        let diff = Rect::from_min_max(pos2(files.right() + 4., body.top()), body.max);
        ui.scope_builder(UiBuilder::new().id_salt(state.index).max_rect(diff), |ui| {
            ui.set_clip_rect(diff);
            if let Some(view) = &mut state.preview {
                if view.diff.show(ui) {
                    result = Choice::Cancel;
                }
            } else {
                ui.weak("No changes to preview");
            }
        });
    });
    if modal.should_close() && result == Choice::Stay {
        Choice::Cancel
    } else {
        result
    }
}

fn references(
    ctx: &Context,
    app: &App,
    state: &mut State,
    targets: &[Target],
    first: bool,
    keys: &Keys,
) -> Choice {
    let Some(peek) = &mut state.peek else {
        return Choice::Cancel;
    };
    if targets.is_empty() {
        return Choice::Cancel;
    }
    let doc = app.doc();
    let b = &doc.b;
    let Some(viewport) = doc.view.viewport else {
        return Choice::Cancel;
    };
    let Some(anchor) = doc.view.text_rect(b.primary().head, b.primary().head) else {
        return Choice::Cancel;
    };
    let line = (app.prefs.size * 1.38).round();
    let height = ((viewport.height() * 0.44 / line).round().clamp(4., 18.) * line - 10.).max(40.);
    // A reference widget is a zone in the document, never a floating
    // tooltip. Grow down from the target while reveal scrolling settles.
    let top = (anchor.bottom() + 5.).round().clamp(
        viewport.top(),
        (viewport.bottom() - 34.).max(viewport.top()),
    );
    let rect = Rect::from_min_size(
        pos2(viewport.left(), top),
        vec2(
            viewport.width(),
            height.min((viewport.bottom() - top).max(1.)),
        ),
    );
    state.index = keys.index(state.index, targets.len());
    let mut result = if keys.enter {
        Choice::Accept(state.index, false)
    } else {
        Choice::Stay
    };
    let p = popup::tokens();
    let target = &targets[state.index];
    let multiple = targets.iter().any(|t| t.path != target.path);
    let query = b.rope.slice(popup::symbol(doc)).to_string();
    peek.select(app, state.index, target);
    popup::area(Id::new("reference-peek"), rect).show(ctx, |ui| {
        ui.set_clip_rect(rect);
        ui.set_min_size(rect.size());
        let title = Rect::from_min_size(rect.min, vec2(rect.width(), 25.));
        ui.painter().rect_filled(rect, 0, p.peek_bg);
        ui.painter().rect_filled(title, 0, p.peek_title);
        ui.painter().hline(
            title.x_range(),
            title.top() + 0.5,
            Stroke::new(1f32, p.peek_border),
        );
        ui.painter().hline(
            title.x_range(),
            title.bottom() - 0.5,
            Stroke::new(1f32, p.peek_border),
        );
        let close = Rect::from_center_size(title.right_center() - vec2(13., 0.), Vec2::splat(22.));
        let header = Rect::from_min_max(title.min, pos2(close.left(), title.bottom()));
        let mut job = LayoutJob::default();
        let normal = TextFormat::simple(FontId::proportional(13.), p.fg);
        job.append(&name(&target.path), 0., normal.clone());
        let relative = app.project.relative_path(&target.path);
        if let Some(parent) = relative.parent() {
            job.append(
                &parent.display().to_string(),
                6.,
                TextFormat::simple(FontId::proportional(12.), colors().dim),
            );
        }
        job.append(
            &format!(" - {} ({})", peek.title, targets.len()),
            0.,
            normal,
        );
        job.wrap.max_width = (header.width() - 24.).max(10.);
        job.wrap.max_rows = 1;
        let g = ui.painter().layout_job(job);
        ui.painter_at(header)
            .galley(header.left_center() + vec2(20., -g.size().y * 0.5), g, p.fg);
        let close_resp = ui
            .interact(close, ui.id().with("close"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if close_resp.hovered() {
            ui.painter().rect_filled(close, 4, colors().hover);
        }
        ui.painter().text(
            close.center(),
            Align2::CENTER_CENTER,
            icons::CLOSE,
            FontId::proportional(16.),
            p.fg,
        );
        if close_resp.on_hover_text("Close (Escape)").clicked() {
            result = Choice::Cancel;
        }
        let body = Rect::from_min_max(title.left_bottom(), rect.max - vec2(0., 1.));
        let edge = body.left() + (body.width() * peek.split).round();
        let code = Rect::from_min_max(body.min, pos2(edge, body.bottom()));
        let list = Rect::from_min_max(pos2(edge, body.top()), body.max);
        ui.scope_builder(UiBuilder::new().id_salt("peek-code").max_rect(code), |ui| {
            ui.set_clip_rect(code);
            if let Some(doc) = &mut peek.doc {
                if (peek.height - code.height()).abs() > 0.5 {
                    peek.height = code.height();
                    doc.view.reveal_range(target.line, target.line, 1);
                }
                let from = doc.b.pos(target.line, target.column);
                let to = doc.b.pos(target.end_line, target.end_column);
                let response = editor::show(
                    ui,
                    doc,
                    editor::Options {
                        active: false,
                        overlay: true,
                        peek_height: 0.,
                        peek_preview: Some(from..to),
                        size: app.prefs.size,
                        motion: false,
                        block: false,
                        minimap: false,
                        numbers: app.prefs.numbers,
                        relative: false,
                        inline_diagnostics: false,
                        matches: &[],
                        diagnostics: &[],
                        debug: Default::default(),
                        comments: None,
                    },
                );
                if response.double_clicked() {
                    result = Choice::Accept(state.index, false);
                }
            } else {
                ui.weak("This location is no longer available.");
            }
        });
        let divider = Rect::from_center_size(list.left_center(), vec2(5., list.height()));
        let grab = ui
            .interact(divider, ui.id().with("split"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        if grab.dragged()
            && let Some(point) = grab.interact_pointer_pos()
        {
            peek.split = ((point.x - body.left()) / body.width()).clamp(0.35, 0.82);
        }
        if grab.double_clicked() {
            peek.split = 0.70;
        }
        if grab.hovered() || grab.dragged() {
            ui.painter()
                .vline(edge, body.y_range(), Stroke::new(2f32, colors().focus));
        }
        ui.scope_builder(UiBuilder::new().id_salt("peek-list").max_rect(list), |ui| {
            ui.set_clip_rect(list);
            popup::floating_scroll(ui);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let height = if multiple { 38. } else { 23. };
            let mut scroll = ScrollArea::vertical()
                .id_salt(state.serial)
                .auto_shrink([false, false]);
            if first || keys.delta != 0 {
                scroll = scroll.vertical_scroll_offset(
                    (height * state.index as f32 - list.height() * 0.35).max(0.),
                );
            }
            scroll.show_rows(ui, height, targets.len(), |ui, visible| {
                for n in visible {
                    let t = &targets[n];
                    let (r, response) =
                        ui.allocate_exact_size(vec2(list.width(), height), Sense::click());
                    let paint = ui.painter_at(r);
                    if n == state.index {
                        paint.rect(
                            r,
                            4,
                            p.peek_selected,
                            Stroke::new(1f32, p.outline),
                            StrokeKind::Inside,
                        );
                    } else if response.hovered() {
                        paint.rect_filled(r, 4, p.list_focus);
                    }
                    let x = r.left() + if multiple { 14. } else { 30. };
                    if multiple {
                        let location = format!(
                            "{} · {}",
                            app.project.relative_path(&t.path).display(),
                            t.line + 1
                        );
                        paint.text(
                            pos2(x, r.top() + 2.),
                            Align2::LEFT_TOP,
                            location,
                            FontId::proportional(11.),
                            colors().dim,
                        );
                    }
                    let y = r.center().y + if multiple { 7. } else { 0. };
                    let mut row = LayoutJob::default();
                    let font = TextFormat::simple(FontId::proportional(13.), p.fg);
                    if !query.is_empty()
                        && let Some((before, after)) = t.label.split_once(&query)
                    {
                        let mut matched = font.clone();
                        matched.background = p.peek_match;
                        // Keep the previous identifier beside the match,
                        // even when a declaration has a long list of modifiers.
                        let skip = before
                            .rmatch_indices(char::is_whitespace)
                            .nth(1)
                            .map_or(0, |(i, _)| i + 1);
                        let skip = if before.trim_end().ends_with('=') {
                            before
                                .rmatch_indices(char::is_whitespace)
                                .nth(2)
                                .map_or(0, |(i, _)| i + 1)
                        } else {
                            skip
                        };
                        row.append(&before[skip..], 0., font.clone());
                        row.append(&query, 0., matched);
                        row.append(after, 0., font);
                    } else {
                        row.append(&t.label, 0., font);
                    }
                    let g = paint.layout_job(row);
                    paint.galley(pos2(x, y - g.size().y * 0.5), g, p.fg);
                    if response.double_clicked() {
                        result = Choice::Accept(n, false);
                    } else if response.clicked() {
                        state.index = n;
                        ctx.request_repaint();
                    }
                    response
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(format!(
                            "{}:{}:{}",
                            app.project.relative_path(&t.path).display(),
                            t.line + 1,
                            t.column + 1
                        ));
                }
            });
        });
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1f32, p.peek_border),
        );
    });
    if !first && outside(ctx, rect) {
        Choice::Cancel
    } else {
        result
    }
}
