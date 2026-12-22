//! Decode into passive RGBA buffers on a worker. Explicitly bound source
//! bytes, decoded dimensions, animation frames and process-wide pixel storage.
use super::*;
use ::image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::{Cursor, Read};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::thread;

pub(super) const MAX_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_VECTOR: usize = 1024 * 1024;
const MAX_SIDE: u32 = 8192;
const PIXEL_LIMIT: usize = 16 * 1024 * 1024;
const LINK_LIMIT: usize = 4 * 1024 * 1024;
const FRAME_LIMIT: usize = 120;
const SHARED_LIMIT: usize = 48 * 1024 * 1024;
static RESIDENT: AtomicUsize = AtomicUsize::new(0);
static DECODER: Mutex<()> = Mutex::new(());
const TOO_BIG: &str = "Image exceeds the preview size limit.";
const CANCELLED: &str = "Image preview closed.";
type Result<T> = std::result::Result<T, String>;
type Reader = Box<dyn FnOnce() -> std::io::Result<Vec<u8>> + Send>;

struct Reservation(usize);
impl Reservation {
    fn new(n: usize) -> Result<Self> {
        RESIDENT
            .try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                v.checked_add(n).filter(|sum| *sum <= SHARED_LIMIT)
            })
            .map_err(|_| "Close another image preview to free its pixel cache.".to_owned())?;
        Ok(Self(n))
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        RESIDENT.fetch_sub(self.0, Ordering::AcqRel);
    }
}
pub(super) struct Frame {
    pub pixels: Arc<ColorImage>,
    pub delay: Duration,
    _resident: Reservation,
}
pub(super) struct Picture {
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub format: &'static str,
    pub frames: Vec<Frame>,
    pub limited: bool,
    pub transparent: bool,
}
impl Picture {
    fn init(size: (u32, u32), limit: usize, filesize: usize, format: &'static str) -> Result<Self> {
        let (width, height) = size;
        if width == 0
            || height == 0
            || width > MAX_SIDE
            || height > MAX_SIDE
            || width as u64 * height as u64 > limit as u64
        {
            return Err(TOO_BIG.into());
        }
        Ok(Self {
            width,
            height,
            bytes: filesize,
            format,
            frames: Vec::new(),
            limited: false,
            transparent: false,
        })
    }
    fn push(&mut self, raw: &[u8], premultiplied: bool, delay: Duration) -> Result<()> {
        let dimensions = [self.width as usize, self.height as usize];
        let total = dimensions[0] * dimensions[1];
        if raw.len() != total * 4 {
            return Err("Invalid frame dimensions.".into());
        }
        let memory = Reservation::new(total)?;
        self.transparent |= raw.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
        let pixels = if premultiplied {
            ColorImage::from_rgba_premultiplied(dimensions, raw)
        } else {
            ColorImage::from_rgba_unmultiplied(dimensions, raw)
        };
        self.frames.push(Frame {
            pixels: Arc::new(pixels),
            delay,
            _resident: memory,
        });
        Ok(())
    }
    fn animate(
        mut self,
        frames: ::image::Frames<'_>,
        limit: usize,
        stop: &AtomicBool,
    ) -> Result<Self> {
        let count = (limit / (self.width as usize * self.height as usize)).clamp(1, FRAME_LIMIT);
        for source in frames.take(count) {
            if stop.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            let frame = source.map_err(|e| e.to_string())?;
            if frame.buffer().dimensions() != (self.width, self.height) {
                return Err("Animation has an invalid frame size.".into());
            }
            let (n, d) = frame.delay().numer_denom_ms();
            let delay = (n as f64 / d.max(1) as f64).clamp(10., 60000.);
            self.push(
                frame.buffer(),
                false,
                Duration::from_secs_f64(delay / 1000.),
            )?;
        }
        if self.frames.is_empty() {
            return Err("No image frames were found.".into());
        }
        self.limited = self.frames.len() == count;
        Ok(self)
    }
}

