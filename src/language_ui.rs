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
    Rect::from_min_size(pos2(x.round(), y.round()), size)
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
fn detail(item: &lsp::Completion) -> &str {
    let s = item.detail.lines().next().unwrap_or("").trim();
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
    r: Rect,
    item: &lsp::Completion,
    active: bool,
    hovered: bool,
    prefix: &str,
    font: FontId,
    p: LanguageColors,
) {
    let paint = ui.painter_at(r);
    let fg = if active { p.selected_fg } else { p.list_fg };
    if active {
        paint.rect(
            r,
            4,
            p.selected,
            Stroke::new(1., p.outline),
            StrokeKind::Inside,
        );
    } else if hovered {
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
    let split = if item
        .label
        .get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    {
        prefix.len()
    } else {
        0
    };
    for (s, color) in [
        (&item.label[..split], if active { fg } else { p.highlight }),
        (&item.label[split..], fg),
    ] {
        label.append(
            s,
            0.,
            TextFormat {
                font_id: font.clone(),
                color,
                ..Default::default()
            },
        );
    }
    label.wrap.max_width = (r.width() - 36.).max(1.);
    label.wrap.max_rows = 1;
    let title = paint.layout_job(label);
    let point = r.left_center() + vec2(22., -title.rect.height() * 0.5);
    let left = point.x + title.rect.width() + 10.;
    paint.galley(point, title, fg);
    let info = detail(item);
    if active && left < r.right() - 30. && !info.is_empty() {
        let mut job = LayoutJob::simple_singleline(
            info.to_owned(),
            FontId::monospace((font.size * 0.85).round()),
            fg,
        );
        job.wrap.max_width = (r.right() - left - 14.).min(r.width() * 0.64);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = paint.layout_job(job);
        paint.galley(
            r.right_center() - vec2(g.size().x + 14., g.size().y * 0.5),
            g,
            fg,
        );
    }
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
        let mut picked = None;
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
                        let (r, resp) = ui.allocate_exact_size(vec2(width, row), Sense::click());
                        completion_row(
                            ui,
                            r,
                            item,
                            n == selected,
                            resp.hovered(),
                            &prefix,
                            FontId::monospace(self.prefs.size),
                            p,
                        );
                        if resp.clicked() {
                            picked = Some(n);
                        }
                    }
                });
                let top = (view.state.offset.y / row).round() as usize;
                ctx.data_mut(|d| d.insert_temp(key, (id.0, id.1, id.2, selected, top)));
            });
        });
        if self.suggest.details {
            let item = &self.suggest.items[selected];
            let docs = &item.documentation;
            let info = detail(item);
            let room = (screen.right() - rect.right()).max(rect.left() - screen.left());
            let w = (room - 3.).clamp(80., 350.);
            let h = rect.height().clamp(74., 280.).min(screen.height());
            let x = if screen.right() - rect.right() >= w {
                rect.right() + 2.
            } else {
                (rect.left() - w - 2.).max(screen.left())
            };
            let y = rect.top().min(screen.bottom() - h);
            area(
                Id::new("suggest-details"),
                Rect::from_min_size(pos2(x, y), vec2(w, h)),
            )
            .show(ctx, |ui| {
                surface(ui, p.list_bg, p.list_border)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.set_width((w - 18.).max(1.));
                        floating_scroll(ui);
                        ScrollArea::vertical()
                            .max_height((h - 18.).max(1.))
                            .show(ui, |ui| {
                                if !info.is_empty() {
                                    ui.add(
                                        Label::new(
                                            RichText::new(info).monospace().color(p.list_fg),
                                        )
                                        .wrap(),
                                    );
                                }
                                if !docs.is_empty() {
                                    ui.add(Label::new(RichText::new(docs).color(p.list_fg)).wrap());
                                }
                                if info.is_empty() && docs.is_empty() {
                                    ui.weak("No additional information");
                                }
                            });
                    });
            });
        }
        if let Some(n) = picked {
            self.suggest.selected = n;
            self.accept_suggestion(ctx, ctx.input(|i| i.modifiers.shift));
        }
    }
}
