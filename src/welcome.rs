//! Native counterpart to Code - OSS welcomeGettingStarted. All links use the
//! same commands as the workbench menus and the command palette.
use crate::style::palette as colors;
use crate::{Action, App, document::name, icons, style::*};
use eframe::egui::{self, *};

const START: [(&str, &str, Action); 4] = [
    (icons::NEW_FILE, "New File…", Action::New),
    (icons::GO_TO_FILE, "Open File…", Action::Open),
    (icons::FOLDER_OPENED, "Open Folder…", Action::Folder),
    (icons::LIST_SELECTION, "Show All Commands…", Action::Palette),
];

const SETUP: [(&str, &str, &str, Action); 4] = [
    (
        icons::SEARCH,
        "Explore your project",
        "Find a file by name with Quick Open",
        Action::Quick,
    ),
    (
        icons::LIGHTBULB,
        "Set up IntelliSense",
        "Choose language tools for your code",
        Action::Tools,
    ),
    (
        "\u{ea65}",
        "Import keyboard shortcuts",
        "Choose a VS Code keybindings.json file",
        Action::ImportKeys,
    ),
    (
        icons::SETTINGS_GEAR,
        "Customize your editor",
        "Adjust fonts, typing motion and Vim mode",
        Action::Settings,
    ),
];

