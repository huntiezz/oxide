//! Private visual checks. Use the actual viewer executable and a ZIP created
//! from the bundled example. The fixtures are read only and never launched.
use super::*;
use std::io::Write;
impl App {
    pub(crate) fn prepare_binary_capture(&mut self, ctx: &Context, scene: &str) {
        let dir = tempfile::Builder::new()
            .prefix("oxide-visual-bytes-")
            .tempdir()
            .expect("private capture");
        let root = dir.path().join("aurora");
        fs::create_dir(&root).expect("fixture root");
        let app = root.join(if cfg!(windows) {
            "oxide.exe"
        } else {
            "oxide.bin"
        });
        fs::copy(std::env::current_exe().expect("viewer executable"), &app)
            .expect("copy viewer fixture");
        let bundle = root.join("aurora.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&bundle).unwrap());
        for (path, raw) in [
            (
                "src/animation.ts",
                include_str!("../examples/aurora/src/animation.ts"),
            ),
            (
                "src/geometry.ts",
                include_str!("../examples/aurora/src/geometry.ts"),
            ),
            (
                "README.md",
                "# Aurora\n\nFrame timing and interpolation examples.\n",
            ),
            ("package.json", "{\"name\":\"aurora\",\"private\":true}\n"),
            ("LICENSE", "Released under the MIT license.\n"),
        ] {
            zip.start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(raw.as_bytes()).unwrap();
        }
        drop(zip.finish().unwrap());
        let files = if scene == "Aurora-ZIP" {
            vec![app, bundle]
        } else {
            vec![bundle, app]
        };
        let prefs = Settings {
            auto_tools: false,
            sticky_scroll: false,
            ..Default::default()
        };
        *self = App::configured(ctx, root, files, None, true, prefs);
        self.visual_test = true;
        self.ts_partial = Some(false);
        self.trusted = true;
        self.banner = false;
        if scene == "Aurora-ZIP" {
            self.binary_mode(self.current(), true);
        }
        if scene == "Aurora-Binary" {
            self.action(ctx, Action::BinaryBits);
        }
        let doc = self.doc_mut().binary.as_mut().expect("binary viewer");
        doc.fixture = Some(dir);
        if scene == "Aurora-Hex" {
            doc.position.anchor = 1;
        }
        if scene == "Aurora-ZIP" {
            doc.position.anchor = 3;
        }
    }
    pub(crate) fn binary_capture_ready(&self, scene: &str) -> bool {
        self.doc().binary.as_ref().is_some_and(|doc| {
            doc.fixture.is_some()
                && doc.job.is_none()
                && !doc.page.data.is_empty()
                && (scene != "Aurora-ZIP" || doc.directory.is_some())
                && !self.project.indexing
        })
    }
}
