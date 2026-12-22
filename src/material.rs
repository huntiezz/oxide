//! Material Icon Theme 5.41.0 by Material Extensions (MIT).
//! See assets/material-LICENSE.txt for source, license and conversion notes.
use eframe::egui::{
    Color32, ColorImage, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2,
    vec2,
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, LazyLock},
};

const COLS: usize = 36;
const TILE: usize = 36;
const PAD: usize = 2;
const SIDE: usize = COLS * TILE;
type Index = u16;
type Pair = [Index; 2];

#[derive(Deserialize)]
struct Associations {
    files: HashMap<String, Index>,
    exts: HashMap<String, Index>,
    folders: HashMap<String, Pair>,
    languages: HashMap<String, Index>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Theme {
    file: Index,
    folder: Pair,
    root: Pair,
    dark: Associations,
    light: Associations,
    language_files: HashMap<String, String>,
    language_extensions: HashMap<String, String>,
    #[cfg(test)]
    names: Vec<String>,
}

static THEME: LazyLock<Theme> = LazyLock::new(|| {
    serde_json::from_slice(include_bytes!("../assets/material.json"))
        .expect("bundled Material Icon Theme manifest")
});

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

fn extension_keys(name: &str) -> impl Iterator<Item = &str> {
    // Compound suffixes such as .d.ts have precedence over .ts.
    name.match_indices('.').map(|(i, _)| &name[i + 1..])
}

fn resolve(path: &Path, folder: Option<bool>, light: bool) -> Index {
    let t = &*THEME;
    let base = name(path);
    let qualified = path
        .parent()
        .and_then(Path::file_name)
        .map(|p| format!("{}/{}", p.to_string_lossy().to_lowercase(), base));
    let candidates = || qualified.as_deref().into_iter().chain([base.as_str()]);
    if let Some(open) = folder {
        let icons = candidates()
            .find_map(|s| {
                if light && let Some(id) = t.light.folders.get(s) {
                    return Some(id);
                }
                t.dark.folders.get(s)
            })
            .unwrap_or(if base.is_empty() { &t.root } else { &t.folder });
        return icons[usize::from(open)];
    }
    for key in candidates() {
        if light && let Some(id) = t.light.files.get(key) {
            return *id;
        }
        if let Some(id) = t.dark.files.get(key) {
            return *id;
        }
    }
    for key in extension_keys(&base) {
        if light && let Some(id) = t.light.exts.get(key) {
            return *id;
        }
        if let Some(id) = t.dark.exts.get(key) {
            return *id;
        }
    }
    // Only fall back to a contributed language after trying explicit mappings.
    let lang = t
        .language_files
        .get(&base)
        .or_else(|| extension_keys(&base).find_map(|k| t.language_extensions.get(k)));
    if let Some(lang) = lang {
        if light && let Some(id) = t.light.languages.get(lang) {
            return *id;
        }
        if let Some(id) = t.dark.languages.get(lang) {
            return *id;
        }
    }
    t.file
}

fn texture(ctx: &Context) -> Arc<TextureHandle> {
    // Keep ownership with this context, including in offscreen renderers.
    let key = Id::new("oxide.material-icon-theme");
    if let Some(handle) = ctx.data(|d| d.get_temp::<Arc<TextureHandle>>(key)) {
        return handle;
    }
    let png = eframe::icon_data::from_png_bytes(include_bytes!("../assets/material.png"))
        .expect("bundled Material Icon Theme atlas");
    let image = ColorImage::from_rgba_unmultiplied([SIDE, SIDE], &png.rgba);
    let handle = Arc::new(ctx.load_texture("material-icons", image, TextureOptions::LINEAR));
    ctx.data_mut(|d| d.insert_temp(key, handle.clone()));
    handle
}

fn paint(p: &Painter, center: Pos2, path: &Path, size: f32, folder: Option<bool>) {
    if size <= 0.0 {
        return;
    }
    let rect = Rect::from_center_size(center, vec2(size, size));
    if !p.clip_rect().intersects(rect) {
        return;
    }
    let id = resolve(path, folder, !p.ctx().style().visuals.dark_mode);
    draw_icon(p,rect,id);
}

pub(crate) fn paint_language(p:&Painter,center:Pos2,id:&str,size:f32) {
    let light=!p.ctx().style().visuals.dark_mode;
    let index=if light{THEME.light.languages.get(id)}else{None}
        .or_else(||THEME.dark.languages.get(id)).copied().unwrap_or(THEME.file);
    let rect=Rect::from_center_size(center,vec2(size,size));
    if size>0. && p.clip_rect().intersects(rect){draw_icon(p,rect,index);}
}

fn draw_icon(p:&Painter,rect:Rect,index:Index){
    let id=index as usize;
    let x = id % COLS * TILE;
    let y = id / COLS * TILE;
    let uv = |n: usize| pos2((x + n) as f32 / SIDE as f32, (y + n) as f32 / SIDE as f32);
    let region = Rect::from_min_max(uv(PAD), uv(TILE - PAD));
    let scale = p.ctx().pixels_per_point();
    let snap = |p: Pos2| (p * scale).round() / scale;
    let rect = Rect::from_min_max(snap(rect.min), snap(rect.max));
    p.image(texture(p.ctx()).id(), rect, region, Color32::WHITE);
}

pub fn paint_file(p: &Painter, center: Pos2, path: &Path, size: f32) {
    paint(p, center, path, size, None);
}

pub fn paint_folder(p: &Painter, center: Pos2, path: &Path, size: f32, open: bool) {
    paint(p, center, path, size, Some(open));
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{LayerId, RawInput};

    fn icon(path: &str, folder: Option<bool>, light: bool) -> &'static str {
        &THEME.names[resolve(Path::new(path), folder, light) as usize]
    }

