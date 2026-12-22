//! Artwork for the workbench, extension gallery and registries.
//! Remote images are decoded under size limits, without resolving external SVG resources.
use eframe::egui::{
    Color32, ColorImage, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2, pos2,
};
use std::io::Cursor;

pub fn logo(p: &Painter, center: Pos2, side: f32) {
    let key = Id::new("oxide-app-mark");
    let handle = p
        .ctx()
        .data(|d| d.get_temp::<TextureHandle>(key))
        .unwrap_or_else(|| {
            let color = decode(include_bytes!("../assets/mark.png"), 64).expect("Oxide app icon");
            let handle = p.ctx().load_texture("Oxide", color, TextureOptions::LINEAR);
            p.ctx().data_mut(|d| d.insert_temp(key, handle.clone()));
            handle
        });
    paint(
        p,
        &handle,
        Rect::from_center_size(center, Vec2::splat(side)),
    );
}

pub fn paint(p: &Painter, texture: &TextureHandle, rect: Rect) {
    let size = texture.size_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    p.image(
        texture.id(),
        Rect::from_center_size(rect.center(), size * scale),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}

pub fn decode(bytes: &[u8], side: u32) -> Option<ColorImage> {
    if bytes.is_empty() || bytes.len() > 1024 * 1024 || !(1..=512).contains(&side) {
        return None;
    }
    if bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(&[0xff, 0xd8])
        || bytes.starts_with(b"RIFF")
    {
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limit = image::Limits::default();
        limit.max_image_width = Some(2048);
        limit.max_image_height = Some(2048);
        limit.max_alloc = Some(24 * 1024 * 1024);
        reader.limits(limit);
        let img = reader.decode().ok()?;
        let thumb = if img.width() > side || img.height() > side {
            img.thumbnail(side, side)
        } else {
            img
        }
        .to_rgba8();
        return Some(ColorImage::from_rgba_unmultiplied(
            [thumb.width() as usize, thumb.height() as usize],
            thumb.as_raw(),
        ));
    }
    use resvg::{tiny_skia, usvg};
    if bytes.len() > 192 * 1024 {
        return None;
    }
    let svg = std::str::from_utf8(bytes).ok()?;
    if !svg.contains("<svg")
        || svg.contains("<!ENTITY")
        || svg.contains("<filter")
        || svg.contains("<image")
        || svg.contains("<script")
    {
        return None;
    }
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let options = usvg::Options {
        max_depth: 32,
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &options, &resolvers).ok()?;
    let size = tree.size();
    let scale = side as f32 / size.width().max(size.height());
    if !scale.is_finite() || !(0.0001..=2048.).contains(&scale) {
        return None;
    }
    let mut surface = tiny_skia::Pixmap::new(side, side)?;
    let left = (side as f32 - size.width() * scale) * 0.5;
    let top = (side as f32 - size.height() * scale) * 0.5;
    let t = tiny_skia::Transform::from_scale(scale, scale).post_translate(left, top);
    resvg::render(&tree, t, &mut surface.as_mut());
    let mut rgba = surface.take();
    if !rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0) {
        return None;
    }
    // Dark monochrome registry marks disappear against dark panels.
    let dark = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 127)
        .all(|p| p[..3].iter().all(|c| *c < 70));
    if dark {
        for p in rgba.as_chunks_mut::<4>().0 {
            let v = p[3].saturating_sub(p[3] / 10);
            p[..3].fill(v);
        }
    }
    Some(ColorImage::from_rgba_premultiplied(
        [side as usize, side as usize],
        &rgba,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raster_and_vector_use_bounded_surfaces() {
        let a = decode(include_bytes!("../assets/oxide.svg"), 40).unwrap();
        assert_eq!(a.size, [40, 40]);
        let b = decode(include_bytes!("../assets/mark.png"), 32).unwrap();
        assert_eq!(b.size, [32, 32]);
        assert!(decode(b"<svg><image href='file:/etc/passwd'/></svg>", 32).is_none());
        assert!(decode(b"<!doctype html>", 32).is_none());
        assert!(decode(&vec![0; 1024 * 1024 + 1], 32).is_none());
    }
}
