use super::*;
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::thread;

fn bytes(raw: &[u8]) -> Source {
    Source::member(raw.to_vec(), "sample.bin".into())
}

#[test]
fn opens_the_current_executable_as_data_only() {
    let path = std::env::current_exe().unwrap();
    let mut doc = Doc::open(&path).unwrap();
    assert!(doc.b.read_only && !doc.dirty());
    assert_eq!(doc.b.text(), "");
    assert!(doc.host_path().is_none());
    let d = doc.binary.as_ref().unwrap();
    assert_eq!(d.mode, Mode::Hex);
    assert_eq!(d.source.len, fs::metadata(&path).unwrap().len());
    assert!(d.page.data.is_empty() && d.inspected.data.is_empty());
    assert!(d.job.is_none() && d.directory.is_none());
    #[cfg(windows)]
    {
        assert_eq!(d.source.read(0, 2).unwrap(), b"MZ");
        assert!(d.format.starts_with("Windows EXE"), "{}", d.format);
    }
    #[cfg(target_os = "linux")]
    assert_eq!(d.source.read(0, 4).unwrap(), b"\x7fELF");
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("no-export");
    assert!(doc.write(&copy, false).is_err());
    assert!(!copy.exists());
}

#[test]
fn text_and_binary_detection_respects_boms_unicode_boundaries_and_late_nuls() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("example.js");
    for (data, text) in [
        (b"\xff\xfea\0b\0".as_slice(), "ab"),
        (b"\xfe\xff\0a\0b".as_slice(), "ab"),
        (b"\xef\xbb\xbfhello".as_slice(), "hello"),
    ] {
        fs::write(&file, data).unwrap();
        let d = Doc::open(&file).unwrap();
        assert!(d.binary.is_none());
        assert_eq!(d.b.text(), text);
    }
    let text = format!("{}🚀", "z".repeat(8191));
    fs::write(&file, &text).unwrap();
    let d = Doc::open(&file).unwrap();
    assert!(d.binary.is_none());
    assert_eq!(d.b.text(), text);
    for ending in [0u8, 0xff] {
        let mut hidden = vec![b'a'; 9000];
        hidden.push(ending);
        fs::write(&file, &hidden).unwrap();
        let mut d = Doc::open(&file).unwrap();
        assert!(d.binary.is_some());
        assert!(d.b.read_only && !d.dirty());
        assert!(d.write(&file, true).is_err());
        assert_eq!(fs::read(&file).unwrap(), hidden);
    }
    let exe = folder.path().join("empty.ExE");
    fs::write(&exe, []).unwrap();
    let d = Doc::open(&exe).unwrap().binary.unwrap();
    assert!(d.range().is_empty());
    assert_eq!(d.format, "Empty file");
    assert!(Doc::open(folder.path()).is_err());
}

#[test]
fn inspect_numeric_utf8_and_endian_values_without_reading_past_eof() {
    let value = |raw: &[u8], little: bool, key: &str| {
        inspector::values(raw, little)
            .into_iter()
            .find(|row| row.0 == key)
            .unwrap()
            .1
    };
    assert_eq!(value(b"MZ", true, "Hex"), "0x4D");
    assert_eq!(value(b"MZ", true, "Binary"), "01001101");
    assert_eq!(value(b"MZ", true, "ASCII"), "M");
    assert_eq!(value(b"MZ", true, "UInt8"), "77");
    assert_eq!(value(&[255], false, "Int8"), "-1");
    assert_eq!(value(b"MZ", true, "UInt16"), "23117");
    assert_eq!(value(b"MZ", false, "UInt16"), "19802");
    assert_eq!(value(&1.5f32.to_le_bytes(), true, "Float32"), "1.5");
    assert_eq!(value(&(-8.25f64).to_be_bytes(), false, "Float64"), "-8.25");
    assert_eq!(value(b"MZ", true, "Int32"), "—");
    assert!(value("🌈".as_bytes(), true, "UTF-8").contains("U+1F308"));
    assert!(value(&[0x3c, 0xd8, 0x08, 0xdf], true, "UTF-16").contains("U+1F308"));
    assert!(inspector::values(&[], true).iter().all(|(_, v)| v == "—"));
}

