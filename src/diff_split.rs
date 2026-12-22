//! Two-pane diff viewer. A single vertical viewport owns both sides to
//! keep long runs of additions and deletions aligned when scrolling.
use super::*;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line {
    pair: [Option<usize>; 2],
    change: Option<usize>,
}
#[derive(Default)]
pub(super) struct Split {
    data: Vec<Line>,
    jumps: Vec<usize>,
    pub(super) ratio: f32,
    x: [f32; 2],
    expanded: bool,
    pub path: Option<PathBuf>,
    pub open_file: bool,
}

fn combine(rows: &[Row]) -> (Vec<Line>, Vec<usize>) {
    let mut out = Vec::new();
    let mut jumps = Vec::new();
    let mut previous = false;
    for &row in rows {
        if let Row::Context(a, b) = row {
            out.push(Line {
                pair: [Some(a), Some(b)],
                change: None,
            });
            previous = false;
            continue;
        }
        if !previous {
            jumps.push(out.len());
            previous = true;
        }
        let pair = match row {
            Row::Removed(a, b) => [Some(a), b],
            Row::Inserted(_, Some(_)) => continue,
            Row::Inserted(b, None) => [None, Some(b)],
            Row::Context(..) => unreachable!(),
        };
        out.push(Line {
            pair,
            change: Some(jumps.len() - 1),
        });
    }
    (out, jumps)
}

fn baseline(r: Rect, g: &Galley, size: f32) -> f32 {
    let Some(row) = g.rows.first() else {
        return r.top();
    };
    let Some(first) = row.glyphs.first() else {
        return r.top();
    };
    r.top() + (r.height() * 0.5 + size * 0.32).round() - row.pos.y - first.pos.y
}

fn snippet(
    diff: &Diff,
    side: usize,
    line: usize,
    peer: Option<usize>,
    size: f32,
    tab: usize,
) -> egui::text::LayoutJob {
    let source = source_line(&diff.text[side], line);
    let emphasis =
        peer.map(|other| changed_bytes(&source, &source_line(&diff.text[1 - side], other)));
    let accent = if side == 0 {
        colors().diff_removed_text
    } else {
        colors().diff_added_text
    };
    let mut job = egui::text::LayoutJob::default();
    let mut from = 0;
    let mut col = 0;
    let spans = diff.syntax[side].spans(line, &source);
    for (end, fg) in spans
        .iter()
        .copied()
        .chain([(source.len(), colors().editor_fg)])
    {
        let end = end.min(source.len());
        if !source.is_char_boundary(end) {
            continue;
        }
        while from < end {
            let mut to = end;
            let mut f = TextFormat::simple(FontId::monospace(size), fg);
            if let Some(range) = &emphasis {
                if from < range.start {
                    to = to.min(range.start)
                } else if from < range.end {
                    f.background = accent;
                    to = to.min(range.end);
                }
            }
            let part = &source[from..to];
            if part.contains('\t') {
                let mut adjusted = String::new();
                for c in part.chars() {
                    if c == '\t' {
                        let amount = tab - col % tab;
                        adjusted.extend(std::iter::repeat_n(' ', amount));
                        col += amount;
                    } else {
                        adjusted.push(c);
                        col += 1;
                    }
                }
                job.append(&adjusted, 0., f);
            } else {
                col += part.chars().count();
                job.append(part, 0., f);
            }
            from = to;
        }
    }
    job
}