fn vector(raw: &[u8], pixel_limit: usize) -> Result<Picture> {
    if raw.len() > MAX_VECTOR {
        return Err(TOO_BIG.into());
    }
    let text = std::str::from_utf8(raw).map_err(|_| "Expected UTF-8 SVG source.")?;
    let lower = text.to_ascii_lowercase();
    // Never pass DTDs or references to a renderer, even a local resolver.
    // Inline fills referencing a gradient ID are safe and remain supported.
    if [
        "<!doctype",
        "<!entity",
        "href",
        "<script",
        "<foreignobject",
        "<image",
        "<use",
        "<filter",
        "<pattern",
        "<animate",
        "@import",
        "javascript:",
        "data:",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || lower.matches('<').count() > 8192
    {
        return Err("This SVG contains unsupported references or active elements. Open the source to inspect it.".into());
    }
    let opts = resvg::usvg::Options {
        max_depth: 64,
        ..Default::default()
    };
    let resolvers = resvg::usvg::Resolvers {
        image_href: resvg::usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let svg = resvg::usvg::Tree::from_str(text, &opts, &resolvers).map_err(|e| e.to_string())?;
    let size = svg.size().to_int_size();
    let mut image = Picture::init((size.width(), size.height()), pixel_limit, raw.len(), "SVG")?;
    let mut map = resvg::tiny_skia::Pixmap::new(image.width, image.height).ok_or(TOO_BIG)?;
    resvg::render(
        &svg,
        resvg::tiny_skia::Transform::identity(),
        &mut map.as_mut(),
    );
    image.push(map.data(), true, Duration::ZERO)?;
    Ok(image)
}

pub(super) fn decode(raw: &[u8], svg: bool, linked: bool, stop: &AtomicBool) -> Result<Picture> {
    let limit = if linked { LINK_LIMIT } else { PIXEL_LIMIT };
    if stop.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    if raw.len() > MAX_BYTES {
        return Err(TOO_BIG.into());
    }
    if svg {
        return vector(raw, limit);
    }
    let format = ::image::guess_format(raw).map_err(|_| "Unrecognized image format.")?;
    let label = match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::WebP => "WebP",
        ImageFormat::Gif => "GIF",
        ImageFormat::Bmp => "BMP",
        ImageFormat::Ico => "ICO",
        _ => return Err("Unsupported image format.".into()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some((limit as u64 * 8).min(96 * 1024 * 1024));
    if format == ImageFormat::Gif {
        let mut reader =
            ::image::codecs::gif::GifDecoder::new(Cursor::new(raw)).map_err(|e| e.to_string())?;
        reader.set_limits(limits).map_err(|e| e.to_string())?;
        return Picture::init(reader.dimensions(), limit, raw.len(), label)?.animate(
            reader.into_frames(),
            limit,
            stop,
        );
    }
    if format == ImageFormat::Png {
        let reader =
            ::image::codecs::png::PngDecoder::with_limits(Cursor::new(raw), limits.clone())
                .map_err(|e| e.to_string())?;
        let preview = Picture::init(reader.dimensions(), limit, raw.len(), label)?;
        if reader.is_apng().unwrap_or(false) {
            return preview.animate(
                reader.apng().map_err(|e| e.to_string())?.into_frames(),
                limit,
                stop,
            );
        }
    }
    if format == ImageFormat::WebP {
        let mut reader =
            ::image::codecs::webp::WebPDecoder::new(Cursor::new(raw)).map_err(|e| e.to_string())?;
        reader
            .set_limits(limits.clone())
            .map_err(|e| e.to_string())?;
        let preview = Picture::init(reader.dimensions(), limit, raw.len(), label)?;
        if reader.has_animation() {
            return preview.animate(reader.into_frames(), limit, stop);
        }
    }
    let mut loader = ImageReader::with_format(Cursor::new(raw), format);
    loader.limits(limits);
    let mut reader = loader.into_decoder().map_err(|e| e.to_string())?;
    Picture::init(reader.dimensions(), limit, raw.len(), label)?;
    if reader.total_bytes() > 96 * 1024 * 1024 {
        return Err(TOO_BIG.into());
    }
    let orient = reader.orientation().ok();
    let mut bitmap = DynamicImage::from_decoder(reader).map_err(|e| e.to_string())?;
    if stop.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    if let Some(orient) = orient {
        bitmap.apply_orientation(orient);
    }
    let mut picture = Picture::init((bitmap.width(), bitmap.height()), limit, raw.len(), label)?;
    picture.push(bitmap.into_rgba8().as_raw(), false, Duration::ZERO)?;
    Ok(picture)
}

pub(super) struct Loader {
    tx: Arc<AtomicBool>,
    receive: mpsc::Receiver<Result<Picture>>,
}
impl Drop for Loader {
    fn drop(&mut self) {
        self.tx.store(true, Ordering::Release);
    }
}
impl Loader {
    pub fn new(ctx: &Context, reader: Reader, svg: bool, linked: bool) -> Result<Self> {
        let tx = Arc::new(AtomicBool::new(false));
        let stop = tx.clone();
        let ctx = ctx.clone();
        let (send, receive) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("image-preview".into())
            .spawn(move || {
                let _guard = DECODER.lock().unwrap_or_else(|e| e.into_inner());
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let result = reader()
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| decode(&bytes, svg, linked, &stop));
                let _ = send.send(result);
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { tx, receive })
    }
    pub fn local(ctx: &Context, path: PathBuf, base: PathBuf) -> Result<Self> {
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if !bitmap(&ext) && ext != "svg" {
            return Err("Unsupported local image format.".into());
        }
        let svg = ext == "svg";
        Self::new(
            ctx,
            Box::new(move || {
                super::links::local_file(&path, &base)?;
                let file = fs::File::open(path)?;
                let max = if svg { MAX_VECTOR } else { MAX_BYTES / 2 };
                if file.metadata()?.len() > max as u64 {
                    return Err(std::io::Error::other(TOO_BIG));
                }
                let mut bytes = Vec::new();
                file.take(max as u64 + 1).read_to_end(&mut bytes)?;
                if bytes.len() > max {
                    return Err(std::io::Error::other(TOO_BIG));
                }
                Ok(bytes)
            }),
            svg,
            true,
        )
    }
    pub fn poll(&self) -> Option<Result<Picture>> {
        match self.receive.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Image decoder stopped.".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

pub(super) struct Texture {
    pub image: Picture,
    pub handle: TextureHandle,
    frame: usize,
    next: f64,
    pub playing: bool,
}
impl Texture {
    pub fn copy(&self, ctx: &Context) {
        ctx.copy_image((*self.image.frames[self.frame].pixels).clone());
    }
    pub fn new(ctx: &Context, image: Picture) -> Result<Self> {
        if image.width.max(image.height) as usize > ctx.input(|i| i.max_texture_side) {
            return Err(TOO_BIG.into());
        }
        let handle = ctx.load_texture(
            "local-preview",
            image.frames[0].pixels.clone(),
            TextureOptions::LINEAR,
        );
        let next = ctx.input(|i| i.time) + image.frames[0].delay.as_secs_f64();
        let playing = image.frames.len() > 1;
        Ok(Self {
            image,
            handle,
            frame: 0,
            next,
            playing,
        })
    }
    pub fn tick(&mut self, ctx: &Context) {
        if !self.playing {
            return;
        }
        let now = ctx.input(|i| i.time);
        if now >= self.next {
            self.frame = (self.frame + 1) % self.image.frames.len();
            let frame = &self.image.frames[self.frame];
            self.next = now + frame.delay.as_secs_f64();
            self.handle
                .set(frame.pixels.clone(), TextureOptions::LINEAR);
        }
        ctx.request_repaint_after(Duration::from_secs_f64((self.next - now).clamp(0.001, 60.)));
    }
    pub fn dimensions(&self) -> Vec2 {
        vec2(self.image.width as f32, self.image.height as f32)
    }
}
