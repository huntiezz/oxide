//! Native IntelliSense widgets. Text origins come from the shaped editor
//! row, so a tab, fallback glyph or fractional DPI cannot move the popup.
use super::*;
use crate::{style::palette as colors, theme::LanguageColors};
use egui::{Frame, text::LayoutJob};

pub(crate) fn tokens() -> LanguageColors {
    theme::current().language
}

pub(crate) fn symbol(doc: &Doc) -> std::ops::Range<usize> {
    let b = &doc.b;
    let mut start = b.primary().head;
    let mut end = start;
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    while start > 0 && end - start < 512 && ident(b.rope.char(start - 1)) {
        start -= 1;
    }
    while end < b.len() && end - start < 512 && ident(b.rope.char(end)) {
        end += 1;
    }
    start..end
}

/// A popup can extend outside an editor split, but never outside the
/// window. Flip only if there is more space on the opposite side.
pub(crate) fn place(screen: Rect, anchor: Rect, size: Vec2, above: bool) -> Rect {
    let size = size
        .min(screen.size().max(Vec2::splat(1.)))
        .max(Vec2::splat(1.));
    let before = anchor.top() - screen.top();
    let after = screen.bottom() - anchor.bottom();
    let above = if above {
        before >= size.y || before > after
    } else {
        after < size.y && before > after
    };
    let x = anchor
        .left()
        .clamp(screen.left(), (screen.right() - size.x).max(screen.left()));
    let y = if above {
        anchor.top() - size.y
    } else {
        anchor.bottom()
    };
    let y = y.clamp(screen.top(), (screen.bottom() - size.y).max(screen.top()));
    Rect::from_min_size(pos2(x.ceil(), y.round()), size)
}

pub(crate) fn area(id: Id, rect: Rect) -> Area {
    Area::new(id)
        .fixed_pos(rect.min)
        .order(Order::Foreground)
        .default_size(rect.size())
        .constrain(false)
        .movable(false)
        .fade_in(false)
}
pub(crate) fn surface(ui: &Ui, bg: Color32, border: Color32) -> Frame {
    Frame::popup(ui.style())
        .fill(bg)
        .stroke(Stroke::new(1f32, border))
        .corner_radius(8)
        .inner_margin(0)
        .outer_margin(0)
}

pub(crate) fn floating_scroll(ui: &mut Ui) {
    let style = &mut ui.style_mut().spacing.scroll;
    style.floating = true;
    style.bar_width = 8.;
    style.floating_width = 8.;
    style.dormant_handle_opacity = 0.08;
}
fn popup_fonts(ctx: &Context, size: f32) -> [FontId; 2] {
    let families = ctx.fonts(|f| f.families());
    let face = |name: &str| {
        let family = FontFamily::Name(name.into());
        families
            .contains(&family)
            .then(|| FontId::new(size, family))
    };
    let normal = face("overlay-mono").unwrap_or_else(|| FontId::monospace(size));
    let bold = face("overlay-mono-bold")
        .or_else(|| face("mono-bold"))
        .unwrap_or_else(|| normal.clone());
    [normal, bold]
}

