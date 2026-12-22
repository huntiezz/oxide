//! Native workbench fonts, drawing helpers and the current frame's theme.
use crate::icons as i;
pub use crate::material::{paint_file, paint_folder};
use eframe::egui::*;
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub blue: Color32,
    pub link: Color32,
    pub select: Color32,
    pub green: Color32,
    pub orange: Color32,
    pub red: Color32,
    pub menu: Color32,
    pub surface_edge: Color32,
    pub active: Color32,
    pub tab_inactive: Color32,
    pub input_edge: Color32,
    pub focus: Color32,
    pub editor_fg: Color32,
    pub list_selected: Color32,
    pub inactive_selection_fg: Option<Color32>,
    pub cmd_border: Color32,
    pub strong: Color32,
    pub button_fg: Color32,
    pub button_hover: Color32,
    pub hover: Color32,
    pub banner: Color32,
    pub banner_fg: Color32,
    pub quick_bg: Color32,
    pub quick_selected: Color32,
    pub quick_selected_fg: Color32,
    pub title_bg: Color32,
    pub activity_bg: Color32,
    pub activity_active: Color32,
    pub activity_hover: Color32,
    pub cmd_bg: Color32,
    pub cmd_fg: Color32,
    pub cmd_hover: Color32,
    pub status_bg: Color32,
    pub status_fg: Color32,
    pub tab_fg: Color32,
    pub rule: Color32,
    pub input_bg: Color32,
    pub current_line: Color32,
    pub line_number: Color32,
    pub active_number: Color32,
    pub active_indent: Color32,
    pub bracket_bg: Color32,
    pub bracket_border: Color32,
    pub word_highlight: Color32,
    pub selection_highlight: Color32,
    pub minimap_bg: Color32,
    pub minimap_slider: Color32,
    pub scrollbar: Color32,
    pub scrollbar_hover: Color32,
    pub scrollbar_border: Color32,
    pub cursor: Color32,
    pub indent: Color32,
    pub find_match: Color32,
    pub inactive_selection: Color32,
    pub git_added:Color32,
    pub git_untracked:Color32,
    pub git_modified:Color32,
    pub git_deleted:Color32,
    pub git_conflict:Color32,
    pub diff_added: Color32,
    pub diff_added_text: Color32,
    pub diff_removed: Color32,
    pub diff_removed_text: Color32,
    pub terminal_bg: Color32,
    pub terminal_fg: Color32,
    pub title_fg: Color32,
    pub activity_fg: Color32,
    pub activity_dim: Color32,
    pub tab_inactive_fg: Color32,
    pub input_fg: Color32,
    pub menu_fg: Color32,
    pub quick_fg: Color32,
}

// Painting and layout run on one egui thread. Keep color lookups to an inlined
// field load and pass a separate immutable theme snapshot to syntax workers.
thread_local! {
    static MOTION: Cell<bool> = const { Cell::new(true) };
    static PALETTE: Cell<Palette> = Cell::new(crate::theme::default_theme().colors);
}

