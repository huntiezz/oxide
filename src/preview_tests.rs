use super::*;
use std::io::Cursor;
use std::sync::atomic::AtomicBool;
use std::thread;
const MARK: &[u8] = include_bytes!("../assets/mark.png");
const SVG: &[u8] = include_bytes!("../assets/oxide.svg");
const SAMPLE: &str = "# Aurora\n\nSee [Usage](#usage).\n\n## Usage\n\n- [ ] Check the timeline\n- [x] Paint frames\n\n![Mark](mark.png)\n\n[Open local file](src/data.txt)\n\n[External site](https://example.com)\n";
fn decode_picture(raw: &[u8], svg: bool) -> Result<decode::Picture, String> {
    decode::decode(raw, svg, false, &AtomicBool::new(false))
}
#[test]
fn raster_formats_and_local_mark_load_as_rgba() {
    let png = decode_picture(MARK, false).unwrap();
    assert_eq!((png.width, png.height), (64, 64));
    assert_eq!(png.format, "PNG");
    assert!(png.transparent);
    assert_eq!(png.frames[0].pixels.pixels.len(), 4096);
    for (format, label) in [
        (::image::ImageFormat::Bmp, "BMP"),
        (::image::ImageFormat::Ico, "ICO"),
        (::image::ImageFormat::Png, "PNG"),
        (::image::ImageFormat::Jpeg, "JPEG"),
        (::image::ImageFormat::WebP, "WebP"),
        (::image::ImageFormat::Gif, "GIF"),
    ] {
        let mut output = Cursor::new(Vec::new());
        let data = if label == "JPEG" {
            ::image::DynamicImage::new_rgb8(8, 8)
        } else {
            ::image::DynamicImage::new_rgba8(8, 8)
        };
        data.write_to(&mut output, format).unwrap();
        let picture = decode_picture(output.get_ref(), false).unwrap();
        assert_eq!(picture.format, label);
        assert_eq!((picture.width, picture.height), (8, 8));
        assert_eq!(picture.frames.len(), 1);
    }
}

fn gif(n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = ::image::codecs::gif::GifEncoder::new(&mut out);
    for i in 0..n {
        let pixels = ::image::RgbaImage::from_pixel(2, 2, ::image::Rgba([i as u8, 80, 40, 255]));
        encoder
            .encode_frame(::image::Frame::from_parts(
                pixels,
                0,
                0,
                ::image::Delay::from_numer_denom_ms(90, 1),
            ))
            .unwrap();
    }
    drop(encoder);
    out
}

#[test]
fn animated_frames_are_bounded_and_keep_timing() {
    let bitmap = decode_picture(&gif(3), false).unwrap();
    assert_eq!(bitmap.frames.len(), 3);
    assert!(!bitmap.limited);
    assert_eq!(bitmap.frames[0].delay, Duration::from_millis(90));
    let limited = decode_picture(&gif(137), false).unwrap();
    assert_eq!(limited.frames.len(), 120);
    assert!(limited.limited);
    assert!(decode::decode(MARK, false, true, &AtomicBool::new(true)).is_err());
}

#[test]
fn vector_preview_is_passive_and_rejects_resource_references_and_big_images() {
    let logo = decode_picture(SVG, true).unwrap();
    assert_eq!(logo.format, "SVG");
    assert!(logo.width > 0 && logo.height > 0 && logo.transparent);
    for xml in [
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8000\" height=\"8000\"><rect width=\"8\" height=\"8\"/></svg>",
        "<!DOCTYPE svg><svg/>",
        "<svg><foreignObject>content</foreignObject></svg>",
        "<svg><image href=\"file:///private.txt\"/></svg>",
        "<svg><image href=\"https://example.com/art.png\"/></svg>",
        "<svg><script>alert()</script></svg>",
        "<svg><use href=\"#cyclic\"/></svg>",
    ] {
        assert!(decode_picture(xml.as_bytes(), true).is_err(), "{xml}");
    }
    assert!(decode_picture(b"bad image", false).is_err());
    let mut huge = gif(1);
    huge[6..10].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    assert!(decode_picture(&huge, false).is_err());
}