fn detail(item: &lsp::Completion) -> &str {
    let s = item.detail.trim();
    // A type, signature or module conveys useful information. Avoid
    // repeating a bare symbol kind that is already represented by its icon.
    if s == item.label
        || matches!(
            s,
            "method"
                | "constructor"
                | "function"
                | "class"
                | "keyword"
                | "property"
                | "alias"
                | "parameter"
                | "var"
                | "let"
                | "const"
                | "snippet"
                | "text"
                | "interface"
                | "module"
                | "type"
                | "variable"
        )
    {
        return "";
    }
    s
}
fn completion_row(
    ui: &mut Ui,
    resp: &Response,
    item: &lsp::Completion,
    (active, details): (bool, bool),
    prefix: &str,
    fonts: &[FontId; 2],
    p: LanguageColors,
) -> bool {
    let r = resp.rect;
    let paint = ui.painter_at(r);
    let fg = if active { p.selected_fg } else { p.list_fg };
    if active {
        paint.rect(
            r,
            4,
            p.selected,
            Stroke::new(1f32, p.outline),
            StrokeKind::Inside,
        );
    } else if resp.hovered() {
        paint.rect_filled(r, 4, p.list_focus);
    }
    let (icon, tint) = style::symbol(item.kind);
    let tint = if active {
        p.selected_icon.unwrap_or(p.selected_fg)
    } else {
        tint
    };
    paint.text(
        r.left_center() + vec2(10., 0.),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        tint,
    );
    let mut label = LayoutJob::default();
    let mut append = |text: &str, matched: bool| {
        if text.is_empty() {
            return;
        }
        let color = if !matched {
            fg
        } else if active {
            p.focus_highlight
        } else {
            p.highlight
        };
        label.append(
            text,
            0.,
            TextFormat {
                font_id: fonts[usize::from(matched)].clone(),
                color,
                ..Default::default()
            },
        );
    };
    let mut pos = 0;
    for range in lsp::completion::highlights(prefix, &item.label) {
        append(&item.label[pos..range.start], false);
        pos = range.end;
        append(&item.label[range], true);
    }
    append(&item.label[pos..], false);
    label.wrap.max_width = (r.width() - 36.).max(1.);
    label.wrap.max_rows = 1;
    let title = paint.layout_job(label);
    let point = r.left_center() + vec2(22., 2. - title.rect.height() * 0.5);
    let left = point.x + title.rect.width() + 10.;
    paint.galley(point, title, fg);
    let info = detail(item);
    let more = active
        && !details
        && resp.hovered()
        && (!info.is_empty()
            || !item.documentation.is_empty()
            || item.edit.as_ref().is_some_and(|p| p.resolve.is_some()));
    let padding = if more { r.height() + 16. } else { 14. };
    if active && !details && left < r.right() - padding - 16. && !info.is_empty() {
        let mut job = LayoutJob::simple_singleline(
            info.replace(['\r', '\n'], ""),
            FontId::new((fonts[0].size * 0.85).round(), fonts[0].family.clone()),
            fg,
        );
        job.wrap.max_width = (r.right() - left - padding).min(r.width() * 0.65);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = paint.layout_job(job);
        paint.galley(
            r.right_center() - vec2(g.size().x + padding, g.size().y * 0.5 - 1.),
            g,
            fg,
        );
    }
    if more {
        let button = Rect::from_min_size(
            r.right_top() - vec2(10. + r.height(), 0.),
            Vec2::splat(r.height()),
        );
        let hit = resp.hover_pos().is_some_and(|pos| button.contains(pos));
        if hit {
            paint.rect_filled(button.shrink(1.), 3, colors().hover);
            resp.clone()
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text("Read More");
        }
        paint.text(
            button.center(),
            Align2::CENTER_CENTER,
            icons::CHEVRON_RIGHT,
            FontId::proportional(16.),
            fg,
        );
        return hit && resp.clicked();
    }
    false
}

fn details_rect(screen: Rect, list: Rect) -> Rect {
    let right = screen.right() - list.right() - 2.;
    let left = list.left() - screen.left() - 2.;
    let h = list.height().clamp(74., 280.).min(screen.height());
    let side = right.max(left);
    if side >= 190. {
        let w = side.min(350.);
        let x = if right >= w {
            list.right() + 2.
        } else {
            list.left() - w - 2.
        };
        let y = list.top().min(screen.bottom() - h);
        return Rect::from_min_size(pos2(x, y), vec2(w, h));
    }
    // On a narrow editor there is no useful column to either side. Stack
    // adjacent to the list, retaining the available scrollable space.
    let below = screen.bottom() - list.bottom() - 2.;
    let above = list.top() - screen.top() - 2.;
    let height = h.min(above.max(below).max(1.));
    let y = if below >= height {
        list.bottom() + 2.
    } else {
        (list.top() - height - 2.).max(screen.top())
    };
    Rect::from_min_size(pos2(list.left(), y), vec2(list.width(), height))
}

