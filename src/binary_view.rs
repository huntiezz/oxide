use super::*;
use Action::*;
use icons as i;
const FILE: &str = "\u{eae8}";
const ZIP: &str = "\u{eaef}";
const COPY: &str = "\u{ebcc}";
const INSPECT: &str = "\u{ebd1}";
const GOTO: &str = "\u{ebf8}";
const LOCK: &str = "\u{ea75}";

fn choice(ui: &mut Ui, label: &str, tip: &str, selected: bool) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.into(),
        FontId::proportional(13.),
        if selected {
            colors().strong
        } else {
            colors().text
        },
    );
    let (r, response) = ui.allocate_exact_size(vec2(galley.size().x + 17., 23.), Sense::click());
    let (hover, press) = button_motion(ui, &response);
    let fill = if selected {
        colors().active
    } else {
        colors().hover.gamma_multiply(hover)
    };
    ui.painter().rect_filled(r.shrink(press), 4, fill);
    if selected {
        ui.painter().hline(
            (r.left() + 6.)..=(r.right() - 6.),
            r.bottom() - 1.,
            Stroke::new(1.5f32, colors().focus),
        );
    }
    ui.painter().galley(
        r.center() - galley.size() * 0.5 + vec2(0., press * 0.7),
        galley,
        colors().text,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tip)
        .clicked()
}
fn strip(ui: &mut Ui, height: f32) -> Ui {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().hline(
        r.x_range(),
        r.bottom() - 1.,
        Stroke::new(1f32, colors().line),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(r.shrink2(vec2(8., 0.)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = vec2(2., 0.);
    child.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    child
}
fn toolbar(ui: &mut Ui, d: &mut Document) -> Option<Action> {
    let mut row = strip(ui, 34.);
    let ui = &mut row;
    let mut action = None;
    if ui.available_width() > 390. {
        ui.label(RichText::new(FILE).size(16.).color(colors().dim));
        ui.add_space(3.);
    }
    if choice(ui, "Hex", "Hexadecimal bytes", d.mode == Mode::Hex) {
        action = Some(BinaryHex);
    }
    if choice(
        ui,
        "Binary",
        "Show eight binary digits per byte",
        d.mode == Mode::Bits,
    ) {
        action = Some(BinaryBits);
    }
    if d.archive
        && ui.available_width() > 110.
        && choice(ui, "Archive", "Browse ZIP members", d.archive_view)
    {
        action = Some(BinaryArchive);
    }
    ui.add_space(7.);
    let total = ui.available_width();
    let controls = if total > 174. {
        168.
    } else if total > 124. {
        117.
    } else if total > 80. {
        78.
    } else {
        26.
    };
    if total > controls + 60. {
        let text = if d.container.is_some() {
            d.source.label.clone()
        } else {
            format!(
                "{LOCK}  Read-only   ·   {}   ·   {} bytes",
                d.format, d.source.len
            )
        };
        ui.add_sized(
            vec2(total - controls - 2., 22.),
            Label::new(RichText::new(&text).size(12.).color(colors().dim)).truncate(),
        )
        .on_hover_text(text);
    } else if total > controls {
        ui.add_space(total - controls - 2.);
    }
    if controls > 72. {
        if btn(ui, i::SEARCH, "Find Bytes (Ctrl+F)") {
            action = Some(BinaryFind);
        }
        if btn(ui, GOTO, "Go to Offset (Ctrl+G)") {
            action = Some(BinaryGoto);
        }
    }
    if controls > 104. {
        if btn(ui, COPY, "Copy Selection (Ctrl+C)") {
            action = Some(Copy);
        }
        if btn(ui, INSPECT, "Toggle Data Inspector") {
            action = Some(BinaryInspector);
        }
    }
    if controls > 140. && btn(ui, i::SAVE, "Save Selection As…") {
        action = Some(BinarySave);
    }
    ui.menu_button(RichText::new(i::ELLIPSIS).size(16.), |ui| {
        if let Some(a) = crate::panels::toolbar(
            ui,
            &[
                BinaryHex,
                BinaryBits,
                BinaryArchive,
                BinaryInspector,
                BinaryFind,
                BinaryGoto,
                BinaryCopy,
                BinaryCopyBits,
                BinaryCopyText,
                BinaryCopyOffset,
                BinarySave,
                BinaryReload,
                BinaryText,
            ],
        ) {
            action = Some(a);
        }
    });
    action
}
fn query(ui: &mut Ui, d: &mut Document) {
    if let Some(total) = d.partial_size() {
        let mut row = strip(ui, 28.);
        let width = (row.available_width() - 3.).max(40.);
        let text = format!("Partial preview  ·  First 1 MiB of {total} bytes  ·  CRC not verified");
        row.add_sized(vec2(width,22.),Label::new(RichText::new(text).size(12.).color(colors().orange)).truncate())
            .on_hover_text("Search, selection and export operate on this 1 MiB preview only. The rest of the member has not been decompressed.");
    }
    if d.goto.is_some() {
        let mut row = strip(ui, 33.);
        let ui = &mut row;
        ui.label("Go to offset");
        ui.add_space(7.);
        let w = (ui.available_width() - 90.).clamp(70., 350.);
        let field = ui.add(
            TextEdit::singleline(d.goto.as_mut().unwrap())
                .font(FontId::monospace(13.))
                .desired_width(w)
                .hint_text("0x100, 256, +16, -8")
                .char_limit(64),
        );
        if d.focus_goto {
            field.request_focus();
            d.focus_goto = false;
        }
        if choice(ui, "Go", "Go to offset", false)
            || field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        {
            let input = d.goto.clone().unwrap_or_default();
            d.jump(&input);
            if d.goto.is_some() {
                field.request_focus();
            }
        }
        if btn(ui, i::CLOSE, "Close") {
            d.goto = None;
            clear_focus(ui.ctx());
        }
    } else if d.find.show {
        let mut row = strip(ui, 34.);
        let ui = &mut row;
        let roomy = ui.available_width() > 445.;
        let reserve = if roomy { 254. } else { 161. };
        let w = (ui.available_width() - reserve).clamp(56., 380.);
        let hint = match d.find.mode {
            Mode::Hex => "4D 5A 90 00",
            Mode::Bits => "01001101 01011010",
            Mode::Text => "Find UTF-8 text",
        };
        let field = ui.add(
            TextEdit::singleline(&mut d.find.text)
                .font(FontId::monospace(13.))
                .desired_width(w)
                .hint_text(hint)
                .char_limit(16384),
        );
        if d.find.focus {
            field.request_focus();
            d.find.focus = false;
        }
        if field.changed() {
            d.find.previous = None;
            d.message = None;
            if d.job.as_ref().is_some_and(|job| job.label == "Finding") {
                d.job = None;
            }
        }
        if roomy {
            for mode in [Mode::Hex, Mode::Bits, Mode::Text] {
                if choice(ui, mode.label(), "Pattern format", mode == d.find.mode) {
                    d.find.mode = mode;
                    d.find.previous = None;
                    field.request_focus();
                }
            }
        } else if choice(ui, d.find.mode.label(), "Cycle pattern format", true) {
            d.find.mode = match d.find.mode {
                Mode::Text => Mode::Hex,
                Mode::Hex => Mode::Bits,
                Mode::Bits => Mode::Text,
            };
            field.request_focus();
        }
        if roomy
            && d.find.mode == Mode::Text
            && choice(ui, "Aa", "Match ASCII case", !d.find.ignore_case)
        {
            d.find.ignore_case = !d.find.ignore_case;
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let prev = btn(ui, i::ARROW_UP, "Previous match (Shift+F3)");
        let next = btn(ui, i::ARROW_DOWN, "Next match (F3)");
        if enter || prev || next {
            d.search(ui.ctx(), prev || enter && ui.input(|i| i.modifiers.shift));
            field.request_focus();
        }
        if btn(ui, i::CLOSE, "Close (Escape)") {
            d.find.show = false;
            clear_focus(ui.ctx());
        }
    }
    if let Some(job) = d.job.as_ref() {
        let mut row = strip(ui, 28.);
        let status = if job.total > 0 {
            format!(
                "{}  ·  {:.0}%",
                job.label,
                (100. * job.progress() as f64 / job.total as f64).min(100.)
            )
        } else {
            format!("{}…", job.label)
        };
        row.spinner();
        row.label(status);
        if btn(&mut row, i::CLOSE, "Cancel") {
            d.cancel();
        }
    } else if let Some((text, error)) = d.message.as_ref() {
        let mut row = strip(ui, 28.);
        let w = (row.available_width() - 27.).max(40.);
        row.add_sized(
            vec2(w, 22.),
            Label::new(RichText::new(text).size(12.).color(if *error {
                colors().red
            } else {
                colors().dim
            }))
            .truncate(),
        )
        .on_hover_text(text);
        if btn(&mut row, i::CLOSE, "Dismiss") {
            d.message = None;
        }
    }
}

fn members(ui: &mut Ui, dir: &mut Archive) -> Option<usize> {
    use archive::Row;
    let mut top = strip(ui, 28.);
    top.label(RichText::new(ZIP).size(16.).color(colors().dim));
    top.label(RichText::new("ZIP Explorer").font(semibold(12.)));
    top.weak(format!("  {}", dir.entries.len()));
    let mut nav = strip(ui, 32.);
    if !dir.prefix.is_empty() && btn(&mut nav, i::ARROW_UP, "Parent folder") {
        dir.up();
    }
    let width = (nav.available_width() - 6.).max(48.);
    if nav
        .add(
            TextEdit::singleline(&mut dir.filter)
                .hint_text("Filter archive")
                .char_limit(256)
                .desired_width(width),
        )
        .changed()
    {
        dir.rebuild();
    }
    if !dir.prefix.is_empty() && dir.filter.is_empty() {
        let mut row = strip(ui, 24.);
        row.add(Label::new(RichText::new(&dir.prefix).size(12.).color(colors().dim)).truncate())
            .on_hover_text(&dir.prefix);
    }
    if dir.blocked > 0 {
        let mut row = strip(ui, 24.);
        row.label(RichText::new(format!("{} restricted members",dir.blocked)).size(12.).color(colors().orange))
            .on_hover_text("Unsafe paths are hidden. Links, protected entries and oversized members remain unavailable.");
    }
    if dir.rows.is_empty() {
        ui.add_space(10.);
        ui.weak("No visible members.");
    }
    let mut enter = None;
    let mut selected = None;
    ScrollArea::vertical()
        .id_salt(("archive-list", &dir.prefix))
        .auto_shrink([false, false])
        .show_rows(ui, 22., dir.rows.len(), |ui, range| {
            for i in range {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::click());
                let p = ui.painter_at(r);
                let name;
                let mut size = None;
                let mut blocked = None;
                let mut partial = false;
                let mut chosen = false;
                let is_dir = matches!(dir.rows[i], Row::Folder(_));
                match &dir.rows[i] {
                    Row::Folder(path) => {
                        name = path
                            .strip_prefix(&dir.prefix)
                            .unwrap_or(path)
                            .trim_end_matches('/')
                    }
                    Row::File(n) => {
                        let e = &dir.entries[*n];
                        chosen = dir.selected == Some(*n);
                        name = if dir.filter.is_empty() {
                            e.name.strip_prefix(&dir.prefix).unwrap_or(&e.name)
                        } else {
                            &e.name
                        };
                        size = Some(if e.bytes >= 1024 * 1024 {
                            format!("{:.1} MB", e.bytes as f64 / (1024. * 1024.))
                        } else if e.bytes >= 1024 {
                            format!("{:.1} KB", e.bytes as f64 / 1024.)
                        } else {
                            format!("{} B", e.bytes)
                        });
                        blocked = e.blocked;
                        partial = e.partial();
                    }
                }
                if chosen || resp.hovered() {
                    p.rect_filled(
                        r.shrink2(vec2(4., 0.)),
                        4,
                        if chosen {
                            colors().list_selected
                        } else {
                            colors().hover
                        },
                    );
                }
                let icon = pos2(r.left() + 18., r.center().y);
                if is_dir {
                    paint_folder(&p, icon, Path::new(name), 16., false);
                } else {
                    paint_file(&p, icon, Path::new(name), 16.);
                }
                let mut end = r.right() - 11.;
                if let Some(value) = size {
                    let s = if blocked.is_some() {
                        LOCK
                    } else {
                        value.as_str()
                    };
                    let label = p.text(
                        pos2(end, r.center().y),
                        Align2::RIGHT_CENTER,
                        s,
                        FontId::proportional(11.),
                        colors().dim,
                    );
                    end = label.left() - 5.;
                }
                let start = r.left() + 31.;
                ui.painter_at(Rect::from_min_max(
                    pos2(start, r.top()),
                    pos2(end, r.bottom()),
                ))
                .text(
                    pos2(start, r.center().y),
                    Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(13.),
                    if blocked.is_some() {
                        colors().dim
                    } else {
                        colors().text
                    },
                );
                let tooltip = if partial {
                    format!("{name}\nPartial preview · first 1 MiB")
                } else {
                    blocked.map_or_else(|| name.to_owned(), |reason| format!("{name}\n{reason}"))
                };
                if resp
                    .on_hover_text(tooltip)
                    .on_hover_cursor(if blocked.is_some() {
                        CursorIcon::NotAllowed
                    } else {
                        CursorIcon::PointingHand
                    })
                    .clicked()
                {
                    match &dir.rows[i] {
                        Row::Folder(s) => enter = Some(s.clone()),
                        Row::File(n) => selected = Some(*n),
                    }
                }
            }
        });
    if let Some(prefix) = enter {
        dir.prefix = prefix;
        dir.rebuild();
    }
    selected
}

fn column(ui: &mut Ui, r: Rect, name: &str) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(r)
            .id_salt(name)
            .layout(Layout::top_down(Align::Min)),
    );
    child.spacing_mut().item_spacing = Vec2::ZERO;
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    child
}

impl App {
    pub(crate) fn binary_view(&mut self, ui: &mut Ui, ix: usize, active: bool) -> bool {
        let Some(doc) = self.docs[ix].binary.as_mut() else {
            return false;
        };
        let pressed =
            ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.any_pressed());
        doc.poll(ui.ctx());
        if doc.archive_view && doc.directory.is_none() {
            doc.inspect(ui.ctx());
        }
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let mut action = toolbar(ui, doc);
        query(ui, doc);
        let mut rect = ui.available_rect_before_wrap();
        if doc.archive_view
            && let Some(dir) = doc.directory.as_mut()
        {
            let width = if rect.width() > 580. {
                235.
            } else {
                (rect.width() * 0.48).max(145.)
            };
            let sidebar = Rect::from_min_max(rect.min, pos2(rect.left() + width, rect.bottom()));
            let mut child = column(ui, sidebar, "members");
            child.painter().rect_filled(sidebar, 0, colors().panel);
            if let Some(index) = members(&mut child, dir) {
                doc.member(ui.ctx(), index);
            }
            rect.min.x = sidebar.right() + 1.;
            ui.painter().vline(
                sidebar.right(),
                sidebar.y_range(),
                Stroke::new(1f32, colors().line),
            );
        }
        if doc.inspector && rect.width() >= 670. {
            let inspector = Rect::from_min_max(pos2(rect.right() - 224., rect.top()), rect.max);
            let mut child = column(ui, inspector, "inspector");
            child.painter().rect_filled(inspector, 0, colors().panel);
            super::inspector::inspector(&mut child, doc);
            rect.max.x = inspector.left() - 1.;
            ui.painter().vline(
                inspector.left(),
                inspector.y_range(),
                Stroke::new(1f32, colors().line),
            );
        } else if doc.inspector && rect.height() > 220. {
            let inspector = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 128.), rect.max);
            let mut child = column(ui, inspector, "lower-inspector");
            child.painter().rect_filled(inspector, 0, colors().panel);
            super::inspector::inspector(&mut child, doc);
            rect.max.y = inspector.top() - 1.;
        }
        if rect.is_positive() {
            let mut grid = column(ui, rect, "byte-grid");
            if let Some(a) = super::grid::grid(&mut grid, doc, self.prefs.size, active) {
                action = Some(a);
            }
        }
        if !active && (pressed || action.is_some()) {
            self.activate(ix);
        }
        if let Some(a) = action {
            self.action(ui.ctx(), a);
        }
        true
    }
}