#[test]
fn parse_addresses_search_terms_and_exact_clipboard_formats() {
    for (raw, expected) in [
        ("0x10", 16),
        ("0b0101", 5),
        ("2Fh", 47),
        ("aB", 171),
        ("+16", 32),
        ("-0x0F", 1),
        ("1_000", 1000),
    ] {
        assert_eq!(data::jump(raw, 16, 1024).unwrap(), expected);
    }
    for invalid in ["", "-17", "0x400", "0xZZ", "0b0112", "0x10000000000000000"] {
        assert!(data::jump(invalid, 16, 1024).is_err(), "{invalid}");
    }
    assert!(data::jump("0", 0, 0).is_err());
    assert!(data::jump("+2", u64::MAX - 1, u64::MAX).is_err());
    for (raw, mode, expected) in [
        ("4d:5A", Mode::Hex, b"MZ".as_slice()),
        ("0x4D, 0x5a", Mode::Hex, b"MZ".as_slice()),
        ("0b01001101 01011010", Mode::Bits, b"MZ".as_slice()),
        ("π", Mode::Text, "π".as_bytes()),
    ] {
        assert_eq!(data::pattern(raw, mode).unwrap(), expected);
    }
    assert_eq!(data::copy(b"MZ\0", Mode::Hex), "4D 5A 00");
    assert_eq!(data::copy(b"MZ", Mode::Bits), "01001101 01011010");
    assert!(data::pattern("1", Mode::Hex).is_err());
    assert!(data::pattern("10000002", Mode::Bits).is_err());
    assert!(data::pattern("🚀", Mode::Bits).is_err());
    assert!(data::pattern(&"a".repeat(4097), Mode::Text).is_err());
}

fn found(source: &Source, needle: &[u8], at: u64, back: bool, case: bool) -> (Option<u64>, bool) {
    let ResultKind::Found(pos, n, wrapped) =
        data::search(source, needle, at, back, case, &data::Control::default()).unwrap()
    else {
        panic!()
    };
    assert_eq!(n, needle.len());
    (pos, wrapped)
}
#[test]
fn streaming_search_crosses_blocks_wraps_and_handles_overlaps() {
    let block = 256 * 1024;
    let mut raw = vec![0; block * 2];
    let needle = b"Abcd";
    raw[block - 2..block + 2].copy_from_slice(needle);
    let src = bytes(&raw);
    for (first, back) in [(0, false), (src.len, true)] {
        assert_eq!(
            found(&src, needle, first, back, true),
            (Some((block - 2) as u64), false)
        );
    }
    assert_eq!(found(&src, b"abcd", 0, false, true).0, None);
    assert_eq!(
        found(&src, b"ABCD", 0, false, false).0,
        Some((block - 2) as u64)
    );
    let src = bytes(b"aaaaa");
    for (first, back, expected, wrapped) in [
        (0, false, 0, false),
        (1, false, 1, false),
        (2, false, 2, false),
        (3, false, 0, true),
        (2, true, 2, false),
        (1, true, 1, false),
    ] {
        assert_eq!(
            found(&src, b"aaa", first, back, true),
            (Some(expected), wrapped)
        );
    }
    assert_eq!(
        found(&bytes(b"xxabc"), b"abc", 1, true, true),
        (Some(2), true)
    );
    assert_eq!(found(&bytes(b"abc"), b"abcd", 1, true, true).0, None);
    assert_eq!(found(&bytes(b""), b"abc", 0, false, true).0, None);
}

#[test]
fn save_selection_streams_exact_bytes_without_overwriting_an_existing_file() {
    let root = tempfile::tempdir().unwrap();
    let raw = (0..650000).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let source = bytes(&raw);
    let output = root.path().join("selection.bin");
    let control = data::Control::default();
    let range = 17..640100;
    let ResultKind::Saved(count) = data::save(&source, range.clone(), &output, &control).unwrap()
    else {
        panic!()
    };
    assert_eq!(count, range.end - range.start);
    assert_eq!(fs::read(&output).unwrap(), &raw[17..640100]);
    assert!(data::save(&source, 0..10, &output, &control).is_err());
    assert!(data::save(&source, 0..650001, &root.path().join("bad"), &control).is_err());
    assert_eq!(fs::read(&output).unwrap(), &raw[17..640100]);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "Creates a temporary sparse file for 64-bit addressing"]