impl App {
    pub fn suggest_ui(&mut self, ctx: &Context) {
        if self.multiple.is_some()
            || self.review.is_some()
            || self.provider.modal()
            || ctx.wants_keyboard_input()
        {
            return;
        }
        self.inline_toolbar(ctx);
        self.resolve_selection();
        let d = self.doc();
        let head = d.b.primary().head;
        if self.suggest.origin != Some((self.current(), d.b.revision, head)) {
            self.suggest = Default::default();
            return;
        }
        let Some(mut anchor) = d.view.text_rect(head, head) else {
            return;
        };
        let prefix = syntax::prefix(&d.b.rope, head);
        if let Some(word) = d
            .view
            .text_rect(head.saturating_sub(prefix.chars().count()), head)
        {
            anchor.min.x = word.min.x;
        }
        let screen = ctx.content_rect().shrink(4.);
        if self.language.signature.is_some()
            && let Some(hint) = ctx.memory(|m| m.area_rect(Id::new("hover")))
        {
            // Reserve the parameter widget's side of the cursor for both
            // loading and populated lists, including near window edges.
            if hint.center().y < anchor.center().y {
                anchor.min.y = anchor.top().min(hint.top() - 3.);
            } else {
                anchor.max.y = anchor.bottom().max(hint.bottom() + 3.);
            }
        }
        let p = tokens();
        let row = (self.prefs.size * 1.38).round();
        if self.suggest.items.is_empty() {
            if let Some(t) = self.language.waiting {
                let elapsed = t.elapsed();
                if elapsed < Duration::from_millis(240) {
                    ctx.request_repaint_after(Duration::from_millis(245) - elapsed);
                } else if elapsed < Duration::from_secs(12) {
                    let rect = place(screen, anchor, vec2(265., row + 2.), false);
                    area(Id::new("waiting"), rect).show(ctx, |ui| {
                        surface(ui, p.list_bg, p.list_border).show(ui, |ui| {
                            let (r, _) = ui
                                .allocate_exact_size(rect.size() - Vec2::splat(2.), Sense::hover());
                            ui.painter_at(r).text(
                                r.left_center() + vec2(5., 0.),
                                Align2::LEFT_CENTER,
                                "Loading suggestions…",
                                FontId::monospace(self.prefs.size),
                                p.list_fg,
                            );
                        });
                    });
                    ctx.request_repaint_after(Duration::from_secs(12) - elapsed);
                }
            }
            return;
        }
        let available = (anchor.top() - screen.top()).max(screen.bottom() - anchor.bottom());
        let rows = self
            .suggest
            .items
            .len()
            .min(12)
            .min(((available - 2.) / row).floor().max(1.) as usize);
        let width = (screen.width() - 2.).clamp(1., 430.);
        let height = row * rows as f32;
        let rect = place(screen, anchor, vec2(width + 2., height + 2.), false);
        let selected = self.suggest.selected.min(self.suggest.items.len() - 1);
        let fonts = popup_fonts(ctx, self.prefs.size);
        let mut picked = None;
        let mut details = self.suggest.details;
        area(Id::new("completion"), rect).show(ctx, |ui| {
            surface(ui, p.list_bg, p.list_border).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                floating_scroll(ui);
                let key = Id::new("scroll-selection");
                let old = ctx.data(|d| d.get_temp::<(usize, u64, usize, usize, usize)>(key));
                let id = (self.current(), d.b.revision, head);
                let previous = old.filter(|o| (o.0, o.1, o.2) == id);
                let mut first = previous.map_or(0, |o| o.4);
                first = first.clamp(selected.saturating_sub(rows - 1), selected);
                let mut scroll = ScrollArea::vertical()
                    .id_salt("completion-list")
                    .max_height(height)
                    .auto_shrink([false, true]);
                if previous.is_none_or(|o| o.3 != selected) {
                    scroll = scroll.vertical_scroll_offset(first as f32 * row);
                }
                let view = scroll.show_rows(ui, row, self.suggest.items.len(), |ui, range| {
                    for n in range {
                        let item = &self.suggest.items[n];
                        let (_, resp) = ui.allocate_exact_size(vec2(width, row), Sense::click());
                        if completion_row(
                            ui,
                            &resp,
                            item,
                            (n == selected, details),
                            &prefix,
                            &fonts,
                            p,
                        ) {
                            details = true;
                        } else if resp.clicked() {
                            picked = Some(n);
                        }
                    }
                });
                let top = (view.state.offset.y / row).round() as usize;
                ctx.data_mut(|d| d.insert_temp(key, (id.0, id.1, id.2, selected, top)));
            });
        });
        if details {
            let item = &self.suggest.items[selected];
            let docs = &item.documentation;
            let info = detail(item);
            let pane = details_rect(screen, rect);
            let loading = item
                .edit
                .as_ref()
                .and_then(|p| p.resolve.as_ref())
                .and_then(|r| {
                    self.suggest
                        .resolution
                        .filter(|(ticket, _)| *ticket == r.ticket)
                })
                .is_some_and(|(_, start)| {
                    let elapsed = start.elapsed();
                    if elapsed < Duration::from_secs(3) {
                        ctx.request_repaint_after(Duration::from_secs(3) - elapsed);
                        true
                    } else {
                        false
                    }
                });
            if pane.height() >= 38. && pane.width() >= 60. {
                area(Id::new("suggest-details"), pane).show(ctx, |ui| {
                    surface(ui, p.list_bg, p.list_border)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            let body = pane.size() - vec2(18., 18.);
                            ui.set_width(body.x);
                            ui.set_min_height(20.);
                            let close = Rect::from_min_size(
                                pane.right_top() + vec2(-26., 4.),
                                Vec2::splat(18.),
                            );
                            if help_control(ui, close, icons::CLOSE, "Close Details", true) {
                                details = false;
                            }
                            floating_scroll(ui);
                            ScrollArea::vertical()
                                .id_salt(("completion-documentation", selected, head))
                                .max_height(body.y)
                                .show(ui, |ui| {
                                    ui.set_width((body.x - 20.).max(1.));
                                    if !info.is_empty() {
                                        let title = declaration(
                                            ctx,
                                            info,
                                            &d.ext,
                                            fonts[0].clone(),
                                            p.list_fg,
                                        );
                                        ui.add(Label::new(title).wrap().selectable(false));
                                    }
                                    if !docs.is_empty() {
                                        ui.add(
                                            Label::new(
                                                RichText::new(docs).size(13.).color(p.list_fg),
                                            )
                                            .wrap()
                                            .selectable(false),
                                        );
                                    }
                                    if info.is_empty() && docs.is_empty() {
                                        ui.weak(if loading {
                                            "Loading details…"
                                        } else {
                                            "No additional information"
                                        });
                                    }
                                });
                        });
                });
            }
        }
        self.suggest.details = details;
        if let Some(n) = picked {
            self.suggest.selected = n;
            self.accept_suggestion(ctx, ctx.input(|i| i.modifiers.shift));
        }
    }
}

