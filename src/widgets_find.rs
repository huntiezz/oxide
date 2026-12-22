//! The Find control overlays the editor just below the breadcrumbs. Changing
//! the query or expanding Replace never moves the underlying document.
use super::*;
use icons as i;
use std::ops::Range;

fn icon(ui: &mut Ui, point: Pos2, text: &str, tip: &str, selected: bool, enabled: bool) -> bool {
    let area = Rect::from_center_size(point, vec2(21., 21.));
    let resp = ui.interact(
        area,
        ui.id().with(tip),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, tip));
    let (hover, press) = button_motion(ui, &resp);
    let p = ui.painter();
    if selected {
        p.rect(
            area.shrink(press),
            4,
            colors().select,
            Stroke::new(1f32, colors().focus),
            StrokeKind::Inside,
        );
    } else if enabled && hover > 0. {
        p.rect_filled(area.shrink(press), 4, colors().hover.gamma_multiply(hover));
    }
    let ink = if !enabled {
        colors().dim.gamma_multiply(0.5)
    } else if selected {
        colors().strong
    } else {
        colors().text
    };
    p.text(
        point + vec2(0., press * 0.55),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(16.),
        ink,
    );
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.on_hover_text(tip).clicked() && enabled
}

fn input(
    ui: &mut Ui,
    rect: Rect,
    prompt: &str,
    text: &mut String,
    focus: bool,
    buttons: f32,
) -> Response {
    let id = ui.id().with(prompt);
    let border = if focus || ui.memory(|m| m.has_focus(id)) {
        colors().focus
    } else {
        colors().input_edge
    };
    ui.painter().rect(
        rect,
        4,
        colors().input_bg,
        Stroke::new(1f32, border),
        StrokeKind::Inside,
    );
    let mut field = rect.shrink2(vec2(7., 0.));
    field.max.x = (field.right() - buttons).max(field.left() + 1.);
    let r = ui.put(
        field,
        TextEdit::singleline(text)
            .id(id)
            .font(FontId::proportional(13.))
            .desired_width(field.width())
            .clip_text(true)
            .frame(false)
            .vertical_align(Align::Center)
            .margin(Margin::ZERO)
            .hint_text(RichText::new(prompt).color(colors().dim.gamma_multiply(0.7))),
    );
    if focus {
        r.request_focus();
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(text.chars().count()),
            )));
        state.store(ui.ctx(), id);
    }
    r
}

fn preserve(value: String, original: &str) -> String {
    let cased = |c: &char| c.is_uppercase() || c.is_lowercase();
    let mut letters = original.chars().filter(cased);
    let Some(first) = letters.next() else {
        return value;
    };
    if first.is_uppercase() && letters.clone().all(char::is_uppercase) {
        value.to_uppercase()
    } else if first.is_lowercase() && letters.clone().all(char::is_lowercase) {
        value.to_lowercase()
    } else if let Some(head) = value.chars().next() {
        let mut new = if first.is_uppercase() {
            head.to_uppercase().collect::<String>()
        } else {
            head.to_lowercase().collect()
        };
        new.push_str(&value[head.len_utf8()..]);
        new
    } else {
        value
    }
}

// Captures must see the surrounding text for anchors, line breaks and word
// boundaries. Replace only the exact ranges still visible in this search.
fn edits(
    b: &buffer::Buffer,
    q: &Query,
    template: &str,
    keep_case: bool,
    ranges: &[Range<usize>],
) -> Option<Vec<(Range<usize>, String)>> {
    let pattern = buffer::Buffer::pattern(&q.text, q.case, q.regex)?;
    let source = b.text();
    let mut result = Vec::new();
    for span in ranges {
        if span.end > b.len() || span.start > span.end {
            return None;
        }
        let (start, end) = (
            b.rope.char_to_byte(span.start),
            b.rope.char_to_byte(span.end),
        );
        let caps = pattern.captures_at(&source, start)?;
        let matched = caps.get(0)?;
        if matched.range() != (start..end) {
            return None;
        }
        let mut text = String::new();
        if q.regex {
            buffer::expand_replacement(template, &caps, &mut text);
        } else {
            text.push_str(template);
        }
        if keep_case {
            text = preserve(text, matched.as_str());
        }
        result.push((span.clone(), text));
    }
    Some(result)
}

impl App {
    fn refresh_find(&mut self) {
        let key = (self.current(), self.doc().b.revision);
        if self.find.source == Some(key) {
            return;
        }
        let q = &self.find.q;
        let mut found = self.doc().b.find_all(&q.text, q.case, q.word, q.regex);
        if let Some((ix, revision, scope)) = &self.find.scope {
            found.retain(|span| {
                (*ix, *revision) == key && span.start >= scope.start && span.end <= scope.end
            });
        }
        self.find.results = found;
        self.find.source = Some(key);
    }
    pub(super) fn find_next(&mut self, back: bool) {
        self.refresh_find();
        let found = &self.find.results;
        if found.is_empty() {
            return;
        }
        let c = self.doc().b.primary();
        let next = if back {
            found
                .partition_point(|r| r.start < c.start())
                .checked_sub(1)
                .unwrap_or(found.len() - 1)
        } else {
            found.partition_point(|r| {
                r.start < c.end() || (r.start == c.start() && (r.is_empty() || !c.is_empty()))
            }) % found.len()
        };
        let r = found[next].clone();
        self.doc_mut().b.select(r.start, r.end);
        self.doc_mut().view.reveal = true;
    }