fn reads_beyond_the_four_gib_boundary_in_constant_space() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("large.example");
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;
        use std::ptr::null_mut;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn DeviceIoControl(
                handle: *mut c_void,
                code: u32,
                input: *mut c_void,
                input_size: u32,
                output: *mut c_void,
                output_size: u32,
                returned: *mut u32,
                overlapped: *mut c_void,
            ) -> i32;
        }
        // Never extend a Windows file this far unless the filesystem accepts
        // FSCTL_SET_SPARSE. All input and output buffers are zero-length.
        const FSCTL_SET_SPARSE: u32 = 0x900c4;
        let mut n = 0;
        // SAFETY: the file and returned count live through this synchronous
        // call and the control code doesn't use input or output buffers.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                null_mut(),
                0,
                null_mut(),
                0,
                &mut n,
                null_mut(),
            )
        };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
    }
    let tail = 0x1_0000_0100;
    file.seek(SeekFrom::Start(tail)).unwrap();
    file.write_all(b"END!").unwrap();
    drop(file);
    let mut d = Doc::open(&path).unwrap().binary.unwrap();
    assert_eq!(d.source.len, tail + 4);
    d.jump("0x100000100");
    assert_eq!(d.position.head, tail);
    d.position.scroll_to_selection(16, 35);
    assert!(d.position.first <= tail && tail - d.position.first < 16 * 35);
    d.page.warm(&d.source, d.position.first, 16 * 35).unwrap();
    assert_eq!(d.page.slice(tail, 8), b"END!");
    assert!(d.page.data.len() <= 128 * 1024);
    assert!(d.inspected.data.is_empty());
    assert_eq!(
        found(&d.source, b"END!", tail - 100, false, true),
        (Some(tail), false)
    );
    assert_eq!(
        found(&d.source, b"END!", tail + 1, true, true),
        (Some(tail), false)
    );
    d.position.select(0, d.source.len, true);
    d.copy(&Context::default(), Mode::Bits);
    assert!(matches!(d.message, Some((_, true))));
    let exported = root.path().join("end.bin");
    data::save(
        &d.source,
        tail..tail + 4,
        &exported,
        &data::Control::default(),
    )
    .unwrap();
    assert_eq!(fs::read(exported).unwrap(), b"END!");
}