pub(super) enum Help<'a> {
    Signature(&'a lsp::SignatureHelp),
    Hover {
        text: &'a str,
        ext: &'a str,
        verbosity: Option<lsp::Verbosity>,
    },
}
pub(super) struct HelpReply {
    pub rect: Rect,
    pub verbosity: Option<u8>,
    pub cycle: isize,
}

#[derive(Clone)]
struct Declaration {
    id: Id,
    styles: std::sync::Arc<Vec<syntax::LineStyles>>,
}
fn declaration(ctx: &Context, text: &str, ext: &str, font: FontId, fg: Color32) -> LayoutJob {
    let id = Id::new((theme::current_id(), ext, text));
    let cache = Id::new("declaration.colors");
    let styles = if let Some(found) = ctx
        .data(|d| d.get_temp::<Declaration>(cache))
        .filter(|entry| entry.id == id)
    {
        found.styles
    } else {
        let styles = std::sync::Arc::new(syntax::inline(ctx, text, ext));
        ctx.data_mut(|d| {
            d.insert_temp(
                cache,
                Declaration {
                    id,
                    styles: styles.clone(),
                },
            )
        });
        styles
    };
    let mut job = LayoutJob::default();
    let palette = theme::current();
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            job.append("\n", 0., TextFormat::simple(font.clone(), fg));
        }
        let mut start = 0;
        if let Some(style) = styles.get(n) {
            for &(end, color) in &style.spans {
                let Some(content) = line.get(start..end.min(line.len())) else {
                    break;
                };
                let tint = if palette.code.brackets.contains(&color) {
                    fg
                } else {
                    color
                };
                job.append(content, 0., TextFormat::simple(font.clone(), tint));
                start += content.len();
            }
        }
        if start < line.len() {
            job.append(&line[start..], 0., TextFormat::simple(font.clone(), fg));
        }
    }
    job
}
fn arguments(info: &lsp::Signature, font: FontId, p: LanguageColors) -> LayoutJob {
    let mut job = LayoutJob::default();
    if let Some(r) = &info.argument {
        for (text, tint) in [
            (&info.label[..r.start], p.fg),
            (&info.label[r.clone()], p.argument),
            (&info.label[r.end..], p.fg),
        ] {
            job.append(text, 0., TextFormat::simple(font.clone(), tint));
        }
    } else {
        job.append(&info.label, 0., TextFormat::simple(font, p.fg));
    }
    job
}
fn help_control(ui: &mut Ui, r: Rect, icon: &str, label: &str, enabled: bool) -> bool {
    let p = colors();
    let resp = ui.interact(
        r,
        ui.id().with(label),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if resp.hovered() && enabled {
        ui.painter().rect_filled(r, 3, p.hover);
    }
    ui.painter_at(r).text(
        r.center(),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(14.),
        if enabled {
            p.dim
        } else {
            p.dim.gamma_multiply(0.35)
        },
    );
    enabled
        && resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(label)
            .clicked()
}

pub(super) fn help_popup(
    ctx: &Context,
    id: Id,
    anchor: Rect,
    size: f32,
    help: Help<'_>,
) -> HelpReply {
    let p = tokens();
    let bounds = ctx.content_rect().shrink(4.);
    let signature = matches!(help, Help::Signature(_));
    let [code_font, _] = popup_fonts(ctx, size);
    let doc_font = FontId::proportional(size.clamp(12., 18.));
    let (mut job, doc, bg, fg, border, controls) = match &help {
        Help::Signature(help) => {
            let info = help.active();
            let parameter = if info.parameter.contains('—') {
                info.parameter.as_str()
            } else {
                ""
            };
            let doc = [parameter, &info.documentation]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            (
                arguments(info, code_font, p),
                doc,
                p.bg,
                p.fg,
                p.border,
                if help.items.len() > 1 { 46. } else { 0. },
            )
        }
        Help::Hover {
            text,
            ext,
            verbosity,
        } => {
            let (label, doc) = text
                .split_once("\n\n")
                .or_else(|| text.split_once('\n'))
                .unwrap_or((text, ""));
            let label = &label[..label.floor_char_boundary(4096.min(label.len()))];
            let rail = if verbosity.is_some_and(|v| v.more || v.less) {
                23.
            } else {
                0.
            };
            (
                declaration(ctx, label, ext, code_font, p.hover_text),
                doc.trim().chars().take(16384).collect(),
                p.hover,
                p.hover_text,
                p.hover_border,
                rail,
            )
        }
    };
    let padding = if signature { 6. } else { 9. };
    let extra = if signature { 0. } else { 22. };
    let room = (bounds.width() - controls - padding * 2. - extra).clamp(16., 690.);
    job.wrap.max_width = room;
    job.wrap.max_rows = 32;
    job.wrap.break_anywhere = true;
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, id));
    let code = painter.layout_job(job);
    let doc = (!doc.is_empty()).then(|| painter.layout(doc, doc_font, fg, room));
    let line = (size * 1.38).round();
    let code_h = (code.size().y + 8.).max(line + if signature { 9. } else { 10. });
    let doc_h = doc.as_ref().map_or(0., |d| {
        (d.size().y + if signature { 16. } else { 8. }).max(line + if signature { 16. } else { 7. })
    });
    let inner_width = code
        .size()
        .x
        .max(doc.as_ref().map_or(0., |d| d.size().x))
        .ceil()
        .max(48.);
    let width = inner_width + controls + padding * 2. + extra;
    let max_height = (anchor.top() - bounds.top())
        .max(bounds.bottom() - anchor.bottom())
        .clamp(40., 350.);
    let height = (code_h + doc_h + if signature { 1. } else { 0. })
        .max(if controls > 0. { 46. } else { 0. })
        .ceil()
        .min(max_height);
    let rect = place(bounds, anchor, vec2(width, height), true);
    let mut reply = HelpReply {
        rect,
        verbosity: None,
        cycle: 0,
    };
    area(id, rect).show(ctx, |ui| {
        surface(ui, bg, border).show(ui, |ui| {
            let inner = rect.shrink(1.);
            ui.set_min_size(inner.size());
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            if controls > 0. {
                let rail = Rect::from_min_size(inner.min, vec2(controls, inner.height()));
                ui.painter()
                    .vline(rail.right() - 1., rail.y_range(), Stroke::new(1f32, border));
                let button = |y| Rect::from_center_size(pos2(rail.center().x, y), vec2(18., 18.));
                match help {
                    Help::Hover {
                        verbosity: Some(v), ..
                    } => {
                        if help_control(
                            ui,
                            button(rail.bottom() - 18.),
                            icons::ADD,
                            "Increase Hover Verbosity",
                            v.more,
                        ) {
                            reply.verbosity = Some(v.level + 1);
                        }
                        if v.less
                            && v.level > 0
                            && help_control(
                                ui,
                                button(rail.bottom() - 36.),
                                "\u{eaf8}",
                                "Decrease Hover Verbosity",
                                true,
                            )
                        {
                            reply.verbosity = Some(v.level - 1);
                        }
                    }
                    Help::Signature(sig) => {
                        if help_control(
                            ui,
                            button(rail.top() + 10.),
                            icons::CHEVRON_UP,
                            "Previous Signature",
                            true,
                        ) {
                            reply.cycle = -1;
                        }
                        ui.painter().text(
                            rail.center(),
                            Align2::CENTER_CENTER,
                            format!("{}/{}", sig.selected + 1, sig.items.len()),
                            FontId::proportional(11.),
                            fg,
                        );
                        if help_control(
                            ui,
                            button(rail.bottom() - 10.),
                            icons::CHEVRON_DOWN,
                            "Next Signature",
                            true,
                        ) {
                            reply.cycle = 1;
                        }
                    }
                    _ => {}
                }
            }
            let mut list = inner;
            list.min.x = (list.min.x + controls).min(list.max.x);
            ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
                ui.set_clip_rect(list);
                floating_scroll(ui);
                ScrollArea::vertical()
                    .id_salt(id.with("body"))
                    .auto_shrink([false, true])
                    .max_height(list.height())
                    .show(ui, |ui| {
                        let label =
                            |ui: &mut Ui, g: &std::sync::Arc<egui::Galley>, h: f32, dy: f32| {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(list.width(), h), Sense::hover());
                                ui.painter().galley(
                                    r.left_center() + vec2(padding - 1., dy - g.size().y * 0.5),
                                    g.clone(),
                                    fg,
                                );
                            };
                        let inset = if signature { 1. } else { 2. };
                        label(ui, &code, code_h - 1., inset);
                        if let Some(doc) = &doc {
                            if signature {
                                ui.painter().hline(
                                    list.x_range(),
                                    ui.next_widget_position().y,
                                    Stroke::new(1f32, p.border.gamma_multiply(0.7)),
                                );
                            }
                            label(ui, doc, doc_h, -inset);
                        }
                    });
            });
        });
    });
    reply
}