#[test]
fn markdown_model_keeps_offsets_tables_code_task_markers_and_stable_anchors() {
    let text = format!(
        "{SAMPLE}\n## Usage\n\n**Bold** and *italic* and ~~old~~\n\n> Quote\n\n| A | B |\n|---|---:|\n| a | b |\n\n```rust\nfn hello() {{}}\n```\n\n<script>do_not_run()</script>\n"
    );
    let page = document::parse(&text).unwrap();
    assert_eq!(page.anchors["aurora"], 0);
    assert!(page.anchors["usage"] < page.anchors["usage-1"]);
    assert_eq!(page.blocks.iter().filter(|b| b.task.is_some()).count(), 2);
    for b in &page.blocks {
        if let Some(task) = b.task {
            assert_eq!(
                text.as_bytes()[task.byte],
                if task.checked { b'x' } else { b' ' }
            );
        }
        assert!(text.is_char_boundary(b.start));
    }
    assert!(page.blocks.iter().any(|b| b.quote > 0));
    assert!(page.blocks.iter().any(
        |b| matches!(&b.kind,document::Kind::Table(t) if t.rows.len()==2 && t.align.len()==2)
    ));
    assert!(page.blocks.iter().any(|b|matches!(&b.kind,document::Kind::Code(lang,value) if lang=="rust" && value=="fn hello() {}")));
    assert!(page.blocks.iter().any(
        |b| matches!(&b.kind,document::Kind::Picture(path,desc) if path=="mark.png" && desc=="Mark")
    ));
    assert!(
        !page.blocks.iter().any(
            |b| matches!(&b.kind,document::Kind::Body(body) if body.text.contains("do_not_run"))
        )
    );
    assert!(document::parse(&"m".repeat(document::SIZE + 1)).is_err());
    assert!(document::parse(&"quote\n\n".repeat(9000)).is_err());
}

#[test]
fn local_assets_and_links_are_confined_even_after_percent_decoding() {
    use links::Destination::*;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("docs");
    fs::create_dir(&dir).unwrap();
    let readme = dir.join("README.md");
    let file = root.path().join("space name.txt");
    fs::write(&file, b"local").unwrap();
    let project = Project::open(root.path().to_owned(), true, false);
    let links = links::Base::new(&project, Some(&readme));
    assert_eq!(
        links.resolve("#code%20section"),
        Anchor("code section".into())
    );
    assert_eq!(
        links.resolve("../space%20name.txt#section"),
        Local {
            path: file.clone(),
            root: root.path().to_owned(),
            fragment: "section".into()
        }
    );
    assert_eq!(
        links.resolve("https://example.com"),
        Browser("https://example.com/".into())
    );
    for url in [
        "//host",
        "\\\\network\\file",
        "javascript:void(0)",
        "command:workbench.action",
        "file:/tmp/a",
        "data:image/png;base64,abc",
        "../../outside",
        "../%2e%2e/out",
        "/file",
        r"c:\file",
        "%2f%2fnetwork",
        "image%3aads",
        "https://user:pass@example.com",
        "a%00b",
    ] {
        assert_eq!(links.resolve(url), Disabled, "{url}");
    }
    links::local_file(&file, root.path()).unwrap();
    assert!(links::local_file(&file, &dir).is_err());
    assert!(links::local_file(&dir.join("../space name.txt"), &dir).is_err());
    #[cfg(unix)]
    {
        let linked = dir.join("alias");
        std::os::unix::fs::symlink(&file, &linked).unwrap();
        assert!(links::local_file(&linked, &dir).is_err());
    }
}