    #[test]
    fn exact_names_parent_paths_and_compound_extensions_win() {
        for (file, expected) in [
            ("src/main.rs", "rust"),
            ("App.TS", "typescript"),
            ("app.d.ts", "typescript-def"),
            (".env.example", "tune"),
            ("node/package.json", "nodejs"),
            ("README.md", "readme"),
            (".config/graphqlrc", "graphql"),
            ("Cargo.lock", "lock"),
            ("Cargo.toml", "toml"),
            ("document.unknown-format", "file"),
        ] {
            assert_eq!(icon(file, None, false), expected, "{file}");
        }
        assert_eq!(icon("Cargo.toml", None, true), "toml_light");
    }

    #[test]
    fn named_and_fallback_folders_have_open_variants() {
        for (path, closed) in [
            ("src", "folder-src"),
            (".github/workflows", "folder-gh-workflows"),
            ("pkg/NODE_MODULES", "folder-node"),
            ("unknown-folder-123", "folder"),
        ] {
            assert_eq!(icon(path, Some(false), false), closed);
            assert_eq!(icon(path, Some(true), false), format!("{closed}-open"));
        }
    }

    #[test]
    fn all_tiles_are_visible_and_uploaded_once_per_context() {
        let ctx = Context::default();
        let draw = |ctx: &Context| {
            let p = ctx.layer_painter(LayerId::background());
            paint_file(&p, pos2(20., 20.), Path::new("main.rs"), 16.);
            paint_folder(&p, pos2(40., 20.), Path::new("src"), 16., true);
        };
        let output = ctx.run(RawInput::default(), draw);
        let id = texture(&ctx).id();
        let matches: Vec<_> = output
            .textures_delta
            .set
            .iter()
            .filter(|(key, _)| *key == id)
            .collect();
        assert_eq!(matches.len(), 1);
        let eframe::egui::ImageData::Color(image) = &matches[0].1.image;
        assert_eq!(image.size, [SIDE, SIDE]);
        assert_eq!(THEME.names.len(), 1261);
        for (i, name) in THEME.names.iter().enumerate() {
            let x = i % COLS * TILE;
            let y = i / COLS * TILE;
            assert!(
                (PAD..TILE - PAD)
                    .any(|dy| (PAD..TILE - PAD).any(|dx| image[(x + dx, y + dy)].a() > 0)),
                "{name}"
            );
        }
        let output = ctx.run(RawInput::default(), draw);
        assert!(output.textures_delta.set.iter().all(|(key, _)| *key != id));
    }
}