#[inline(always)]
pub fn palette() -> Palette {
    PALETTE.get()
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn chrome(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut load = |name: &str, data: Vec<u8>, family: FontFamily, first: bool| {
        fonts
            .font_data
            .insert(name.to_string(), FontData::from_owned(data).into());
        let list = fonts.families.get_mut(&family).unwrap();
        list.insert(if first { 0 } else { list.len() }, name.to_string());
    };
    #[cfg(windows)]
    let (heavy, heavy_mono) = {
        let win = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_default()
            .join("Fonts");
        for (name, family, primary) in [
            ("segoeui.ttf", FontFamily::Proportional, true),
            ("consola.ttf", FontFamily::Monospace, true),
            ("seguisym.ttf", FontFamily::Monospace, false),
            ("msyh.ttc", FontFamily::Monospace, false),
        ] {
            if win.is_absolute()
                && let Ok(font) = std::fs::read(win.join(name))
            {
                load(name, font, family, primary)
            }
        }
        if win.is_absolute() {
            (
                std::fs::read(win.join("seguisb.ttf")).ok(),
                std::fs::read(win.join("consolab.ttf")).ok(),
            )
        } else {
            (None, None)
        }
    };
    #[cfg(not(windows))]
    let (heavy, heavy_mono) = {
        let first = |paths: &[&str]| paths.iter().find_map(|p| std::fs::read(p).ok());
        if let Some(data) = first(&[
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ]) {
            load("system-ui", data, FontFamily::Proportional, true);
        }
        if let Some(data) = first(&[
            "/System/Library/Fonts/Menlo.ttc",
            "/System/Library/Fonts/SFNSMono.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationMono-Regular.ttf",
        ]) {
            load("system-mono", data, FontFamily::Monospace, true);
        }
        (
            first(&[
                "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf",
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            ]),
            first(&[
                "/System/Library/Fonts/Supplemental/Courier New Bold.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
                "/usr/share/fonts/truetype/liberation2/LiberationMono-Bold.ttf",
            ]),
        )
    };
    load(
        "codicon",
        include_bytes!("../assets/codicon.ttf").to_vec(),
        FontFamily::Proportional,
        false,
    );
    let mut bold = fonts.families[&FontFamily::Proportional].clone();
    if let Some(font) = heavy {
        fonts
            .font_data
            .insert("system-semibold".into(), FontData::from_owned(font).into());
        bold.insert(0, "system-semibold".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("semibold".into()), bold);
    let mut mono = fonts.families[&FontFamily::Monospace].clone();
    if let Some(font) = heavy_mono {
        fonts
            .font_data
            .insert("mono-bold".into(), FontData::from_owned(font).into());
        mono.insert(0, "mono-bold".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("mono-bold".into()), mono);
    #[cfg(windows)]
    {
        // Composited IntelliSense popups use grayscale glyphs. Give the
        // overlay a separate atlas entry while preserving the original face,
        // metrics and fallback chain for the code canvas.
        for (alias, source, family) in [
            ("overlay-mono","consola.ttf",FontFamily::Monospace),
            ("overlay-mono-bold","mono-bold",FontFamily::Name("mono-bold".into())),
        ] {
            let Some(data)=fonts.font_data.get(source).cloned() else {continue};
            let mut list=fonts.families[&family].clone();
            let Some(face)=list.iter_mut().find(|name|name.as_str()==source) else {continue;};
            *face=alias.into();
            fonts.font_data.insert(alias.into(),data);
            fonts.families.insert(FontFamily::Name(alias.into()),list);
        }
        crate::native_text::configure(ctx,&fonts);
    }
    ctx.set_fonts(fonts);
    apply_palette(ctx, crate::theme::default_theme().colors);
}

pub(crate) fn apply_palette(ctx: &Context, colors: Palette) {
    PALETTE.set(colors);
    ctx.set_theme(if colors.dark {
        Theme::Dark
    } else {
        Theme::Light
    });
    let mut style = (*ctx.style()).clone();
    style.visuals = if colors.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let v = &mut style.visuals;
    // The default dark ramp makes Segoe UI and Consolas appear heavier
    // than their native Windows rendering at common desktop scales.
    #[cfg(windows)]
    if colors.dark {v.text_alpha_from_coverage=eframe::egui::epaint::AlphaFromCoverage::Gamma(0.70);}
    v.panel_fill = colors.panel;
    v.window_fill = colors.menu;
    v.faint_bg_color = colors.line;
    v.extreme_bg_color = colors.input_bg;
    v.error_fg_color = colors.red;
    v.warn_fg_color = colors.orange;
    v.text_cursor.stroke.color = colors.cursor;
    v.code_bg_color = colors.line;
    v.override_text_color = Some(colors.text);
    v.widgets.inactive.fg_stroke = Stroke::new(1f32, colors.text);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1f32, colors.text);
    v.window_corner_radius = CornerRadius::same(5);
    v.window_stroke = Stroke::new(1f32, colors.input_edge);
    v.widgets.active.bg_stroke = Stroke::new(1f32, colors.blue);
    v.selection.bg_fill = colors.select;
    v.selection.stroke = Stroke::new(1.0f32, colors.focus);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, colors.line);
    v.widgets.inactive.bg_fill = colors.active;
    v.widgets.inactive.weak_bg_fill = colors.line;
    v.widgets.hovered.bg_fill = colors.active;
    v.widgets.hovered.weak_bg_fill = colors.list_selected;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.hovered.fg_stroke = Stroke::new(1.0f32, colors.strong);
    v.hyperlink_color = colors.link;
    for widget in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(3);
        widget.expansion = 0.;
    }
    style.spacing.item_spacing = vec2(6., 4.);
    style.spacing.button_padding = vec2(7., 3.);
    style.spacing.interact_size.y = 22.;
    style.spacing.scroll = style::ScrollStyle::floating();
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(13.));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(12.));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(14.));
    style.animation_time = 0.07;
    ctx.set_style(style);
}
pub(crate) fn set_motion(enabled:bool){MOTION.set(enabled);}

/// Animate only the hovered control and its predecessor. Egui stops
/// requesting frames as soon as both transitions settle.
pub fn button_motion(ui:&Ui,response:&Response)->(f32,f32){
    let hover=response.hovered() || response.has_focus();
    let press=response.is_pointer_button_down_on();
    if !MOTION.get()||!ui.is_rect_visible(response.rect){
        return (u8::from(hover) as f32,u8::from(press) as f32);
    }
    let curve=|t:f32|t*t*(3.-2.*t);
    (curve(ui.ctx().animate_bool_with_time(response.id.with("ink"),hover,0.118)),
        curve(ui.ctx().animate_bool_with_time(response.id.with("press"),press,0.064)))
}
fn button_focus(ui:&Ui,response:&Response,rect:Rect){
    if response.has_focus(){
        ui.painter().rect_stroke(rect.expand(2.),5,Stroke::new(1f32,palette().focus),StrokeKind::Inside);
    }
}
pub fn action_button(ui:&mut Ui,label:&str,primary:bool)->Response{
    button_with_width(ui,label,primary,None)
}