pub fn show(app: &mut App, ui: &mut Ui) {
    ui.painter()
        .rect_filled(ui.available_rect_before_wrap(), 0, colors().bg);
    let height = ui.available_height();
    ScrollArea::vertical()
        .id_salt("welcome")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let space = ui.available_width();
            let wide = space >= 700.;
            let inset = if wide { 44. } else { (space * 0.075).min(30.) };
            let width = (space - 2. * inset).clamp(1., if wide { 854. } else { 474. });
            let col = if wide { (width - 56.) * 0.5 } else { width };
            let top = if wide { 108. } else { 88. };
            let recent = app.prefs.recent.len().clamp(1, 5);
            let extra = app.prefs.recent.len() > recent;
            let left = 34.
                + 28. * START.len() as f32
                + 22.
                + 34.
                + 26. * (recent + usize::from(extra)) as f32;
            let right = 34. + SETUP.len() as f32 * 67.;
            let body = top
                + if wide {
                    left.max(right)
                } else {
                    left + 22. + right
                };
            let pad = ((height - body - 70.) * 0.43).clamp(24., 180.);
            let (area, _) =
                ui.allocate_exact_size(vec2(space, height.max(pad + body + 72.)), Sense::hover());
            let origin = pos2(area.center().x - width * 0.5, area.top() + pad);
            let first = origin + vec2(0., top);
            let second = first
                + if wide {
                    vec2(col + 56., 0.)
                } else {
                    vec2(0., left + 22.)
                };
            let mut command = None;
            let mut open = None;
            let p = ui.painter();
            label(
                p,
                origin + vec2(0., 20.),
                width,
                "Oxide",
                if wide { 40. } else { 34. },
                colors().text,
            );
            label(
                p,
                origin + vec2(0., 58.),
                width,
                "Editing evolved",
                if wide { 24. } else { 20. },
                colors().dim,
            );
            label(p, first + vec2(0., 12.), col, "Start", 18., colors().text);
            for (i, (icon, title, action)) in START.into_iter().enumerate() {
                let r = Rect::from_min_size(first + vec2(0., 34. + i as f32 * 28.), vec2(col, 28.));
                let resp = ui
                    .interact(r, ui.id().with(("start", i)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                let tint = if resp.hovered() {
                    colors().strong
                } else {
                    colors().link
                };
                p.text(
                    r.left_center() + vec2(10., 0.),
                    Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(20.),
                    tint,
                );
                label(
                    p,
                    r.left_center() + vec2(29., 0.),
                    col - 29.,
                    title,
                    14.,
                    tint,
                );
                if resp.on_hover_text(action.info().1).clicked() {
                    command = Some(action);
                }
            }
            let recent_top = first + vec2(0., 34. + 28. * START.len() as f32 + 22.);
            label(p, recent_top + vec2(0., 12.), col, "Recent", 18., colors().text);
            let recent_origin = recent_top + vec2(0., 34.);
            if app.prefs.recent.is_empty() {
                label(
                    p,
                    recent_origin + vec2(0., 13.),
                    col,
                    "No recent folders",
                    13.,
                    colors().dim,
                );
            }
            for (i, path) in app.prefs.recent.iter().take(recent).enumerate() {
                let row =
                    Rect::from_min_size(recent_origin + vec2(0., i as f32 * 26.), vec2(col, 26.));
                let resp = ui
                    .interact(row, ui.id().with(("recent", i)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(path.display().to_string());
                let current = app.has_folder && path == &app.project.root;
                let detail = if current {
                    "Current folder".to_owned()
                } else {
                    path.parent().map(name).unwrap_or_default()
                };
                let max = if detail.is_empty() || col < 190. {
                    col
                } else {
                    col - 98.
                };
                let w = label(
                    p,
                    row.left_center(),
                    max,
                    &name(path),
                    14.,
                    if resp.hovered() { colors().strong } else { colors().link },
                );
                label(
                    p,
                    row.left_center() + vec2(w + 10., 0.),
                    col - w - 10.,
                    &detail,
                    13.,
                    colors().dim,
                );
                if resp.clicked() {
                    open = Some(path.clone());
                }
            }
            if extra {
                let r = Rect::from_min_size(
                    recent_origin + vec2(0., recent as f32 * 26.),
                    vec2(col, 26.),
                );
                label(p, r.left_center(), col, "More…", 14., colors().link);
                if ui
                    .interact(r, ui.id().with("more"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    command = Some(Action::Recent);
                }
            }
            label(p, second + vec2(0., 12.), col, "Quick Setup", 18., colors().text);
            for (i, (icon, title, detail, action)) in SETUP.into_iter().enumerate() {
                let (detail, action) = if action == Action::Quick && !app.has_folder {
                    (
                        "Open a folder to browse and search its files",
                        Action::Folder,
                    )
                } else {
                    (detail, action)
                };
                let r =
                    Rect::from_min_size(second + vec2(0., 34. + i as f32 * 67.), vec2(col, 58.));
                let resp = ui
                    .interact(r, ui.id().with(("setup", i)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                p.rect_filled(
                    r,
                    5,
                    if resp.hovered() {
                        colors().hover
                    } else {
                        colors().menu
                    },
                );
                p.rect_stroke(r, 5, Stroke::new(1.0_f32, colors().line), StrokeKind::Inside);
                let at = r.left_center();
                p.text(
                    at + vec2(24., 0.),
                    Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(21.),
                    colors().link,
                );
                label(
                    p,
                    at + vec2(46., -10.),
                    col - 78.,
                    title,
                    14.,
                    colors().strong,
                );
                label(p, at + vec2(46., 10.), col - 78., detail, 12., colors().dim);
                p.text(
                    r.right_center() - vec2(17., 0.),
                    Align2::CENTER_CENTER,
                    icons::CHEVRON_RIGHT,
                    FontId::proportional(15.),
                    colors().dim,
                );
                if resp.on_hover_text(action.info().0).clicked() {
                    command = Some(action);
                }
            }
            let caption = "Show welcome page on startup";
            let size = p
                .layout_no_wrap(caption.into(), FontId::proportional(13.), colors().text)
                .size()
                .x;
            let footer = Rect::from_center_size(
                area.center_bottom() - vec2(0., 30.),
                vec2((size + 22.).min(space), 24.),
            );
            let check = ui
                .interact(footer, ui.id().with("show-welcome"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if check.clicked() {
                app.prefs.show_welcome = !app.prefs.show_welcome;
            }
            let box_rect =
                Rect::from_center_size(footer.left_center() + vec2(7., 0.), Vec2::splat(14.));
            p.rect_filled(
                box_rect,
                2,
                if app.prefs.show_welcome {
                    Color32::from_rgb(0, 120, 255)
                } else {
                    colors().panel
                },
            );
            p.rect_stroke(
                box_rect,
                2,
                Stroke::new(
                    1.0_f32,
                    if check.hovered() || check.has_focus() {
                        colors().link
                    } else if app.prefs.show_welcome {
                        Color32::from_rgb(0, 120, 255)
                    } else {
                        colors().input_edge
                    },
                ),
                StrokeKind::Inside,
            );
            if app.prefs.show_welcome {
                p.text(
                    box_rect.center(),
                    Align2::CENTER_CENTER,
                    icons::CHECK,
                    FontId::proportional(14.),
                    Color32::WHITE,
                );
            }
            label(
                p,
                footer.left_center() + vec2(22., 0.),
                footer.width() - 22.,
                caption,
                13.,
                colors().text,
            );
            if let Some(path) = open {
                if app.has_folder && path == app.project.root {
                    app.welcome = false;
                    app.action(ui.ctx(), Action::Explorer);
                } else if path.is_dir() {
                    app.open_folder(path);
                } else {
                    app.notice("This folder is no longer available".to_owned());
                }
            } else if let Some(action) = command {
                app.action(ui.ctx(), action);
            }
        });
}

fn label(p: &Painter, at: Pos2, width: f32, text: &str, size: f32, tint: Color32) -> f32 {
    if width <= 5. || text.is_empty() {
        return 0.;
    }
    let font = if size == 18. {
        semibold(size)
    } else {
        FontId::proportional(size)
    };
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, tint);
    job.wrap.max_width = width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let line = p.layout_job(job);
    let w = line.size().x;
    p.galley(at - vec2(0., line.size().y * 0.5), line, tint);
    w
}