impl Diff {
    pub(crate) fn path(&self) -> Option<&std::path::Path> {
        self.split.path.as_deref()
    }
    pub(crate) fn take_file(&mut self) -> Option<PathBuf> {
        if std::mem::take(&mut self.split.open_file) {
            self.split.path.clone()
        } else {
            None
        }
    }
    pub(crate) fn jump(&mut self, delta: isize) {
        let count = self.changes.len();
        if count > 0 {
            self.current = (self.current as isize + delta).rem_euclid(count as isize) as usize;
            self.reveal = true;
        }
    }
    pub(crate) fn toggle_split(&mut self) {
        if !self.split.expanded && self.split.data.is_empty() {
            (self.split.data, self.split.jumps) = combine(&self.rows);
        }
        if self.split.ratio == 0. {
            self.split.ratio = 0.5;
        }
        self.split.expanded = !self.split.expanded;
        self.reveal = true;
    }
    pub(crate) fn tools(&mut self, ui: &mut Ui) {
        if self.path().is_some() && btn(ui, icons::GO_TO_FILE, "Open File") {
            self.split.open_file = true;
        }
        if btn(ui, icons::ARROW_UP, "Previous Change  Shift+F7") {
            self.jump(-1)
        }
        if btn(ui, icons::ARROW_DOWN, "Next Change  F7") {
            self.jump(1)
        }
        if btn(
            ui,
            if self.split.expanded {
                icons::DIFF
            } else {
                icons::SPLIT_HORIZONTAL
            },
            if self.split.expanded {
                "Switch to Inline View"
            } else {
                "Switch to Side by Side View"
            },
        ) {
            self.toggle_split();
        }
    }
    pub(crate) fn show_sized(&mut self, ui: &mut Ui, size: f32, tab: usize) -> bool {
        if !self.split.expanded || ui.available_width() < 545. {
            return self.show(ui);
        }
        let mut r = ui.available_rect_before_wrap();
        let top = Rect::from_min_size(r.min, vec2(r.width(), 22.));
        let p = ui.painter_at(top);
        p.rect_filled(top, 0, colors().bg);
        let mut x = top.left() + 16.;
        if let Some(path) = self.path() {
            if let Some(folder) = path.parent().and_then(|d| d.file_name()) {
                let rect = p.text(
                    pos2(x, top.center().y),
                    Align2::LEFT_CENTER,
                    folder.to_string_lossy(),
                    FontId::proportional(13.),
                    colors().dim,
                );
                p.text(
                    rect.right_center() + vec2(8., 0.),
                    Align2::CENTER_CENTER,
                    icons::CHEVRON_RIGHT,
                    FontId::proportional(14.),
                    colors().dim,
                );
                x = rect.right() + 18.;
            }
            crate::material::paint_file(&p, pos2(x + 8., top.center().y), path, 16.);
            let rect = p.text(
                pos2(x + 20., top.center().y),
                Align2::LEFT_CENTER,
                crate::name(path),
                FontId::proportional(13.),
                colors().dim,
            );
            p.text(
                rect.right_center() + vec2(8., 0.),
                Align2::CENTER_CENTER,
                icons::CHEVRON_RIGHT,
                FontId::proportional(14.),
                colors().dim,
            );
            p.text(
                rect.right_center() + vec2(19., 0.),
                Align2::LEFT_CENTER,
                "…",
                FontId::proportional(12.),
                colors().dim,
            );
        } else {
            p.text(
                pos2(x, top.center().y),
                Align2::LEFT_CENTER,
                self.comparison_label,
                FontId::proportional(12.),
                colors().dim,
            );
        }
        if self.changes.is_empty() || !self.format_change.is_empty() {
            p.text(
                top.right_center() - vec2(10., 0.),
                Align2::RIGHT_CENTER,
                if self.format_change.is_empty() {
                    "No changes"
                } else {
                    &self.format_change
                },
                FontId::proportional(12.),
                colors().dim,
            );
        }
        let info = ui.interact(top, ui.make_persistent_id("diff-crumb"), Sense::click());
        info.on_hover_text(format!(
            "{}    +{}  −{}",
            self.comparison_label, self.added, self.removed
        ));
        r.min.y = top.bottom();
        ui.painter().rect_filled(r, 0, colors().bg);
        let h = (size * 1.35).round().max(14.);
        let cw = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(size), '0'));
        let tab = tab.clamp(1, 16);
        let bar = Rect::from_min_max(pos2(r.right() - 30., r.top()), r.max);
        if r.height() < 1. {
            return false;
        }
        let width = (r.width() - 66.).max(1.);
        let center = (r.left() + self.split.ratio.clamp(0.25, 0.75) * width).round();
        let divider = Rect::from_center_size(pos2(center, r.center().y), vec2(6., r.height()));
        let sash = ui
            .interact(
                divider,
                ui.make_persistent_id("diff-sash"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        if sash.double_clicked() {
            self.split.ratio = 0.5
        } else if sash.dragged()
            && let Some(at) = sash.interact_pointer_pos()
        {
            self.split.ratio = ((at.x - r.left()) / width).clamp(0.25, 0.75);
        }
        let left = Rect::from_min_max(r.min, pos2(center - 19., r.bottom()));
        let right = Rect::from_min_max(pos2(center + 18., r.top()), pos2(bar.left(), r.bottom()));
        let panels = [left, right];
        let count = self.split.data.len();
        let viewport = Rect::from_min_max(r.min, pos2(bar.left(), r.bottom()));
        let extra = (viewport.height() / h).ceil() as usize + 1;
        let scroll_height = ((count + extra) as f32 * h).max(h);
        let limit = (scroll_height - viewport.height()).max(0.);
        let rail_id = ui.make_persistent_id("diff-nav");
        let nav = ui
            .interact(bar, rail_id, Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand);
        let mut scroll = ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt(("side-diff", &self.title))
            .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden);
        if let Some(index) = self.split.jumps.get(self.current)
            && self.reveal
        {
            scroll = scroll.vertical_scroll_offset(
                (*index as f32 * h - viewport.height() * 0.34).clamp(0., limit),
            );
        }
        self.reveal = false;
        if (nav.clicked() || nav.dragged())
            && let Some(point) = nav.interact_pointer_pos()
        {
            scroll = scroll.vertical_scroll_offset(
                ((point.y - bar.top()) / bar.height().max(1.) * scroll_height
                    - viewport.height() * 0.5)
                    .clamp(0., limit),
            );
        }
        for (i, panel) in panels.iter().enumerate() {
            if ui.rect_contains_pointer(*panel) {
                let dx = ui.input(|s| s.smooth_scroll_delta.x);
                self.split.x[i] = (self.split.x[i] - dx).clamp(0., 32000.);
            }
        }
        let mut offset = 0.;
        let mut max_x = [0.0_f32; 2];
        ui.scope_builder(UiBuilder::new().max_rect(viewport), |ui| {
            ui.set_clip_rect(viewport.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let out = scroll.show_rows(ui, h, count + extra, |ui, range| {
                let visible = range.start.min(count)..range.end.min(count);
                for side in 0..2 {
                    let mut lines = self.split.data[visible.clone()]
                        .iter()
                        .filter_map(|row| row.pair[side]);
                    if let Some(first) = lines.next() {
                        let last = lines.next_back().unwrap_or(first);
                        self.syntax[side].update(
                            ui.ctx(),
                            &self.text[side],
                            0,
                            &self.ext,
                            first..last + 1,
                        );
                    }
                }
                for n in range {
                    let (line_rect, _) =
                        ui.allocate_exact_size(vec2(viewport.width(), h), Sense::hover());
                    let Some(line) = self.split.data.get(n).copied() else {
                        continue;
                    };
                    for side in 0..2 {
                        let pane = panels[side];
                        let gutter = (self.text[side].len_lines().ilog10() + 1).max(3) as f32;
                        let code_x = pane.left() + h + (gutter * cw).round() + 15.;
                        let row = Rect::from_min_max(
                            pos2(pane.left(), line_rect.top()),
                            pos2(pane.right(), line_rect.bottom()),
                        );
                        let code = Rect::from_min_max(pos2(code_x, row.top()), row.max);
                        let p = ui.painter_at(pane);
                        let Some(id) = line.pair[side] else {
                            let stripes = p.with_clip_rect(code);
                            let mut x = code.left() - h;
                            while x < code.right() {
                                stripes.line_segment(
                                    [pos2(x, code.bottom()), pos2(x + h, code.top())],
                                    Stroke::new(1.0_f32, colors().line),
                                );
                                x += 6.;
                            }
                            continue;
                        };
                        let current = line.change == Some(self.current);
                        let number = (id + 1).to_string();
                        let number_color = if current {
                            colors().active_number
                        } else {
                            colors().line_number
                        };
                        let num = p.layout_no_wrap(number, FontId::monospace(size), number_color);
                        p.galley(
                            pos2(code.left() - 15. - num.size().x, baseline(row, &num, size)),
                            num,
                            number_color,
                        );
                        let peer = if line.change.is_some() {
                            let (sign, bg) = if side == 0 {
                                ("−", colors().diff_removed)
                            } else {
                                ("+", colors().diff_added)
                            };
                            p.rect_filled(code, 0, bg);
                            p.text(
                                pos2(code_x - 10., row.center().y),
                                Align2::CENTER_CENTER,
                                sign,
                                FontId::monospace(size),
                                colors().text,
                            );
                            line.pair[1 - side]
                        } else {
                            None
                        };
                        let job = snippet(self, side, id, peer, size, tab);
                        let indent = job
                            .text
                            .as_bytes()
                            .iter()
                            .take_while(|&&b| b == b' ')
                            .count();
                        let g = ui.fonts_mut(|f| f.layout_job(job));
                        let origin =
                            pos2(code.left() - self.split.x[side], baseline(row, &g, size));
                        max_x[side] = max_x[side].max(g.size().x - code.width() + 10.);
                        let label = p.with_clip_rect(code);
                        for level in 0..(indent / tab).min(60) {
                            label.vline(
                                origin.x + level as f32 * tab as f32 * cw,
                                row.y_range(),
                                Stroke::new(1.0_f32, colors().indent),
                            );
                        }
                        label.galley(origin, g, colors().editor_fg);
                        let hit = ui.interact(
                            row,
                            ui.make_persistent_id(("diff-line", side, id)),
                            Sense::click(),
                        );
                        let original = &self.text[side];
                        hit.context_menu(|ui| {
                            if ui.button("Copy Line").clicked() {
                                ui.ctx().copy_text(source_line(original, id));
                                ui.close()
                            }
                            if ui.button("Copy File Contents").clicked() {
                                ui.ctx().copy_text(original.to_string());
                                ui.close()
                            }
                        });
                        if hit.clicked()
                            && let Some(n) = line.change
                        {
                            self.current = n;
                        }
                        if hit.double_clicked() && side == 1 && self.split.path.is_some() {
                            self.split.open_file = true;
                        }
                    }
                    if line.change.is_some()
                        && line.change != n.checked_sub(1).and_then(|j| self.split.data[j].change)
                    {
                        let action = Rect::from_center_size(
                            pos2(center, line_rect.center().y),
                            vec2(20., h),
                        );
                        let pick = ui
                            .interact(action, ui.make_persistent_id(("hunk", n)), Sense::click())
                            .on_hover_text(if line.pair[0].is_some() {
                                "Copy Original Lines"
                            } else {
                                "Copy Added Lines"
                            });
                        ui.painter().rect_filled(
                            action,
                            4,
                            if pick.hovered() {
                                colors().active
                            } else {
                                colors().hover
                            },
                        );
                        ui.painter().text(
                            action.center(),
                            Align2::CENTER_CENTER,
                            icons::COPY,
                            FontId::proportional(14.),
                            colors().text,
                        );
                        if pick.clicked() {
                            let mut text = String::new();
                            for l in self.split.data[n..]
                                .iter()
                                .take_while(|l| l.change == line.change)
                            {
                                let source = usize::from(line.pair[0].is_none());
                                if let Some(old) = l.pair[source] {
                                    text.push_str(&self.text[source].line(old).to_string());
                                }
                            }
                            ui.ctx().copy_text(text);
                        }
                    }
                }
            });
            offset = out.state.offset.y;
        });
        for (x, max) in self.split.x.iter_mut().zip(max_x) {
            *x = x.min(max);
        }
        let p = ui.painter_at(r);
        for x in [left.right(), right.left(), bar.left()] {
            p.vline(
                x,
                r.y_range(),
                Stroke::new(
                    1.0_f32,
                    if sash.hovered() || sash.dragged() {
                        colors().focus
                    } else {
                        colors().line
                    },
                ),
            );
        }
        let thumb_h = (bar.height() * bar.height() / scroll_height)
            .clamp(12_f32.min(bar.height()), bar.height());
        let y = bar.top() + offset / limit.max(1.) * (bar.height() - thumb_h);
        let thumb = Rect::from_min_size(pos2(bar.left(), y), vec2(bar.width(), thumb_h));
        p.rect_filled(
            thumb,
            0,
            if nav.hovered() {
                colors().scrollbar_hover
            } else {
                colors().scrollbar
            },
        );
        for &idx in &self.split.jumps {
            let y = bar.top() + idx as f32 * h / scroll_height * bar.height();
            let pair = self.split.data[idx].pair;
            for (side, slot) in pair.iter().enumerate() {
                if slot.is_some() {
                    p.rect_filled(
                        Rect::from_min_size(
                            pos2(bar.left() + side as f32 * 15., y),
                            vec2(15., (bar.height() * h / scroll_height).max(3.)),
                        ),
                        0,
                        if side == 0 {
                            colors().red.gamma_multiply(0.55)
                        } else {
                            colors().green.gamma_multiply(0.55)
                        },
                    );
                }
            }
        }
        ui.advance_cursor_after_rect(r);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aligns_unequal_replacements_and_keeps_navigation_in_sync() {
        let a = Doc::new("a.rs".into(), "A\nB\nC\nD\nE\nF\n", None);
        let b = Doc::new("a.rs".into(), "A\nb\nD\ne\nf\nF\nG", None);
        let mut diff = Diff::git(&b, a, false, PathBuf::from("a.rs")).unwrap();
        let (rows, hunks) = combine(&diff.rows);
        assert_eq!(hunks, vec![1, 4, 7]);
        assert_eq!(rows[1].pair, [Some(1), Some(1)]);
        assert_eq!(rows[2].pair, [Some(2), None]);
        assert_eq!(rows[5].pair, [None, Some(4)]);
        assert_eq!(rows[7].pair, [None, Some(6)]);
        diff.jump(-1);
        assert_eq!(diff.current, 2);
        diff.toggle_split();
        diff.toggle_split();
        assert_eq!(diff.split.jumps[diff.current], 7);
        let context = egui::Context::default();
        chrome(&context);
        for (width, height) in [(1120., 670.), (300., 220.), (780., 310.)] {
            let _ = context.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        assert!(!diff.show_sized(ui, 14., 4));
                    });
                },
            );
        }
    }
}