impl App {
    pub fn language_popup(&mut self, ctx: &Context) {
        self.track_hints(ctx);
        let Some((ix, revision, head, info)) = &self.language.hover else {
            self.language.signature = None;
            self.language.verbosity = None;
            return;
        };
        let d = self.doc();
        let b = &d.b;
        if *ix != self.current()
            || *revision != b.revision
            || *head != b.primary().head
            || self.welcome
            || self.provider.modal()
        {
            self.language.hover = None;
            self.language.signature = None;
            self.language.verbosity = None;
            return;
        }
        if self.palette.is_some() || self.themes.is_open() {
            return;
        }
        let (range, help) = if let Some(sig) = &self.language.signature {
            (*head..*head, Help::Signature(sig))
        } else {
            (
                symbol(d),
                Help::Hover {
                    text: info,
                    ext: &d.ext,
                    verbosity: self.language.verbosity,
                },
            )
        };
        let Some(anchor) = d.view.text_rect(range.start, range.end) else {
            return;
        };
        let reply = help_popup(ctx, Id::new("hover"), anchor, self.prefs.size, help);
        if reply.cycle != 0 {
            self.language.cycle_hints(reply.cycle);
            ctx.request_repaint();
        } else if let Some(level) = reply.verbosity {
            if self.language.verbosity.is_some_and(|v| v.extension) {
                self.extension_hover(*head, false, level);
                return;
            }
            let (row, column) = b.row_col(*head);
            let path = d.path.clone();
            if let Some(intelligence::Client::TypeScript(client)) = &self.language.client
                && let Some(path) = path
            {
                client.hover_at(&path, row, column, level);
            }
        }
    }
}