struct Workbench {
    app: App,
    ctx: Context,
    temp: tempfile::TempDir,
    path: PathBuf,
    urls: Vec<String>,
}
impl Workbench {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let ctx = Context::default();
        let temp = tempfile::Builder::new()
            .prefix("oxide media ")
            .tempdir()
            .unwrap();
        let path = temp.path().join(name);
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(temp.path().join("src/data.txt"), "Local document").unwrap();
        fs::write(temp.path().join("mark.png"), MARK).unwrap();
        fs::write(&path, bytes).unwrap();
        let mut app = App::new(&ctx, temp.path().into(), vec![path.clone()], None);
        app.prefs.auto_tools = false;
        app.visual_test = true;
        app.trusted = false;
        app.banner = false;
        let mut w = Self {
            app,
            ctx,
            temp,
            path,
            urls: Vec::new(),
        };
        w.frame(vec![]);
        w.frame(vec![]);
        w
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            events,
            focused: true,
            ..Default::default()
        };
        let out = self.ctx.run(raw, |ctx| self.app.render(ctx));
        for event in &out.platform_output.commands {
            if let egui::OutputCommand::OpenUrl(open) = event {
                self.urls.push(open.url.clone());
            }
        }
        out
    }
    fn command(&mut self, action: Action) {
        self.app.action(&self.ctx, action);
        self.frame(vec![]);
    }
    fn key(&mut self, key: Key, mods: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                modifiers: mods,
                physical_key: Some(key),
                pressed,
                repeat: false,
            }]);
        }
    }
    fn ready(&mut self, right: bool) {
        let start = Instant::now();
        loop {
            self.frame(vec![]);
            let d = self.app.doc();
            if let Some((_, v)) = d.group_cursor(right)
                && match &v.preview {
                    Some(State::Markdown(m)) => m.ready(d.b.revision),
                    Some(State::Image(img)) => img.status().is_some(),
                    None => false,
                }
            {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "No completed preview: {} {}",
                self.app.doc().title,
                right
            );
            thread::sleep(Duration::from_millis(6));
        }
        self.frame(vec![]);
    }
    fn text(&mut self, s: &str) -> Rect {
        self.frame(vec![]);
        let out = self.frame(vec![]);
        out.shapes
            .iter()
            .rev()
            .find_map(|s1| match &s1.shape {
                Shape::Text(t) if t.galley.text() == s => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing UI label {s}"))
    }
    fn click(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.frame(vec![]);
    }
}

#[test]
fn picture_editor_click_zoom_fit_keyboard_and_byte_switch() {
    let mut w = Workbench::new("example.png", MARK);
    w.ready(false);
    assert!(w.app.active_preview() && !w.app.active_binary());
    let status = w.app.preview_status().unwrap();
    assert_eq!(
        (status.0.as_str(), status.1.as_str()),
        ("Whole Image", "64x64")
    );
    let copied = w.frame(vec![Event::Copy]);
    assert!(
        copied
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c,egui::OutputCommand::CopyImage(p) if p.size==[64,64]))
    );
    w.click(pos2(820., 400.));
    assert_eq!(w.app.preview_status().unwrap().0, "150%");
    w.key(Key::Minus, Modifiers::NONE);
    assert_eq!(w.app.preview_status().unwrap().0, "100%");
    w.command(ImageFit);
    assert_eq!(w.app.preview_status().unwrap().0, "Whole Image");
    w.command(BinaryBits);
    assert!(!w.app.active_preview() && w.app.active_binary());
    assert_eq!(w.app.binary_status().unwrap().2, "Binary");
    w.command(ImageOpen);
    w.ready(false);
    assert_eq!(fs::read(&w.path).unwrap(), MARK);
    assert!(!w.app.trusted && !w.app.extensions.running());
}

#[test]
fn svg_default_is_editable_source_and_explicit_preview_preserves_edits() {
    let mut w = Workbench::new("mark.svg", SVG);
    assert!(!w.app.active_preview());
    w.frame(vec![Event::Text(" ".into())]);
    assert!(w.app.doc().dirty());
    let source = w.app.doc().b.text();
    w.command(ImageOpen);
    w.ready(false);
    assert!(w.app.active_preview());
    w.frame(vec![Event::Text("ignored".into())]);
    w.command(BinaryText);
    assert!(!w.app.active_preview());
    assert_eq!(w.app.doc().b.text(), source);
    assert!(w.app.doc().dirty());
    assert_eq!(fs::read(&w.path).unwrap(), SVG);
}

#[test]
fn markdown_open_side_edit_share_buffer_and_close_preserve_draft() {
    let mut w = Workbench::new("README.md", SAMPLE.as_bytes());
    assert!(!w.app.active_preview());
    w.key(Key::K, Modifiers::COMMAND);
    w.key(Key::V, Modifiers::NONE);
    w.ready(true);
    let ix = w.app.current();
    assert_eq!(w.app.second, Some(ix));
    assert!(!w.app.markdown_preview(ix, false));
    assert!(w.app.markdown_preview(ix, true));
    assert_eq!(w.app.docs.len(), 1);
    w.frame(vec![Event::Text("Live ".into())]);
    w.ready(true);
    assert!(w.app.doc().dirty());
    assert!(w.app.doc().b.text().starts_with("Live # Aurora"));
    assert!(w.text("Live # Aurora").left() > 800.);
    w.app.focus_group(true);
    assert!(w.app.active_preview());
    w.command(Close);
    assert!(!w.app.active_preview());
    assert_eq!(w.app.second, None);
    assert!(w.app.doc().b.text().starts_with("Live # Aurora"));
    assert_eq!(fs::read(&w.path).unwrap(), SAMPLE.as_bytes());
    w.command(Undo);
    assert_eq!(w.app.doc().b.text(), SAMPLE);
}

