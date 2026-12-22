//! Windows desktop glyph coverage for the existing egui font atlas.
//!
//! Keep the editor grid, shaped rows, fallback glyphs and draw calls untouched.
//! Only the changed regions of the font texture go through this hook. The
//! stable case (scrolling or typing already cached characters) does no work.
use ab_glyph::{Font, Glyph, OutlinedGlyph, PxScaleFactor};
use eframe::egui::{
    self, Color32, ColorImage, FontDefinitions, FontFamily, FontId, FullOutput, ImageData, Shape,
    TextureId,
};
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{BOOL, Interface, PCWSTR, w};

struct Face {
    native: IDWriteFontFace,
    data: Arc<egui::FontData>,
}

impl Face {
    // Match the system face to the actual font used for layout. Skip a
    // missing or replaced face instead of rendering a different typeface.
    fn open(
        collection: &IDWriteFontCollection,
        defs: &FontDefinitions,
        key: &str,
        name: PCWSTR,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Option<Self> {
        let data = defs.font_data.get(key)?.clone();
        let mut index = 0;
        let mut found = BOOL::default();
        // SAFETY: name is a static, null-terminated family name. Both output
        // pointers are live for the duration of FindFamilyName.
        let native = unsafe {
            collection
                .FindFamilyName(name, &mut index, &mut found)
                .ok()?;
            if !found.as_bool() {
                return None;
            }
            collection
                .GetFontFamily(index)
                .ok()?
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .ok()?
                .CreateFontFace()
                .ok()?
        };
        Some(Self { native, data })
    }
}

// This loader is registered with the process-local factory only. It never
// installs the embedded Codicon font into the user's Windows profile.
struct IconLoader {
    factory: IDWriteFactory,
    loader: IDWriteInMemoryFontFileLoader,
}

impl IconLoader {
    fn open(engine: &IDWriteFactory, defs: &FontDefinitions) -> Option<(Self, Face)> {
        let data = defs.font_data.get("codicon")?.clone();
        let size = u32::try_from(data.font.len()).ok()?;
        let factory: IDWriteFactory5 = engine.cast().ok()?;
        // SAFETY: DirectWrite owns the memory loader. A null owner makes it
        // copy the bundled, immutable font bytes. Drop unregisters the loader
        // on all return paths after RegisterFontFileLoader succeeds.
        unsafe {
            let loader = factory.CreateInMemoryFontFileLoader().ok()?;
            engine.RegisterFontFileLoader(&loader).ok()?;
            let registered = Self {
                factory: engine.clone(),
                loader,
            };
            let file = registered
                .loader
                .CreateInMemoryFontFileReference(engine, data.font.as_ptr().cast(), size, None)
                .ok()?;
            let native = engine
                .CreateFontFace(
                    DWRITE_FONT_FACE_TYPE_TRUETYPE,
                    &[Some(file)],
                    0,
                    DWRITE_FONT_SIMULATIONS_NONE,
                )
                .ok()?;
            Some((registered, Face { native, data }))
        }
    }
}

impl Drop for IconLoader {
    fn drop(&mut self) {
        // SAFETY: both interfaces are still owned by this registration.
        unsafe {
            let _ = self.factory.UnregisterFontFileLoader(&self.loader);
        }
    }
}

#[derive(Clone, Copy)]
struct Tile {
    origin: [usize; 2],
    size: [usize; 2],
    offset: [i32; 2],
    ch: char,
    em: f32,
}

impl Tile {
    /// The atlas uses quarter-pixel horizontal offsets that aren't part
    /// of the public row layout. Match against the original coverage. If
    /// any glyph comes from a fallback or a different scale, leave it alone.
    fn position(self, face: &Face, source: &[Color32], dark: bool) -> Option<(u16, f32)> {
        let font =
            ab_glyph::FontRef::try_from_slice_and_index(&face.data.font, face.data.index).ok()?;
        let id = font.glyph_id(self.ch);
        if id.0 == 0 {
            return None;
        }
        let outline = font.outline(id)?;
        let scale = self.em / font.units_per_em()?;
        let factor = PxScaleFactor {
            horizontal: scale,
            vertical: scale,
        };
        let [w, h] = self.size;
        let alpha = if dark {
            egui::epaint::AlphaFromCoverage::Gamma(0.7)
        } else {
            egui::epaint::AlphaFromCoverage::Linear
        };
        let mut check = vec![0u8; source.len()];
        for subpixel in [0., 0.25, 0.5, 0.75] {
            let glyph = Glyph {
                id,
                scale: 0.0.into(),
                position: ab_glyph::point(subpixel, 0.),
            };
            let drawn = OutlinedGlyph::new(glyph, outline.clone(), factor);
            let bounds = drawn.px_bounds();
            if [bounds.min.x as i32, bounds.min.y as i32] != self.offset
                || [bounds.width() as usize, bounds.height() as usize] != [w, h]
            {
                continue;
            }
            check.fill(0);
            drawn.draw(|x, y, v| {
                check[x as usize + y as usize * w] = alpha.color_from_coverage(v).a()
            });
            if check
                .iter()
                .zip(source)
                .all(|(&x, c)| x.abs_diff(c.a()) <= 1)
            {
                return Some((id.0, subpixel));
            }
        }
        None
    }
}

struct Raster {
    engine: IDWriteFactory,
    faces: [Option<Face>; 5],
    _icons: Option<IconLoader>,
    geometry: DWRITE_PIXEL_GEOMETRY,
    strength: f32,
    mode: DWRITE_RENDERING_MODE,
    gamma: f32,
    dark: bool,
    // Updates may partially overwrite an older row of glyphs.
    mapped: HashMap<[usize; 2], (Tile, Vec<Color32>)>,
}

pub(super) fn configure(ctx: &egui::Context, defs: &FontDefinitions) {
    #[cfg(feature = "visual-tests")]
    if std::env::var("OXIDE_TEST_TEXT").as_deref() == Ok("off") {
        return;
    }
    if let Some(raster) = Raster::new(defs) {
        ctx.add_plugin(raster);
    }
}
impl Raster {
    fn new(defs: &FontDefinitions) -> Option<Self> {
        // SAFETY: the shared factory owns its COM interfaces. Collections,
        // faces and the factory have independent, reference-counted lifetimes.
        let engine: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()? };
        let mut collection = None;
        let params = unsafe {
            engine
                .GetSystemFontCollection(&mut collection, false)
                .ok()?;
            engine.CreateRenderingParams().ok()?
        };
        let collection = collection?;
        let (icons, codicon) = IconLoader::open(&engine, defs).unzip();
        let faces = [
            Face::open(
                &collection,
                defs,
                "segoeui.ttf",
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
            ),
            Face::open(
                &collection,
                defs,
                "system-semibold",
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
            ),
            Face::open(
                &collection,
                defs,
                "consola.ttf",
                w!("Consolas"),
                DWRITE_FONT_WEIGHT_NORMAL,
            ),
            Face::open(
                &collection,
                defs,
                "mono-bold",
                w!("Consolas"),
                DWRITE_FONT_WEIGHT_BOLD,
            ),
            codicon,
        ];
        if faces.iter().all(Option::is_none) {
            return None;
        }
        let (geometry, strength) =
            unsafe { (params.GetPixelGeometry(), params.GetClearTypeLevel()) };
        let mode = DWRITE_RENDERING_MODE_NATURAL;
        let gamma = 0.60;
        #[cfg(feature = "visual-tests")]
        let (mode, gamma, strength) = {
            let mode = if std::env::var_os("OXIDE_TEST_SYMMETRIC").is_some() {
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC
            } else {
                mode
            };
            let gamma = std::env::var("OXIDE_TEST_GAMMA")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(gamma);
            let strength = std::env::var("OXIDE_TEST_RGB")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(strength);
            (mode, gamma, strength)
        };
        Some(Self {
            engine,
            faces,
            _icons: icons,
            geometry,
            strength,
            mode,
            gamma,
            dark: true,
            mapped: HashMap::new(),
        })
    }
    fn bitmap(&self, tile: Tile, font: &FontId, source: &[Color32]) -> Option<Vec<Color32>> {
        let face = match &font.family {
            _ if matches!(tile.ch as u32, 0xe000..=0xf8ff) => 4,
            FontFamily::Proportional => 0,
            FontFamily::Monospace => 2,
            FontFamily::Name(s) if &**s == "semibold" => 1,
            FontFamily::Name(s) if &**s == "overlay-mono" => 2,
            FontFamily::Name(s) if matches!(&**s, "mono-bold" | "overlay-mono-bold") => 3,
            _ => return None,
        };
        let mono = matches!(face, 2 | 3);
        let face = self.faces[face].as_ref()?;
        let (id, x) = tile.position(face, source, self.dark)?;
        let mut native = 0u16;
        // SAFETY: exactly one valid code point and one writable glyph index.
        unsafe {
            face.native
                .GetGlyphIndices(&(tile.ch as u32), 1, &mut native)
                .ok()?;
        }
        if id != native {
            return None;
        }
        let advance = 0.;
        let mut run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(face.native.clone())),
            fontEmSize: tile.em,
            glyphCount: 1,
            glyphIndices: &native,
            glyphAdvances: &advance,
            ..Default::default()
        };
        // SAFETY: the face, glyph, and advance live through this call.
        // Release the cloned face once on both success and failure.
        let analysis = unsafe {
            let result = self.engine.CreateGlyphRunAnalysis(
                &run,
                1.,
                None,
                self.mode,
                DWRITE_MEASURING_MODE_NATURAL,
                x,
                0.,
            );
            ManuallyDrop::drop(&mut run.fontFace);
            result.ok()?
        };
        let [left, top] = tile.offset;
        let [w, h] = tile.size;
        let rect = RECT {
            left,
            top,
            right: left + w as i32,
            bottom: top + h as i32,
        };
        let mut subpixels = vec![0u8; 3 * w * h];
        // SAFETY: the texture is sized for exactly three bytes per pixel.
        unsafe {
            analysis
                .CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &rect, &mut subpixels)
                .ok()?;
        }
        if subpixels.iter().all(|v| *v == 0) {
            return None;
        }
        let overlay = matches!(&font.family, FontFamily::Name(name) if name.starts_with("overlay-"));
        let level = if self.dark && !overlay && self.geometry != DWRITE_PIXEL_GEOMETRY_FLAT {
            self.strength.clamp(0., 1.) * if mono { 0.88 } else { 0.76 }
        } else {
            0.
        };
        let gamma = if !self.dark {
            1.0
        } else if mono {
            self.gamma
        } else {
            0.72
        };
        let bgr = self.geometry == DWRITE_PIXEL_GEOMETRY_BGR;
        let pixels = subpixels
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| {
                let alpha = |c: u8| (c as f32 / 255.0).powf(gamma) * 255.;
                let [r, g, b] = [alpha(p[0]), alpha(p[1]), alpha(p[2])];
                let avg = (r + g + b) / 3.;
                let mix = |value: f32| (avg + level * (value - avg)).round() as u8;
                let (r, b) = if bgr { (b, r) } else { (r, b) };
                Color32::from_rgba_premultiplied(mix(r), mix(g), mix(b), avg.round() as u8)
            })
            .collect();
        Some(pixels)
    }

    fn visit(&mut self, shape: &Shape, patch: &mut Patch<'_>, scale: f32) {
        let text = match shape {
            Shape::Text(text) => text,
            Shape::Vec(group) => {
                for child in group {
                    self.visit(child, patch, scale);
                }
                return;
            }
            _ => return,
        };
        let mut sections = text.galley.job.sections.iter();
        let Some(mut section) = sections.next() else {
            return;
        };
        let mut byte = 0;
        for row in &text.galley.rows {
            for glyph in &row.glyphs {
                while section.byte_range.end <= byte {
                    let Some(next) = sections.next() else { return };
                    section = next;
                }
                byte += glyph.chr.len_utf8();
                if !glyph.chr.is_ascii_graphic()
                    && !matches!(glyph.chr as u32,0xa0..=0x024f | 0xe000..=0xf8ff)
                {
                    continue;
                }
                let uv = glyph.uv_rect;
                let origin = uv.min.map(usize::from);
                if origin[0] < patch.min[0]
                    || origin[1] < patch.min[1]
                    || usize::from(uv.max[0]) > patch.end[0]
                    || usize::from(uv.max[1]) > patch.end[1]
                    || self.mapped.contains_key(&origin)
                {
                    continue;
                }
                let size = [
                    usize::from(uv.max[0] - uv.min[0]),
                    usize::from(uv.max[1] - uv.min[1]),
                ];
                if size.contains(&0) || size.iter().any(|&v| v > 96) {
                    continue;
                }
                let font = &section.format.font_id;
                let em = font.size * scale;
                if !(8.0..=48.0).contains(&em) {
                    continue;
                }
                let offset = [
                    (uv.offset.x * scale).round() as i32,
                    (uv.offset.y * scale).round() as i32,
                ];
                let tile = Tile {
                    origin,
                    size,
                    offset,
                    ch: glyph.chr,
                    em,
                };
                let Some(bitmap) = self.bitmap(tile, font, &patch.colors(tile)) else {
                    continue;
                };
                patch.write(tile, &bitmap);
                self.mapped.insert(origin, (tile, bitmap));
            }
            if row.ends_with_newline {
                byte += 1;
            }
        }
    }
}

