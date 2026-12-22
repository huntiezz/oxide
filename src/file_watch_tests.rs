use super::*;
use eframe::egui::RawInput;
use std::{fs, io, time::Instant};

struct Window {
    app: App,
    ctx: Context,
    file: PathBuf,
    dir: tempfile::TempDir,
}
impl Window {
    fn open(text: &str, trusted: bool) -> Self {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.txt");
        fs::write(&file, text).unwrap();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![file.clone()], None);
        app.trusted = trusted;
        // The Verified reply after watch registration restores the canonical
        // path, so subsequent changes test live events, not the initial scan.
        app.doc_mut().disk.as_mut().unwrap().canonical = None;
        let mut window = Self {
            app,
            ctx,
            file,
            dir,
        };
        window.until("watch installed", |app| {
            app.doc().disk.as_ref().unwrap().canonical.is_some()
        });
        window
    }
    fn tick(&mut self) {
        let app = &mut self.app;
        let _ = self.ctx.run(
            RawInput {
                focused: true,
                ..Default::default()
            },
            |ctx| {
                app.project.poll();
                app.poll_external_files(ctx);
            },
        );
    }
    fn until(&mut self, description: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(6);
        while !done(&self.app) {
            assert!(
                Instant::now() < deadline,
                "{description}, suffix {:?}, text {:?}, notices {:?}",
                self.app.doc().file_suffix(),
                self.app.doc().b.text(),
                self.app.notices
            );
            self.tick();
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

#[test]
fn clean_atomic_replacement_preserves_both_group_cursors_and_one_undo() {
    let old = "original\nlonger line\none more line\nlast";
    let new = "one\nshort\nz";
    let mut w = Window::open(old, false);
    assert!(w.app.files.scope.roots.is_empty());
    let doc = w.app.doc_mut();
    let left = doc.b.pos(1, 8);
    let right = doc.b.pos(3, 3);
    doc.b.set_cursor(left, false);
    doc.attach_group(true);
    doc.b.set_cursor(right, false);
    let tmp = tempfile::NamedTempFile::new_in(w.dir.path()).unwrap();
    fs::write(tmp.path(), new).unwrap();
    tmp.persist(&w.file).unwrap();
    w.until("atomic replacement", |app| app.doc().b.text() == new);
    let doc = w.app.doc_mut();
    assert!(!doc.dirty());
    assert_eq!(doc.b.group_cursor(false).head, doc.b.pos(1, 5));
    assert_eq!(doc.b.group_cursor(true).head, doc.b.pos(2, 1));
    let rev = doc.b.revision;
    doc.b.undo();
    assert_eq!(doc.b.text(), old);
    assert_eq!(doc.b.group_cursor(false).head, left);
    assert_eq!(doc.b.group_cursor(true).head, right);
    assert!(doc.dirty());
    doc.b.redo();
    assert!(!doc.dirty());
    assert_eq!(doc.b.text(), new);
    assert!(doc.b.revision > rev);
    fs::write(&w.file, "two\nshort\nz").unwrap();
    w.until("same-length edit after atomic save", |app| {
        app.doc().b.text().starts_with("two")
    });
}

#[test]
fn dirty_conflicts_are_non_destructive_and_resolve_on_undo_or_explicit_revert() {
    let mut w = Window::open("disk", false);
    w.app.doc_mut().b.insert("mine ");
    let bytes: Vec<_> = "\u{feff}other 🙂\r\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(&w.file, &bytes).unwrap();
    w.until("dirty conflict", |app| {
        app.doc().file_suffix() == Some(" (changed on disk)")
    });
    assert_eq!(w.app.doc().b.text(), "mine disk");
    assert!(!w.app.save_doc(w.app.current(), false));
    assert_eq!(fs::read(&w.file).unwrap(), bytes);
    w.app.doc_mut().b.undo();
    w.until("reload after undo", |app| {
        app.doc().b.text() == "other 🙂\n"
    });
    let doc = w.app.doc_mut();
    assert!(doc.b.bom && doc.b.crlf && !doc.dirty());
    assert_eq!(doc.encoding, Encoding::Utf16Le);
    doc.b.insert("discard ");
    w.app.files.revert = Revert::for_doc(w.app.doc());
    w.until("explicit revert", |app| !app.doc().dirty());
    assert_eq!(w.app.doc().b.text(), "other 🙂\n");
    w.app.doc_mut().b.undo();
    assert_eq!(w.app.doc().b.text(), "discard other 🙂\n");
    assert_eq!(fs::read(&w.file).unwrap(), bytes);
}

#[test]
fn external_delete_keeps_the_tab_and_recreation_recovers_without_rewriting_disk() {
    let mut w = Window::open("important", false);
    fs::remove_file(&w.file).unwrap();
    w.until("deletion", |app| {
        app.doc().file_suffix() == Some(" (deleted)")
    });
    assert!(w.app.doc().dirty());
    assert_eq!(w.app.doc().b.text(), "important");
    assert!(!w.app.save_doc(w.app.current(), false));
    assert!(!w.file.exists());
    fs::write(&w.file, "recreated").unwrap();
    w.app.refresh_external_files();
    w.until("recreation", |app| app.doc().b.text() == "recreated");
    assert!(w.app.doc().file_suffix().is_none());
    assert!(!w.app.doc().dirty());
}

#[test]
fn delayed_replies_cannot_undo_a_save_or_a_keystroke_after_revert_confirmation() {
    let mut w = Window::open("one", false);
    let prior = Raw::read(&w.file, None).unwrap().load().unwrap();
    let id = w.app.doc().disk.as_ref().unwrap().key;
    w.app.doc_mut().b.insert("two ");
    assert!(w.app.save_doc(w.app.current(), false));
    assert_ne!(id, w.app.doc().disk.as_ref().unwrap().key);
    w.app
        .apply_file_change(&w.ctx, id, &w.file, None, Change::Loaded(Box::new(prior)));
    assert_eq!(w.app.doc().b.text(), "two one");
    let revert = Revert::for_doc(w.app.doc()).unwrap();
    let prior = Raw::read(&w.file, None).unwrap().load().unwrap();
    w.app.doc_mut().b.insert("edited ");
    w.app.apply_file_change(
        &w.ctx,
        revert.key,
        &w.file,
        Some(revert),
        Change::Loaded(Box::new(prior)),
    );
    assert_eq!(w.app.doc().b.text(), "two edited one");
    assert!(w.app.doc().dirty());
    assert_eq!(fs::read_to_string(&w.file).unwrap(), "two one");
}

#[test]
fn mixed_eol_changes_and_invalid_external_bytes_do_not_clobber_text() {
    let mut w = Window::open("one\r\ntwo\n", false);
    fs::write(&w.file, "one\ntwo\r\n").unwrap();
    assert_eq!(
        w.app.doc_mut().write(&w.file, false).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    fs::write(&w.file, [0xfe, 0xff, 0x33]).unwrap();
    w.app.refresh_external_files();
    w.until("broken utf16", |app| {
        app.doc().file_suffix() == Some(" (unavailable)")
    });
    assert_eq!(w.app.doc().b.text(), "one\ntwo\n");
    assert_eq!(fs::read(&w.file).unwrap(), [0xfe, 0xff, 0x33]);
    fs::write(&w.file, "one\r\ntwo\n").unwrap();
    w.app.refresh_external_files();
    w.until("original restored", |app| app.doc().file_suffix().is_none());
}

#[test]
fn trusted_workspace_rename_refreshes_the_index_and_leaves_the_original_tab_intact() {
    let mut w = Window::open("old path", true);
    let renamed = w.dir.path().join("moved.txt");
    fs::rename(&w.file, &renamed).unwrap();
    w.until("rename", |app| {
        app.doc().file_suffix().is_some() && app.project.files.contains(&renamed)
    });
    assert!(!w.app.project.files.contains(&w.file));
    assert_eq!(w.app.doc().b.text(), "old path");
    assert_eq!(w.app.doc().path.as_deref(), Some(w.file.as_path()));
    if cfg!(windows) || cfg!(target_os = "linux") {
        assert_eq!(w.app.doc().file_suffix(), Some(" (moved)"));
    }
    let dir = w.dir.path().join("sub");
    fs::create_dir(&dir).unwrap();
    let nested = dir.join("new.txt");
    fs::write(&nested, "another file").unwrap();
    w.until("nested workspace create", |app| {
        app.project.files.contains(&nested)
    });
    w.app.trusted = false;
    w.tick();
    assert!(w.app.files.scope.roots.is_empty());
}

#[test]
fn retargeted_link_cannot_be_read_or_written_as_the_original_file() {
    let folder = tempfile::tempdir().unwrap();
    let before = folder.path().join("before");
    let after = folder.path().join("after");
    let link = folder.path().join("link");
    fs::write(&before, "before").unwrap();
    fs::write(&after, "after").unwrap();
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    if symlink(&before, &link).is_err() {
        return;
    }
    let mut doc = Doc::open(&link).unwrap();
    fs::remove_file(&link).unwrap();
    symlink(&after, &link).unwrap();
    let prior = doc.disk.as_ref().unwrap().canonical.as_deref();
    assert!(Raw::read(&link, prior).is_err());
    doc.b.insert("mine");
    assert!(doc.write(&link, false).is_err());
    assert_eq!(fs::read_to_string(&after).unwrap(), "after");
}

#[test]
fn streamed_save_check_detects_changes_after_many_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.txt");
    let mut original = "mixed 🙂\r\nand\n".repeat(24_611);
    original.push('z');
    fs::write(&path, &original).unwrap();
    let raw = Raw::read(&path, None).unwrap();
    assert_eq!(raw.bytes, original.as_bytes());
    let disk = Disk::new(&original);
    assert_eq!(disk.digest, raw.digest);
    disk.check(&path).unwrap();
    original.pop();
    original.push('y');
    fs::write(&path, &original).unwrap();
    assert_eq!(
        disk.check(&path).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
}

#[test]
fn binary_replacement_does_not_enter_the_text_editor() {
    let mut w = Window::open("valid code", false);
    let bytes = b"valid\0code";
    fs::write(&w.file, bytes).unwrap();
    w.app.refresh_external_files();
    w.until("binary replacement", |app| {
        app.doc().file_suffix() == Some(" (unavailable)")
    });
    assert_eq!(w.app.doc().b.text(), "valid code");
    w.app.doc_mut().b.insert("local ");
    assert!(!w.app.save_doc(w.app.current(), false));
    assert_eq!(fs::read(&w.file).unwrap(), bytes);
    assert!(Doc::open(&w.file).unwrap().binary.is_some());
}