#[test]
fn markdown_clicks_use_real_links_and_task_edit_undo_without_automatic_network() {
    let mut w = Workbench::new("README.md", SAMPLE.as_bytes());
    w.key(Key::V, Modifiers::COMMAND | Modifiers::SHIFT);
    w.ready(false);
    assert!(w.app.active_preview());
    assert!(w.urls.is_empty());
    let task = w.text("[ ] Check the timeline");
    w.click(task.left_center() + vec2(7., 0.));
    w.ready(false);
    assert!(w.app.doc().b.text().contains("- [x] Check the timeline"));
    w.key(Key::V, Modifiers::COMMAND | Modifiers::SHIFT);
    assert!(!w.app.active_preview());
    w.command(Undo);
    assert_eq!(w.app.doc().b.text(), SAMPLE);
    w.command(MarkdownPreview);
    w.ready(false);
    let url = w.text("External site");
    assert!(w.urls.is_empty());
    w.click(url.center());
    assert_eq!(
        w.urls,
        vec!["https://example.com/"],
        "active {} label {url:?}, notices {:?}",
        w.app.active_preview(),
        w.app.notices
    );
    let file = w.text("Open local file");
    w.click(file.center());
    assert_eq!(
        w.app.doc().path.as_deref(),
        Some(w.temp.path().join("src/data.txt").as_path())
    );
    assert_eq!(w.app.doc().b.text(), "Local document");
    assert!(!w.app.trusted && !w.app.extensions.running());
}

#[test]
fn disabled_markdown_resources_and_unsafe_html_cannot_be_opened() {
    let mut w=Workbench::new("README.md",b"# Guide\n\n![External](https://example.com/external.jpg)\n\n[Blocked](command:doSomething)\n\n<script>do_not_run()</script>\n\n![Escape](../sensitive.png)");
    w.command(MarkdownPreview);
    w.ready(false);
    for _ in 0..4 {
        w.frame(vec![]);
    }
    assert!(w.urls.is_empty());
    let link = w.text("Blocked");
    w.click(link.center());
    assert!(w.urls.is_empty());
    assert!(w.app.active_preview() && !w.app.trusted && !w.app.extensions.running());
    w.command(Close);
    assert!(!w.app.active_preview());
    assert_eq!(w.app.doc().path.as_deref(), Some(w.path.as_path()));
}

#[test]
fn standalone_markdown_companion_tabs_switch_close_and_keep_the_same_document() {
    let mut w = Workbench::new("README.md", SAMPLE.as_bytes());
    w.command(MarkdownPreview);
    w.ready(false);
    let button = |w: &mut Workbench, text: &str| {
        let output = w.frame(vec![]);
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t)
                    if t.pos.x > 350.
                        && t.pos.y > 32.
                        && t.pos.y < 65.
                        && t.galley.text() == text =>
                {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing tab label {text}"))
    };
    let source = button(&mut w, "README.md");
    let preview = button(&mut w, "Preview README.md");
    assert!(preview.x > source.x);
    w.click(source);
    assert!(!w.app.active_preview());
    assert!(w.app.has_markdown_tab(w.app.current(), false));
    w.frame(vec![Event::Text("changed ".to_owned())]);
    assert!(w.app.doc().dirty());
    w.click(preview);
    w.ready(false);
    assert!(w.app.active_preview());
    assert_eq!(w.app.docs.len(), 1);
    w.command(Close);
    assert!(!w.app.active_preview());
    assert!(!w.app.has_markdown_tab(w.app.current(), false));
    assert!(w.app.doc().dirty());
    assert!(w.app.doc().b.text().starts_with("changed "));
    assert_eq!(fs::read(&w.path).unwrap(), SAMPLE.as_bytes());
}

#[test]
fn anchor_navigation_end_home_and_external_revision_keep_preview_current() {
    let text = format!(
        "[Jump](#destination)\n\n{}## Destination\n",
        "paragraph\n\n".repeat(75)
    );
    let mut w = Workbench::new("guide.md", text.as_bytes());
    w.command(MarkdownPreview);
    w.ready(false);
    let offset = |w: &Workbench| match w.app.doc().view.preview.as_ref().unwrap() {
        State::Markdown(m) => m.rail.y,
        _ => panic!(),
    };
    assert!(offset(&w) < 1.);
    let pos = w.text("Jump");
    w.click(pos.center());
    for _ in 0..50 {
        w.frame(vec![]);
    }
    assert!(offset(&w) > 1000., "scroll: {}", offset(&w));
    w.key(Key::Home, Modifiers::NONE);
    for _ in 0..15 {
        w.frame(vec![]);
    }
    assert!(offset(&w) < 1.);
    w.key(Key::End, Modifiers::NONE);
    assert!(offset(&w) > 1000.);
    w.key(Key::Home, Modifiers::NONE);
    let n = w.app.doc().b.len();
    w.app.doc_mut().b.replace_range(0, n, "# New content");
    w.ready(false);
    w.text("New content");
    assert!(offset(&w) < 1.);
}