    fn replace_find(&mut self, all: bool) {
        self.refresh_find();
        let ix = self.current();
        let d = &mut self.docs[ix];
        if d.b.read_only || self.find.results.is_empty() {
            return;
        }
        let q = &self.find.q;
        let c = d.b.primary();
        let selection = c.start()..c.end();
        if !all && !self.find.results.contains(&selection) {
            self.find_next(false);
            return;
        }
        let before = d.b.len();
        let count = if self.find.scope.is_none() && !self.find.preserve_case {
            if all {
                d.b.replace_all(&q.text, &self.find.value, q.case, q.word, q.regex)
            } else {
                usize::from(d.b.replace_match(
                    selection,
                    &q.text,
                    &self.find.value,
                    q.case,
                    q.regex,
                ))
            }
        } else {
            let ranges = if all {
                self.find.results.as_slice()
            } else {
                std::slice::from_ref(&selection)
            };
            let Some(changes) = edits(&d.b, q, &self.find.value, self.find.preserve_case, ranges)
            else {
                return;
            };
            if !d.b.replace_ranges(changes) {
                return;
            }
            ranges.len()
        };
        if let Some((_, version, scope)) = &mut self.find.scope {
            scope.end = scope.end.saturating_add(d.b.len()).saturating_sub(before);
            *version = d.b.revision;
            self.find.candidate = self.find.scope.clone();
        }
        self.find.source = None;
        self.refresh_find();
        if all {
            self.notice(format!("Replaced {count} matches"));
        } else {
            self.find_next(false);
        }
    }