struct Patch<'a> {
    min: [usize; 2],
    end: [usize; 2],
    image: &'a mut ColorImage,
}

impl Patch<'_> {
    fn colors(&self, tile: Tile) -> Vec<Color32> {
        let [x, y] = tile.origin;
        let [w, h] = tile.size;
        let mut rows = Vec::with_capacity(w * h);
        for py in y..y + h {
            let i = (py - self.min[1]) * self.image.size[0] + x - self.min[0];
            rows.extend_from_slice(&self.image.pixels[i..i + w]);
        }
        rows
    }

    fn write(&mut self, tile: Tile, colors: &[Color32]) {
        let [x, y] = tile.origin;
        let [w, h] = tile.size;
        let l = x.max(self.min[0]);
        let r = (x + w).min(self.end[0]);
        if l >= r {
            return;
        }
        for py in y.max(self.min[1])..(y + h).min(self.end[1]) {
            let src = (py - y) * w + l - x;
            let dst = (py - self.min[1]) * self.image.size[0] + l - self.min[0];
            self.image.pixels[dst..dst + (r - l)].copy_from_slice(&colors[src..src + (r - l)]);
        }
    }
}

impl egui::Plugin for Raster {
    fn debug_name(&self) -> &'static str {
        "Windows desktop font rasterizer"
    }
    fn on_begin_pass(&mut self, ctx: &egui::Context) {
        self.dark = ctx.style().visuals.dark_mode;
    }
    fn output_hook(&mut self, out: &mut FullOutput) {
        for (tex, delta) in &mut out.textures_delta.set {
            if *tex != TextureId::default() {
                continue;
            }
            if delta.pos.is_none() {
                self.mapped.clear();
            }
            let min = delta.pos.unwrap_or_default();
            let ImageData::Color(image) = &mut delta.image;
            let end = [min[0] + image.size[0], min[1] + image.size[1]];
            let mut patch = Patch {
                min,
                end,
                image: Arc::make_mut(image),
            };
            for (tile, colors) in self.mapped.values() {
                if tile.origin[1] < end[1] && tile.origin[1] + tile.size[1] > min[1] {
                    patch.write(*tile, colors);
                }
            }
            for clipped in &out.shapes {
                self.visit(&clipped.shape, &mut patch, out.pixels_per_point);
            }
        }
    }
}
