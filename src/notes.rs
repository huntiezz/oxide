//! Release notes rendered locally. Links use the same commands as the workbench.
use crate::style::palette as colors;
use crate::{Action, App, icons, style::*};
use eframe::egui::{self, *};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy)]
enum Run<'a> {
    Plain(&'a str),
    Strong(&'a str),
    Italic(&'a str),
    Link(&'a str, Action),
}
use Run::*;

struct Page<'a> {
    ui: &'a mut Ui,
    x: f32,
    width: f32,
    y: f32,
    link: usize,
    action: Option<Action>,
}

impl Page<'_> {
    // Let the same layout engine wrap prose and links. Each wrapped fragment
    // gets its own hit region, so surrounding text stays non-interactive.
    fn line(&mut self, runs: &[Run<'_>]) {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = self.width.max(1.);
        let mut links = Vec::new();
        let mut start = 0;
        for &run in runs {
            let mut fmt = TextFormat::simple(FontId::proportional(13.), colors().editor_fg);
            fmt.line_height = Some(22.);
            let text = match run {
                Plain(s) => s,
                Strong(s) => {
                    fmt.font_id = semibold(13.);
                    s
                }
                Italic(s) => {
                    fmt.italics = true;
                    s
                }
                Link(s, action) => {
                    links.push((start..start + s.chars().count(), action));
                    fmt.color = colors().link;
                    s
                }
            };
            job.append(text, 0., fmt);
            start += text.chars().count();
        }
        let p = self.ui.painter();
        let g = p.layout_job(job);
        let at = pos2(self.x, self.y);
        for (range, action) in links {
            let mut offset = 0;
            for row in &g.rows {
                let end = offset + row.char_count_excluding_newline();
                if offset < range.end && range.start < end {
                    let left = row.x_offset(range.start.saturating_sub(offset));
                    let right = row.x_offset(range.end.min(end) - offset);
                    let min = at + row.pos.to_vec2() + vec2(left, 0.);
                    let hit = Rect::from_min_size(min, vec2(right - left, row.size.y));
                    let id = self.ui.id().with(("release-link", self.link));
                    self.link += 1;
                    let resp = self
                        .ui
                        .interact(hit, id, Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand);
                    if resp.hovered() || resp.has_focus() {
                        p.hline(hit.x_range(), hit.bottom() - 3., Stroke::new(1.0_f32, colors().link));
                    }
                    if resp.on_hover_text(action.info().0).clicked() {
                        self.action = Some(action);
                    }
                }
                offset += row.char_count_including_newline();
            }
        }
        self.y += g.size().y + 13.;
        p.galley(at, g, colors().editor_fg);
    }

    fn heading(&mut self, title: &str) {
        let g = self
            .ui
            .painter()
            .layout(title.to_owned(), semibold(18.), colors().editor_fg, self.width.max(1.));
        self.ui
            .painter()
            .galley(pos2(self.x, self.y), g.clone(), colors().editor_fg);
        self.y += g.size().y.max(23.) + 15.;
    }

    fn highlights(&mut self, has_folder: bool) {
        let (x, width, top) = (self.x, self.width, self.y);
        let shape = self.ui.painter().add(Shape::Noop);
        let inset = if width > 460. { 21. } else { 12. };
        self.x += inset;
        self.width -= inset * 2.;
        self.y += 16.;
        self.heading("Release highlights");
        let intro = include_str!("../docs/changelog.mdx").lines()
            .skip_while(|line|!line.trim().starts_with("<Update "))
            .skip(1).map(str::trim).find(|line|!line.is_empty() && !line.starts_with(['#','<','-']))
            .unwrap_or("Read the release notes for this version of Oxide.");
        self.line(&[Plain(intro)]);
        let indent = if width > 460. { 40. } else { 18. };
        self.x += indent;
        self.width -= indent;
        let mut bullet = |runs: &[Run<'_>]| {
            self.ui
                .painter()
                .circle_filled(pos2(self.x - 13., self.y + 11.), 2.3, colors().editor_fg);
            self.line(runs);
        };
        bullet(&[
            if has_folder {
                Link("Open the Explorer", Action::Explorer)
            } else {
                Link("Open a folder", Action::Folder)
            },
            Plain(
                " to see Material file icons in the Explorer. The same icons help you recognize source files and configuration files in editor tabs.",
            ),
        ]);
        bullet(&[
            Link("Automatic IntelliSense", Action::Tools),
            Plain(" starts supported language tools in trusted workspaces as you open files."),
        ]);
        bullet(&[
            Link("Workspace trust", Action::Trust),
            Plain(" lets you inspect a project before enabling commands that run local tools."),
        ]);
        bullet(&[
            Link("Browse extensions", Action::Extensions),
            Plain(
                " in Open VSX. Install a package for your operating system, open a local VSIX or enable a compatible extension you already use in VS Code.",
            ),
        ]);
        bullet(&[
            Link("Import keyboard shortcuts", Action::ImportKeys),
            Plain(" from VS Code or bring over your "),
            Link("editor settings", Action::ImportSettings),
            Plain(" to keep familiar shortcuts, font sizes and editing preferences."),
        ]);
        self.x -= indent;
        self.width += indent;
        self.y += 20.;
        self.line(&[Plain("Happy coding!")]);
        self.y += 5.;
        let rect = Rect::from_min_max(pos2(x, top), pos2(x + width, self.y));
        self.ui.painter().set(
            shape,
            Shape::Vec(vec![
                Shape::rect_filled(rect, 6, colors().menu),
                Shape::rect_stroke(rect, 6, Stroke::new(1.0_f32, colors().line), StrokeKind::Inside),
            ]),
        );
        self.x = x;
        self.width = width;
        self.y += 24.;
    }

    fn content(&mut self, app: &mut App) {
        let p = self.ui.painter();
        let title = p.layout(
            format!("Oxide {VERSION}"),
            FontId::proportional(26.),
            colors().editor_fg,
            self.width,
        );
        let title_height = title.size().y.max(32.);
        p.galley(pos2(self.x, self.y + 25.), title, colors().editor_fg);
        self.y += title_height + 31.;
        p.hline(
            self.x..=self.x + self.width,
            self.y + 0.5,
            Stroke::new(1.0_f32, colors().rule),
        );
        self.y += 19.;
        let label = p.layout(
            "Show release notes after an update".to_owned(),
            FontId::proportional(13.),
            colors().editor_fg,
            (self.width - 20.).max(1.),
        );
        let hit = Rect::from_min_size(
            pos2(self.x, self.y),
            vec2(label.size().x + 20., label.size().y.max(22.)),
        );
        let check = self
            .ui
            .interact(hit, self.ui.id().with("show-notes"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if check.clicked() {
            app.prefs.show_notes = !app.prefs.show_notes;
        }
        let mark = Rect::from_min_size(hit.min + vec2(4., 4.), Vec2::splat(13.));
        if app.prefs.show_notes {
            p.rect_filled(mark, 2, Color32::from_rgb(0, 120, 255));
            p.text(
                mark.center(),
                Align2::CENTER_CENTER,
                icons::CHECK,
                FontId::proportional(14.),
                Color32::WHITE,
            );
        } else {
            p.rect_stroke(mark, 2, Stroke::new(1.0_f32, colors().dim), StrokeKind::Inside);
        }
        if check.hovered() || check.has_focus() {
            p.rect_stroke(
                mark.expand(2.),
                3,
                Stroke::new(1.0_f32, colors().link),
                StrokeKind::Inside,
            );
        }
        p.galley(
            hit.min + vec2(20., (hit.height() - label.size().y) * 0.5),
            label,
            colors().editor_fg,
        );
        self.y += hit.height() + 14.;
        self.line(&[
            Plain("Explore "),
            Link("Welcome", Action::Welcome),
            Plain(", "),
            Link("Settings", Action::Settings),
            Plain(", "),
            Link("Command Palette", Action::Palette),
            Plain("  |  "),
            Link("Open Folder", Action::Folder),
        ]);
        self.line(&[Italic("Release date: December 22, 2026")]);
        self.line(&[
            Strong("Update 0.4.0"),
            Plain(" adds local extension controls. You can "),
            Link("manage workspace trust", Action::Trust),
            Plain("."),
        ]);
        self.y += 10.;
        let highlights_y = self.y;
        self.highlights(app.has_folder);
        self.line(&[
            Plain("Ready to try it? "),
            Link("Open a file", Action::Open),
            Plain(" or choose a project from your "),
            Link("recent folders", Action::Recent),
            Plain("."),
        ]);
        self.y += 22.;
        let left = self.x;
        let nav = self.width >= 660.;
        let top = self.y;
        if nav {
            self.x += 152.;
            self.width -= 152.;
        }
        let mut sections = vec![("Release highlights", highlights_y)];
        sections.push(("Extensions", self.y));
        self.heading("Extensions");
        self.line(&[Strong("Install an extension from Open VSX")]);
        self.line(&[Plain("Open "),Link("Extensions",Action::Extensions),Plain(" with "),Strong("Ctrl+Shift+X"),Plain(". Start typing to filter your installed extensions. Press Enter to search Open VSX and select a result to see its publisher, version and download count.")]);
        self.line(&[Plain("Choose "),Strong("Install"),Plain(" to download the package for your operating system. Oxide keeps it disabled until you choose "),Strong("Enable"),Plain(". You can also "),Link("install a VSIX",Action::InstallVsix),Plain(" from a local file.")]);
        self.line(&[Plain("Oxide lists extensions installed in VS Code alongside its own packages. Enabling or disabling one here only changes Oxide.")]);
        self.y += 18.;
        self.line(&[Strong("Run extension commands")]);
        self.line(&[Plain("Open a trusted folder and press "),Strong("Ctrl+Shift+P"),Plain(". Search for an extension command by its name. Supported commands can change the active document, show a list of choices or insert a snippet with editable fields.")]);
        self.line(&[Plain("The compatibility host runs local JavaScript with Node.js. Extensions that require webviews, debugger adapters or other unsupported APIs may not run. Only enable code from publishers you trust.")]);
        self.y += 18.;
        sections.push(("IntelliSense", self.y));
        self.heading("IntelliSense");
        self.line(&[Strong("Suggestions as you type")]);
        self.line(&[Plain("Open a saved JavaScript or TypeScript file and type a dot after a variable. Use the arrow keys to inspect methods and press Enter to insert the selected suggestion. Parameter hints appear when you type an opening parenthesis or comma.")]);
        self.line(&[Plain("Use "),Link("Language Tools",Action::Tools),Plain(" to check the active service. Hover over a name for documentation or use Ctrl+click to follow a definition.")]);
        self.line(&[Plain("In a trusted Rust project, Oxide starts Rust Analyzer if it is installed. In larger TypeScript repositories, open-files-only mode reduces the amount of work the server needs to do.")]);
        self.y += 18.;
        sections.push(("Lua and Luau", self.y));
        self.heading("Lua and Luau");
        self.line(&[Plain("In "),Link("Extensions",Action::Extensions),Plain(", look for Luau Language Server by JohnnyMorganz. Enable the package, trust your project and open a saved Lua or Luau file. The Rust client can talk directly to the bundled language server.")]);
        self.line(&[Plain("You can inspect diagnostics in "),Link("Problems",Action::Problems),Plain(" or request completions with "),Strong("Ctrl+Space"),Plain(". The native client leaves external plugin connections and sourcemap generation off.")]);
        self.y += 18.;
        sections.push(("Editor experience", self.y));
        self.heading("Editor experience");
        self.line(&[Strong("Typing motion")]);
        self.line(&[Plain("Typing and scrolling now target 480 FPS. Choose a lower limit or uncapped rendering, turn on the FPS counter or adjust motion in "),Link("Settings",Action::Settings),Plain(".")]);
        self.line(&[Plain("The Material file icon theme is built in. Expand a folder to see the open-folder icon. Files in search results, tabs and the Explorer use the same icon mappings.")]);
        self.y += 18.;
        sections.push(("Search and replace", self.y));
        self.heading("Search and replace");
        self.line(&[Plain("Press "),Strong("Ctrl+Shift+F"),Plain(" and search for a word in your project. Choose "),Strong("Open in Editor"),Plain(" to see matches alongside their surrounding lines. Clear a checkbox to skip a match or edit the line directly.")]);
        self.line(&[Plain("A batch replacement can be undone across multiple open files. The results share their text with the source tabs, so you can review each change before saving.")]);
        self.y += 18.;
        sections.push(("Source Control", self.y));
        self.heading("Source Control");
        self.line(&[Plain("Open "),Link("Source Control",Action::Git),Plain(" in a trusted Git project to inspect files, stage changes and view diffs. The command palette also contains commands to show line blame and file history.")]);
        self.line(&[Plain("With a saved file open, choose "),Strong("Compare Active File with Saved"),Plain(" from File. Red and green rows show the saved and edited versions. Use the arrows to go to the next or previous change.")]);
        self.y += 18.;
        sections.push(("Workspace trust", self.y));
        self.heading("Workspace trust");
        self.line(&[Plain("When you open an unfamiliar folder, Restricted Mode keeps terminal commands, tasks and extension code from starting. Use the shield in the status bar to "),Link("manage workspace trust",Action::Trust),Plain(".")]);
        self.line(&[Plain("Trust decisions are stored on this device. Trusting a folder enables local tools that can read or change files and access the network.")]);
        self.y += 18.;
        sections.push(("Preferences", self.y));
        self.heading("Preferences");
        self.line(&[
            Plain("Choose "),
            Link("Import settings", Action::ImportSettings),
            Plain(" to bring supported options from VS Code. You can also import "),
            Link("keyboard shortcuts", Action::ImportKeys),
            Plain(" and "),
            Link("snippets", Action::ImportSnippets),
            Plain("."),
        ]);
        self.line(&[
            Plain("Return to "),
            Link("Welcome", Action::Welcome),
            Plain(" to open a recent project or change the page shown at startup."),
        ]);
        if nav {
            let p = self.ui.painter();
            p.text(
                pos2(left, top + 3.),
                Align2::LEFT_TOP,
                "IN THIS UPDATE",
                semibold(13.),
                colors().editor_fg,
            );
            for (i, (label, y)) in sections.into_iter().enumerate() {
                let r =
                    Rect::from_min_size(pos2(left, top + 31. + i as f32 * 32.), vec2(144., 28.));
                let resp = self
                    .ui
                    .interact(r, self.ui.id().with(("toc", i)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                p.text(
                    r.left_center(),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(13.),
                    if resp.hovered() { colors().link } else { colors().editor_fg },
                );
                if resp.clicked() {
                    self.ui.scroll_to_rect(
                        Rect::from_min_size(pos2(left, y - 12.), vec2(1., 20.)),
                        Some(Align::Min),
                    );
                }
            }
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let viewport = ui.available_rect_before_wrap();
    ui.painter().rect_filled(viewport, 0, colors().bg);
    let scroll = &mut ui.spacing_mut().scroll;
    scroll.floating = true;
    scroll.floating_width = 9.;
    scroll.bar_width = 10.;
    scroll.dormant_handle_opacity = 0.44;
    scroll.active_handle_opacity = 0.55;
    let mut output = ScrollArea::vertical()
        .id_salt("release-notes")
        .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let start = ui.cursor().min;
            let space = ui.available_width();
            let margin = if space > 480. { 20. } else { 12. };
            let width = (space - margin * 2. - 15.).clamp(1., 1024.);
            let mut page = Page {
                ui,
                x: start.x + (space - width - 15.) * 0.5,
                width,
                y: start.y,
                link: 0,
                action: None,
            };
            page.content(app);
            let height = page.y - start.y + 55.;
            let action = page.action;
            ui.allocate_space(vec2(space, height));
            action
        });
    if output.content_size.y > viewport.height()
        && viewport.width() > 220.
        && viewport.height() > 140.
    {
        let rail = Rect::from_min_max(
            pos2(viewport.right() - 15., viewport.top() + 16.),
            viewport.max - vec2(0., 16.),
        );
        let limit = (output.content_size.y - viewport.height()).max(1.);
        let height =
            (rail.height() * viewport.height() / output.content_size.y).clamp(20., rail.height());
        let range = (rail.height() - height).max(1.);
        let y = rail.top() + range * output.state.offset.y / limit;
        let thumb = Rect::from_min_size(pos2(rail.min.x + 3., y), vec2(9., height));
        let drag = ui.interact(rail, ui.id().with("notes-thumb"), Sense::click_and_drag());
        let mut dest = None;
        if drag.dragged() {
            dest = Some(output.state.offset.y + drag.drag_delta().y * limit / range);
        }
        if drag.clicked()
            && let Some(p) = drag.interact_pointer_pos()
        {
            dest = Some((p.y - rail.top() - height * 0.5) * limit / range);
        }
        ui.painter().rect_filled(
            thumb,
            5,
            Color32::from_gray(if drag.hovered() || drag.dragged() {
                132
            } else {
                97
            }),
        );
        for (dir, y) in [(-1., rail.top() - 8.), (1., rail.bottom() + 8.)] {
            let at = pos2(rail.center().x, y);
            let tap = ui.interact(
                Rect::from_center_size(at, Vec2::splat(15.)),
                ui.id().with(("notes-arrow", dir > 0.)),
                Sense::click(),
            );
            if tap.clicked() {
                dest = Some(output.state.offset.y + dir * 44.);
            }
            ui.painter().add(Shape::convex_polygon(
                vec![
                    at + vec2(-4., -3. * dir),
                    at + vec2(4., -3. * dir),
                    at + vec2(0., 3.5 * dir),
                ],
                if tap.hovered() {
                    colors().dim
                } else {
                    Color32::from_gray(97)
                },
                Stroke::NONE,
            ));
        }
        if let Some(y) = dest {
            output.state.offset.y = y.clamp(0., limit);
            output.state.store(ui.ctx(), output.id);
            ui.ctx().request_repaint();
        }
        let center = viewport.right_bottom() - vec2(60., 45.);
        let resp = ui
            .interact(
                Rect::from_center_size(center, Vec2::splat(40.)),
                ui.id().with("back-to-top"),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        ui.painter()
            .circle_filled(center, 20., if resp.hovered() { colors().link } else { colors().blue });
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            icons::CHEVRON_UP,
            FontId::proportional(22.),
            Color32::WHITE,
        );
        if resp.on_hover_text("Back to Top").clicked() {
            output.state.offset.y = 0.;
            output.state.store(ui.ctx(), output.id);
            ui.ctx().request_repaint();
        }
    }
    if let Some(action) = output.inner {
        app.action(ui.ctx(), action);
    }
}