impl App {
    fn inline_toolbar(&mut self, ctx: &Context) {
        use Action::*;
        let Some(ghost) = self.inline_ghost(ctx) else {
            return;
        };
        if self.language.hover.is_some() || self.provider.modal() {
            return;
        }
        let Some(anchor) = self.doc().view.text_rect(ghost.head, ghost.head) else {
            return;
        };
        self.inline_shown();
        let doc = self.doc();
        let Some(pointer) = ctx.pointer_hover_pos() else {
            return;
        };
        let id = Id::new("inline-toolbar");
        let glyph = ctx.fonts_mut(|f| f.glyph_width(&FontId::monospace(self.prefs.size), 'M'));
        let on_text = ghost.lines.iter().enumerate().any(|(i, line)| {
            let x = if i == 0 {
                anchor.left()
            } else {
                doc.view.code.map_or(anchor.left(), |r| r.left())
            };
            Rect::from_min_size(
                pos2(x, anchor.top() + i as f32 * anchor.height()),
                vec2(glyph * line.chars().count() as f32, anchor.height()),
            )
            .expand(1.)
            .contains(pointer)
        });
        let screen = ctx.content_rect().shrink(4.);
        let location = place(screen, anchor, vec2(230., 28.), true);
        let retained = ctx
            .memory(|m| m.area_rect(id))
            .is_some_and(|rect| rect.expand(4.).contains(pointer) && rect.intersects(location));
        if !on_text && !retained {
            return;
        }
        let p = tokens();
        let (index, len) = self.inline_index();
        let mut action = None;
        area(id, location).show(ctx, |ui| {
            surface(ui, p.bg, p.border).show(ui, |ui| {
                let (r, _) =
                    ui.allocate_exact_size(location.size() - Vec2::splat(2.), Sense::hover());
                let bounds =
                    |x: f32, w: f32| Rect::from_min_size(r.min + vec2(x, 3.), vec2(w, 20.));
                if help_control(
                    ui,
                    bounds(3., 20.),
                    icons::CHEVRON_LEFT,
                    "Show Previous Inline Suggestion (Alt+[)",
                    len > 1,
                ) {
                    action = Some(InlinePrevious);
                }
                ui.painter_at(r).text(
                    bounds(23., 38.).center(),
                    Align2::CENTER_CENTER,
                    format!("{}/{}", index + 1, len),
                    FontId::proportional(11.),
                    p.fg,
                );
                if help_control(
                    ui,
                    bounds(61., 20.),
                    icons::CHEVRON_RIGHT,
                    "Show Next Inline Suggestion (Alt+])",
                    len > 1,
                ) {
                    action = Some(InlineNext);
                }
                ui.painter().vline(
                    r.left() + 84.,
                    bounds(0., 2.).y_range(),
                    Stroke::new(1f32, p.border),
                );
                for (i, (caption, tip, key)) in [
                    ("Accept", "Accept Inline Suggestion (Tab)", InlineAccept),
                    ("Word", "Accept Next Word (Ctrl+Right)", InlineWord),
                    ("Line", "Accept Next Line", InlineLine),
                ]
                .iter()
                .enumerate()
                {
                    let rect = match i {
                        0 => bounds(88., 45.),
                        1 => bounds(134., 38.),
                        _ => bounds(173., 29.),
                    };
                    let resp = ui
                        .interact(rect, id.with(i), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(*tip);
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, 3, colors().hover);
                    }
                    ui.painter_at(r).text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        *caption,
                        FontId::proportional(12.),
                        if i == 0 { colors().link } else { p.fg },
                    );
                    if resp.clicked() {
                        action = Some(*key);
                    }
                }
                if help_control(
                    ui,
                    bounds(204., 20.),
                    icons::CLOSE,
                    "Hide Inline Suggestion (Escape)",
                    true,
                ) {
                    action = Some(InlineHide);
                }
            });
        });
        if let Some(action) = action {
            self.inline_command(ctx, action);
        }
    }
}
