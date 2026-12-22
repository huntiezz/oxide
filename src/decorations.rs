//! Text decorations are ephemeral and scoped to one version of a document.
use eframe::egui::Color32;
use serde_json::Value;
use std::ops::Range;

pub struct Set {
    pub key: String,
    pub version: u64,
    pub ranges: Vec<Range<usize>>,
    pub color: Option<Color32>,
    pub background: Option<Color32>,
    pub whole_line: bool,
    pub underline: bool,
    pub strike: bool,
    pub italic: bool,
    pub bold: bool,
    pub opacity: f32,
}
impl Set {
    pub fn from_style(key:String, version:u64, mut ranges: Vec<Range<usize>>, style:&Value)->Self {
        ranges.sort_unstable_by_key(|r|(r.start,r.end));
        ranges.dedup();
        let decoration=style["textDecoration"].as_str().unwrap_or("");
        let weight=style["fontWeight"].as_str().unwrap_or("");
        let opacity=style["opacity"].as_f64().or_else(||style["opacity"].as_str()?.parse().ok())
            .filter(|f| f.is_finite()).unwrap_or(1.).clamp(0.,1.) as f32;
        Self { key, version, ranges, color:color(&style["color"]),
            background:color(&style["backgroundColor"]), whole_line:style["isWholeLine"].as_bool().unwrap_or(false),
            italic:style["fontStyle"].as_str().is_some_and(|s|matches!(s,"italic"|"oblique")),
            bold:matches!(weight,"bold"|"bolder"|"600"|"700"|"800"|"900"),
            underline:decoration.contains("underline"),strike:decoration.contains("line-through"),opacity }
    }
}
pub fn color(value:&Value)->Option<Color32>{
    let s=value.as_str().or_else(||value["id"].as_str())?.trim();
    if s.starts_with('#') && s.is_ascii(){ return Color32::from_hex(s).ok(); }
    if let Some(params)=s.strip_prefix("rgb(").or_else(||s.strip_prefix("rgba(")).and_then(|s|s.strip_suffix(')')){
        let mut parts=params.split(',').map(str::trim);
        let r=parts.next()?.parse().ok()?;
        let g=parts.next()?.parse().ok()?;
        let b=parts.next()?.parse().ok()?;
        let a=parts.next().unwrap_or("1").parse::<f32>().ok()?.clamp(0.,1.);
        return Some(Color32::from_rgba_unmultiplied(r,g,b,(a*255.).round() as u8));
    }
    let p=crate::style::palette();
    Some(match s {
        "red" | "editorError.foreground" | "errorForeground"=>p.red,
        "green" | "gitDecoration.addedResourceForeground"=>p.green,
        "blue" | "editorInfo.foreground" | "textLink.foreground"=>p.link,
        "yellow" | "orange" | "editorWarning.foreground"=>p.orange,
        "editor.foreground"=>p.editor_fg,
        "descriptionForeground" | "editorLineNumber.foreground"=>p.dim,
        "editor.selectionBackground"=>p.select,
        "editor.findMatchBackground" | "editor.findMatchHighlightBackground"=>p.find_match,
        "editor.wordHighlightBackground" | "editor.wordHighlightStrongBackground"=>p.inactive_selection,
        "editor.background"=>p.bg,
        "white"=>Color32::WHITE,
        "black"=>Color32::BLACK,
        "transparent"=>Color32::TRANSPARENT,
        _=>return None,
    })
}