    pub(super) fn find_widget(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        let gap = if self
            .prefs
            .languages
            .rules(self.doc())
            .and_then(|p| p.minimap)
            .unwrap_or(self.prefs.minimap)
            && area.width() > 635.
        {
            148.
        } else {
            24.
        };
        let w = (area.width() - gap - 5.).clamp(128., 420.);
        let at = pos2((area.right() - gap - w).max(area.left()), area.top() + 4.);
        let ctx = ui.ctx().clone();
        Area::new(Id::new("editor-find"))
            .fixed_pos(at)
            .order(Order::Foreground)
            .constrain_to(area)
            .movable(false)
            .interactable(true)
            .show(&ctx, |ui| {
                let h = if self.find.replace { 62. } else { 33. };
                let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                ui.set_clip_rect(r.intersect(area).expand(1.));
                ui.painter().rect(
                    r,
                    8,
                    colors().tab_inactive,
                    Stroke::new(1f32, colors().rule),
                    StrokeKind::Inside,
                );
                let cy = r.top() + 16.5;
                let x = r.left();
                if icon(
                    ui,
                    pos2(x + 14., cy),
                    if self.find.replace {
                        i::CHEVRON_DOWN
                    } else {
                        i::CHEVRON_RIGHT
                    },
                    "Toggle Replace",
                    false,
                    true,
                ) {
                    self.find.replace = !self.find.replace;
                }
                let full = w >= 338.;
                let count_width = if full { 75. } else { 0. };
                let selected = w >= 262.;
                let flag_width = if w >= 302. { 66. } else { 0. };
                let nav = if w >= 212. { 50. } else { 0. };
                let field = Rect::from_min_max(
                    pos2(x + 28., r.top() + 4.),
                    pos2(
                        r.right() - 26. - nav - count_width - if selected { 25. } else { 0. },
                        r.top() + 29.,
                    ),
                );
                let focus = std::mem::take(&mut self.find.q.focus);
                let query = input(ui, field, "Find", &mut self.find.q.text, focus, flag_width);
                let enter = query.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter));
                if enter {
                    query.request_focus();
                }
                let mut changed = query.changed();
                let q = &mut self.find.q;
                for (dx, flag, glyph, tip, key) in [
                    (
                        56.,
                        &mut q.case,
                        i::CASE_SENSITIVE,
                        "Match Case  Alt+C",
                        Key::C,
                    ),
                    (
                        34.,
                        &mut q.word,
                        i::WHOLE_WORD,
                        "Match Whole Word  Alt+W",
                        Key::W,
                    ),
                    (
                        12.,
                        &mut q.regex,
                        i::REGEX,
                        "Use Regular Expression  Alt+R",
                        Key::R,
                    ),
                ] {
                    if (flag_width > 0.
                        && icon(ui, pos2(field.right() - dx, cy), glyph, tip, *flag, true))
                        || (query.has_focus()
                            && ctx.input(|i| i.modifiers.alt && i.key_pressed(key)))
                    {
                        *flag = !*flag;
                        changed = true;
                        query.request_focus();
                    }
                }
                if changed {
                    self.find.source = None;
                }
                self.refresh_find();
                let c = self.doc().b.primary();
                let index = self.find.results.partition_point(|r| r.start <= c.start());
                let total = self.find.results.len();
                if full {
                    let text = if total == 0 {
                        "No results".to_owned()
                    } else {
                        format!("{index} of {total}")
                    };
                    let bound = Rect::from_min_max(
                        field.right_top(),
                        pos2(field.right() + count_width, field.bottom()),
                    );
                    ui.painter_at(bound).text(
                        pos2(field.right() + 5., cy),
                        Align2::LEFT_CENTER,
                        text,
                        FontId::proportional(12.),
                        if total == 0 && !self.find.q.text.is_empty() {
                            colors().red
                        } else {
                            colors().text
                        },
                    );
                }
                let right = r.right() - 16.;
                let prev = right - if selected { 75. } else { 50. };
                let backward = nav > 0.
                    && icon(
                        ui,
                        pos2(prev, cy),
                        i::ARROW_UP,
                        "Previous Match  Shift+F3",
                        false,
                        total != 0,
                    );
                let forward = nav > 0.
                    && icon(
                        ui,
                        pos2(prev + 25., cy),
                        i::ARROW_DOWN,
                        "Next Match  F3",
                        false,
                        total != 0,
                    );
                if selected
                    && icon(
                        ui,
                        pos2(right - 25., cy),
                        i::LIST_SELECTION,
                        "Find in Selection",
                        self.find.scope.is_some(),
                        true,
                    )
                {
                    if self.find.scope.is_some() {
                        self.find.scope = None;
                    } else {
                        let d = self.doc();
                        let origin = (self.current(), d.b.revision);
                        self.find.scope = self
                            .find
                            .candidate
                            .clone()
                            .filter(|(ix, rev, _)| (*ix, *rev) == origin)
                            .or_else(|| {
                                (!c.is_empty()).then_some((origin.0, origin.1, c.start()..c.end()))
                            });
                        if self.find.scope.is_none() {
                            self.notice("Select a range of text to search within it.");
                        }
                    }
                    self.find.source = None;
                    self.refresh_find();
                }
                if icon(ui, pos2(right, cy), i::CLOSE, "Close  Esc", false, true) {
                    self.find.visible = false;
                    self.find.scope = None;
                    clear_focus(&ctx);
                }
                if backward || (enter && ctx.input(|i| i.modifiers.shift)) {
                    self.find_next(true);
                } else if forward
                    || enter
                    || (changed && !self.find.results.contains(&(c.start()..c.end())))
                {
                    self.find_next(false);
                }
                if self.find.replace && h > 33. {
                    let field = field.translate(vec2(0., 29.));
                    let cy = field.center().y;
                    let show_case = field.width() > 80.;
                    let replacement = input(
                        ui,
                        field,
                        "Replace",
                        &mut self.find.value,
                        false,
                        if show_case { 22. } else { 0. },
                    );
                    if show_case
                        && icon(
                            ui,
                            pos2(field.right() - 12., cy),
                            i::PRESERVE_CASE,
                            "Preserve Case",
                            self.find.preserve_case,
                            true,
                        )
                    {
                        self.find.preserve_case = !self.find.preserve_case;
                    }
                    let enabled = total > 0 && !self.doc().b.read_only;
                    let submit =
                        replacement.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter));
                    if submit {
                        replacement.request_focus();
                    }
                    let one = icon(
                        ui,
                        pos2(field.right() + 15., cy),
                        i::REPLACE,
                        "Replace  Enter",
                        false,
                        enabled,
                    );
                    let all = icon(
                        ui,
                        pos2(field.right() + 40., cy),
                        i::REPLACE_ALL,
                        "Replace All  Ctrl+Alt+Enter",
                        false,
                        enabled,
                    );
                    if one || all || submit {
                        self.replace_find(
                            all || submit && ctx.input(|i| i.modifiers.command && i.modifiers.alt),
                        );
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replace_occurrences_in_selection_preserves_case_and_regex_context() {
        let mut b = buffer::Buffer::new("🦀ONE one One  One\none");
        let q = Query {
            text: r"(one)".to_string(),
            regex: true,
            ..Default::default()
        };
        let found = b.find_all(&q.text, false, false, true);
        let changes = edits(&b, &q, "Two", true, &found[..3]).unwrap();
        assert!(b.replace_ranges(changes));
        assert_eq!(b.text(), "🦀TWO two Two  One\none");
        b.undo();
        assert_eq!(b.text(), "🦀ONE one One  One\none");
        assert!(edits(&b, &q, "not a match", false, &[0..3, 5..7]).is_none());
    }
}