pub fn wide_primary_button(ui:&mut Ui,label:&str,width:f32)->Response{
    button_with_width(ui,label,true,Some(width.max(0.)))
}

fn button_with_width(ui:&mut Ui,label:&str,primary:bool,width:Option<f32>)->Response{
    let theme=palette();
    let fg=if primary{theme.button_fg}else{theme.strong};
    let font=if width.is_some(){semibold(12.)}else{FontId::proportional(13.)};
    let text=ui.painter().layout_no_wrap(label.into(),font,fg);
    let (r,response)=ui.allocate_exact_size(vec2(width.unwrap_or_else(||text.size().x+22.),26.),Sense::click());
    let response=response.on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(||WidgetInfo::labeled(WidgetType::Button,ui.is_enabled(),label));
    if ui.is_rect_visible(r){
        let (hover,press)=button_motion(ui,&response);
        let fill=if primary{theme.blue.lerp_to_gamma(theme.button_hover,hover)}
            else{theme.active.lerp_to_gamma(theme.hover,hover)};
        let visible=r.shrink2(vec2(press*0.9,press*0.45));
        ui.painter().rect_filled(visible,4,fill.lerp_to_gamma(theme.bg,press*0.11));
        if !primary{
            ui.painter().rect_stroke(visible,4,Stroke::new(1f32,theme.input_edge),StrokeKind::Inside);
        }
        let origin=r.center()-text.size()*0.5+vec2(0.,press*0.7);
        ui.painter_at(r).galley(origin,text,fg);
        button_focus(ui,&response,r);
    }
    response
}

pub fn btn(ui: &mut Ui, icon: &str, tip: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(24., 22.), Sense::click());
    resp.widget_info(||WidgetInfo::labeled(WidgetType::Button,ui.is_enabled(),tip));
    let (hover,press)=button_motion(ui,&resp);
    if hover>0. {
        ui.painter().rect_filled(r.shrink(1.+press),4,palette().hover.gamma_multiply(hover));
    }
    ui.painter().text(
        r.center()+vec2(0.,press*0.7),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        palette().text.lerp_to_gamma(palette().strong,hover),
    );
    button_focus(ui,&resp,r);
    resp.on_hover_text(tip)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}
pub fn symbol(kind: u32) -> (&'static str, Color32) {
    let colors = palette();
    let purple = if colors.dark {
        Color32::from_rgb(180, 116, 209)
    } else {
        Color32::from_rgb(145, 57, 178)
    };
    let light = if colors.dark {
        Color32::from_rgb(117, 190, 255)
    } else {
        Color32::from_rgb(0, 100, 177)
    };
    let gold = if colors.dark {
        Color32::from_rgb(238, 157, 40)
    } else {
        Color32::from_rgb(147, 90, 0)
    };
    match kind {
        2..=4 => (i::SYMBOL_METHOD, purple),
        5 => (i::SYMBOL_FIELD, light),
        6 => (i::SYMBOL_VARIABLE, light),
        7 => (i::SYMBOL_CLASS, gold),
        8 => (i::SYMBOL_INTERFACE, light),
        9 => (i::SYMBOL_NAMESPACE, colors.text),
        10 => (i::SYMBOL_PROPERTY, colors.text),
        11 => (i::SYMBOL_RULER, colors.text),
        12 => (i::SYMBOL_ENUM, gold),
        13 => (i::SYMBOL_ENUM, gold),
        14 => (i::SYMBOL_KEYWORD, colors.text),
        15 => (i::SYMBOL_SNIPPET, colors.text),
        16 => (i::SYMBOL_COLOR, colors.text),
        17 => (i::SYMBOL_FILE, colors.text),
        18 => (i::LINK_EXTERNAL, colors.text),
        19 => (i::FOLDER, colors.text),
        20 => (i::SYMBOL_ENUM_MEMBER, light),
        21 => (i::SYMBOL_CONSTANT, colors.text),
        22 => ("\u{ea91}", gold),
        23 => (i::SYMBOL_EVENT, gold),
        24 => (i::SYMBOL_OPERATOR, colors.text),
        25 => (i::SYMBOL_PARAMETER, colors.text),
        _ => ("\u{ea93}", colors.text),
    }
}
pub fn section(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(semibold(12.))
            .color(palette().text),
    );
}
pub fn clear_focus(ctx: &Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id)
        }
    });
}