fn zip_sample(unsafe_entries: bool) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    let stored = options.compression_method(zip::CompressionMethod::Stored);
    let deflated = options.compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("readme.txt", stored).unwrap();
    zip.write_all(b"Read me in memory only.").unwrap();
    zip.start_file("src/bytes.bin", deflated).unwrap();
    zip.write_all(b"\0payload\xfe\xff").unwrap();
    zip.start_file("Src/other.bin", stored).unwrap();
    zip.write_all(b"Other member").unwrap();
    if unsafe_entries {
        zip.start_file("../outside", stored).unwrap();
        zip.write_all(b"invalid").unwrap();
        zip.start_file("too-dense", deflated).unwrap();
        zip.write_all(&vec![0; 2 * 1024 * 1024]).unwrap();
        zip.add_symlink("link", "readme.txt", stored).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn archive_browser_filters_and_previews_without_extracting() {
    let src = bytes(&zip_sample(true));
    let gate = data::Control::default();
    let ResultKind::Directory(mut a) = Archive::load(&src, &gate).unwrap() else {
        panic!()
    };
    assert_eq!(a.entries.len(), 6);
    assert_eq!(a.blocked, 3, "{:?}", a.entries);
    let folders = a
        .rows
        .iter()
        .filter_map(|row| match row {
            archive::Row::Folder(p) => Some(p.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(folders, vec!["Src/", "src/"]);
    a.prefix = "src/".into();
    a.rebuild();
    assert!(matches!(a.rows.as_slice(), [archive::Row::File(1)]));
    a.up();
    assert_eq!(a.prefix, "");
    a.filter = "BYTE".into();
    a.rebuild();
    assert!(matches!(a.rows.as_slice(), [archive::Row::File(1)]));
    let ResultKind::Member(i, member) = archive::preview(&src, &a.entries[1], &gate).unwrap()
    else {
        panic!()
    };
    assert_eq!(i, 1);
    assert_eq!(member.read(0, 100).unwrap(), b"\0payload\xfe\xff");
    for e in &a.entries[3..] {
        assert!(archive::preview(&src, e, &gate).is_err(), "{}", e.name);
    }
    for name in [
        "",
        "../out",
        "/tmp",
        "zip\\file",
        "C:/file",
        "path:stream",
        "./here",
        "src//foo",
        "src/../file",
        "src/nul\0name",
        "..\x20/item",
        "src/\u{202e}exe.txt",
    ] {
        assert!(!archive::allowed(name), "{name:?}");
    }
    assert!(archive::allowed("src/λ/café.js"));
}

#[test]
fn corrupt_or_oversized_zip_never_replaces_the_visible_source() {
    let gate = data::Control::default();
    for raw in [b"PK\x03\x04".as_slice(), b"broken".as_slice(), &[]] {
        assert!(Archive::load(&bytes(raw), &gate).is_err());
    }
    let raw = zip_sample(false);
    for (index, new) in [(8, 20001u32), (12, 13 * 1024 * 1024), (16, u32::MAX)] {
        let mut bad = raw.clone();
        let at = raw.len() - 22 + index;
        if index == 8 {
            bad[at..at + 2].copy_from_slice(&(new as u16).to_le_bytes());
            bad[at + 2..at + 4].copy_from_slice(&(new as u16).to_le_bytes());
        } else {
            bad[at..at + 4].copy_from_slice(&new.to_le_bytes());
        }
        assert!(Archive::load(&bytes(&bad), &gate).is_err());
    }
    let mut bad = raw;
    let at = bad.windows(7).position(|w| w == b"Read me").unwrap();
    bad[at] ^= 1;
    let src = bytes(&bad);
    let ResultKind::Directory(a) = Archive::load(&src, &gate).unwrap() else {
        panic!()
    };
    assert!(archive::preview(&src, &a.entries[0], &gate).is_err());
    let mut d = Document::new(src, true, "ZIP archive".into());
    d.directory = Some(a);
    d.toggle_archive(true);
    d.position.select(9, d.source.len, false);
    let ctx = Context::default();
    for index in [1, 0] {
        d.member(&ctx, index);
        let wait = Instant::now();
        while d.job.is_some() {
            assert!(wait.elapsed() < Duration::from_secs(5));
            d.poll(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(d.directory.as_ref().unwrap().selected, Some(1));
        assert_eq!(d.source.label, "src/bytes.bin");
    }
    assert!(matches!(d.message, Some((_, true))));
    d.toggle_archive(false);
    assert_eq!(d.position.head, 9);
    assert_eq!(d.source.read(0, 4).unwrap(), b"PK\x03\x04");
}

#[test]
fn cancelling_a_byte_job_notifies_the_worker() {
    let (tx, rx) = std::sync::mpsc::channel();
    let job = Job::start(&Context::default(), "Finding", 1, move |control| {
        let start = Instant::now();
        while !control.cancelled() && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(2));
        }
        tx.send(control.cancelled()).unwrap();
        Err("cancelled".into())
    })
    .unwrap();
    drop(job);
    assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap());
}

struct Workbench {
    app: App,
    ctx: Context,
    temp: tempfile::TempDir,
    path: PathBuf,
}
impl Workbench {
    fn new(name: &str, raw: &[u8]) -> Self {
        let ctx = Context::default();
        let temp = tempfile::Builder::new()
            .prefix("oxide binary ")
            .tempdir()
            .unwrap();
        let path = temp.path().join(name);
        fs::write(&path, raw).unwrap();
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
        };
        w.frame(vec![]);
        w.frame(vec![]);
        w
    }
    fn view(&self) -> &Document {
        self.app.doc().binary.as_ref().unwrap()
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            events,
            focused: true,
            ..Default::default()
        };
        self.ctx.run(raw, |ctx| self.app.render(ctx))
    }
    fn command(&mut self, a: Action) {
        self.app.action(&self.ctx, a);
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
    fn idle(&mut self) {
        let start = Instant::now();
        self.frame(vec![]);
        while self.view().job.is_some() {
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "Reader did not complete"
            );
            self.frame(vec![]);
            thread::sleep(Duration::from_millis(5));
        }
        self.frame(vec![]);
    }
    fn label(&mut self, text: &str) -> Pos2 {
        self.frame(vec![]);
        self.frame(vec![])
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap_or_else(|| panic!("Missing UI label {text}"))
    }
    fn click(&mut self, text: &str) {
        let pos = self.label(text);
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
    fn clipboard(&mut self) -> Option<String> {
        let output = self.frame(vec![Event::Copy]);
        output.platform_output.commands.into_iter().find_map(|cmd| {
            if let egui::OutputCommand::CopyText(text) = cmd {
                Some(text)
            } else {
                None
            }
        })
    }
}

#[test]
fn actual_editor_actions_switch_modes_select_copy_and_jump() {
    let raw = b"MZ\x90\0\x01\x02\x03\x04abcdefgh\xff\xfe\xfd\xfc";
    let mut w = Workbench::new("example.exe", raw);
    assert!(w.app.active_binary());
    assert!(w.view().inspector && w.view().little_endian);
    assert_eq!(w.view().mode, Mode::Hex);
    assert_eq!(w.app.binary_status().unwrap().0, "Offset: 0x0");
    assert_eq!(w.view().range(), 0..1);
    w.key(Key::ArrowRight, Modifiers::SHIFT);
    assert_eq!(w.view().range(), 0..2);
    assert_eq!(w.clipboard().as_deref(), Some("4D 5A"));
    w.click("Binary");
    assert_eq!(w.view().mode, Mode::Bits);
    assert_eq!(w.clipboard().as_deref(), Some("01001101 01011010"));
    w.click("Big Endian");
    assert!(!w.view().little_endian);
    w.click("Hex");
    assert_eq!(w.view().mode, Mode::Hex);
    w.key(Key::G, Modifiers::COMMAND);
    assert!(w.view().goto.is_some());
    w.frame(vec![Event::Text("0x10".into())]);
    w.key(Key::Enter, Modifiers::NONE);
    assert_eq!(w.view().range(), 16..17);
    w.key(Key::End, Modifiers::COMMAND);
    assert_eq!(w.view().position.head, 19);
    w.key(Key::Home, Modifiers::COMMAND);
    assert_eq!(w.view().position.head, 0);
    w.key(Key::A, Modifiers::COMMAND);
    assert_eq!(w.view().range(), 0..raw.len() as u64);
    w.command(Action::BinaryInspector);
    assert!(!w.view().inspector);
    w.frame(vec![
        Event::Text("untouched".into()),
        Event::Paste("untouched".into()),
    ]);
    assert_eq!(w.app.doc().b.text(), "");
    assert!(!w.app.doc().dirty());
    assert_eq!(fs::read(&w.path).unwrap(), raw);
    w.command(Action::BinaryText);
    assert!(w.app.active_binary());
    assert!(!w.app.trusted);
}

#[test]
fn keyboard_search_and_f3_navigate_repeated_matches_and_switch_to_text() {
    let mut w = Workbench::new("sample.bin", b"MZ\0more MZ then NEXT");
    w.key(Key::F, Modifiers::COMMAND);
    assert!(w.view().find.show);
    w.frame(vec![Event::Text("4D 5A".into())]);
    w.key(Key::Enter, Modifiers::NONE);
    w.idle();
    assert_eq!(w.view().range(), 0..2);
    w.key(Key::F3, Modifiers::NONE);
    w.idle();
    assert_eq!(w.view().range(), 8..10);
    w.key(Key::F3, Modifiers::SHIFT);
    w.idle();
    assert_eq!(w.view().range(), 0..2);
    w.click("Text");
    assert_eq!(w.view().find.mode, Mode::Text);
    w.key(Key::A, Modifiers::COMMAND);
    w.frame(vec![Event::Text("NEXT".into())]);
    w.key(Key::Enter, Modifiers::NONE);
    w.idle();
    assert_eq!(w.view().range(), 16..20, "{:?}", w.view().find.text);
    w.key(Key::Escape, Modifiers::NONE);
    assert!(!w.view().find.show);
}

#[test]
fn actual_archive_buttons_preview_only_the_requested_member_and_restore_raw_bytes() {
    let raw = zip_sample(false);
    let mut w = Workbench::new("sample.zip", &raw);
    assert_eq!(w.view().mode, Mode::Hex);
    assert!(!w.view().archive_view);
    assert!(w.view().directory.is_none());
    assert_eq!(w.view().source.read(0, 4).unwrap(), b"PK\x03\x04");
    w.click("Archive");
    w.idle();
    assert!(w.view().archive_view && w.view().directory.is_some());
    w.click("readme.txt");
    w.idle();
    assert_eq!(
        w.view().source.read(0, 100).unwrap(),
        b"Read me in memory only."
    );
    w.click("src");
    w.click("bytes.bin");
    w.idle();
    assert_eq!(w.view().source.read(0, 100).unwrap(), b"\0payload\xfe\xff");
    assert_eq!(fs::read_dir(w.temp.path()).unwrap().count(), 1);
    w.click("Archive");
    w.idle();
    assert!(w.view().container.is_none());
    assert_eq!(w.view().source.read(0, raw.len()).unwrap(), raw);
    assert!(!w.view().archive_view);
    assert!(!w.app.extensions.running());
    w.app.binary_mode(w.app.current(), true);
    assert!(w.view().archive_view);
    w.app.binary_mode(w.app.current(), false);
    assert!(!w.view().archive_view);
}

#[test]
fn normal_utf8_file_can_reopen_in_hex_and_back_without_losing_changes() {
    let mut w = Workbench::new("example.txt", "café".as_bytes());
    assert!(!w.app.active_binary());
    w.command(Action::BinaryHex);
    assert!(w.app.active_binary());
    assert_eq!(w.view().source.read(0, 64).unwrap(), "café".as_bytes());
    w.command(Action::BinaryText);
    assert!(!w.app.active_binary());
    assert_eq!(w.app.doc().b.text(), "café");
    w.frame(vec![Event::Text("draft".into())]);
    assert!(w.app.doc().dirty());
    let before = w.app.doc().b.text();
    w.command(Action::BinaryBits);
    assert!(!w.app.active_binary());
    assert_eq!(w.app.doc().b.text(), before);
    assert_eq!(fs::read(&w.path).unwrap(), "café".as_bytes());
}

#[test]
fn binary_data_with_source_extension_does_not_start_a_language_host() {
    for name in ["bytes.js", "bytes.ts", "bytes.rs"] {
        let mut w = Workbench::new(name, b"text\0bytes");
        assert!(w.app.active_binary());
        w.app.prefs.auto_tools = true;
        w.app.trusted = true;
        assert!(!w.app.trusted_file());
        assert!(w.app.doc().host_path().is_none());
        let old = w.app.language.status.clone();
        w.app.autostart(&w.ctx);
        assert_eq!(w.app.language.status, old);
        assert!(w.app.language.client.is_none());
    }
}

#[test]
fn large_stored_member_exposes_a_one_mib_prefix_only() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("bytes.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    zip.start_file(
        "large.bin",
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    let block = (0..65536).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    for _ in 0..257 {
        zip.write_all(&block).unwrap();
    }
    drop(zip.finish().unwrap());
    let mut d = Doc::open(&path).unwrap().binary.unwrap();
    let gate = data::Control::default();
    let ResultKind::Directory(dir) = Archive::load(&d.source, &gate).unwrap() else {
        panic!()
    };
    assert!(dir.entries[0].partial());
    d.directory = Some(dir);
    d.toggle_archive(true);
    let ctx = Context::default();
    d.member(&ctx, 0);
    let start = Instant::now();
    while d.job.is_some() {
        d.poll(&ctx);
        assert!(start.elapsed() < Duration::from_secs(8));
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(d.partial_size(), Some(257 * 65536));
    assert_eq!(d.source.len, 1 << 20);
    assert_eq!(d.source.read((1 << 20) - 65536, 65537).unwrap(), block);
    d.jump("0x100000");
    assert!(matches!(d.message, Some((_, true))));
    d.toggle_archive(false);
    assert_eq!(d.partial_size(), None);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "Uses a local Windows release archive in OXIDE_TEST_BINARY_ZIP"]
fn real_windows_release_previews_editor_and_node_without_extraction() {
    let path =
        PathBuf::from(std::env::var_os("OXIDE_TEST_BINARY_ZIP").expect("OXIDE_TEST_BINARY_ZIP"));
    let mut d = Doc::open(&path).unwrap().binary.unwrap();
    let gate = data::Control::default();
    let ResultKind::Directory(dir) = Archive::load(&d.source, &gate).unwrap() else {
        panic!()
    };
    assert_eq!(dir.blocked, 0);
    let ids = ["oxide.exe", "runtime/node.exe"].map(|name| {
        dir.entries
            .iter()
            .position(|e| e.name.ends_with(name))
            .expect("packaged exe")
    });
    d.directory = Some(dir);
    d.toggle_archive(true);
    let ctx = Context::default();
    for index in ids {
        d.member(&ctx, index);
        let start = Instant::now();
        while d.job.is_some() {
            d.poll(&ctx);
            assert!(start.elapsed() < Duration::from_secs(12));
            thread::sleep(Duration::from_millis(5));
        }
        let entry = &d.directory.as_ref().unwrap().entries[index];
        assert_eq!(d.source.label, entry.name, "{:?}", d.message);
        assert_eq!(d.partial_size(), Some(entry.bytes));
        assert_eq!(d.source.len, 1 << 20);
        assert_eq!(d.source.read(0, 2).unwrap(), b"MZ");
        assert!(d.format.starts_with("Windows EXE"), "{}", d.format);
    }
    d.toggle_archive(false);
    assert_eq!(d.source.read(0, 4).unwrap(), b"PK\x03\x04");
}
