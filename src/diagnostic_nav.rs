//! Navigate the current language and extension diagnostics together. Keep the
//! last marker's identity rather than an index into a changing list of errors.
use super::*;
use lsp::Diagnostic;

#[derive(Default)]
pub(super) struct State(Option<Visit>);

struct Visit {
    path: PathBuf,
    revision: u64,
    diagnostic: Diagnostic,
}

type Position = (usize, usize);
type MarkerKey<'a> = (&'a Path, Position, Position, u8, &'a str);

fn key<'a>(path: &'a Path, marker: &'a Diagnostic) -> MarkerKey<'a> {
    (
        path,
        (marker.line, marker.column),
        (marker.end_line, marker.end_column),
        marker.severity,
        &marker.message,
    )
}

enum Destination {
    Tab(usize),
    File(Box<Doc>),
}

fn checked_doc(root: &Path, canonical_root: &Path, path: &Path) -> Option<Doc> {
    // Never call App::open on an unverified path. It can open a directory
    // in another window, and a symlink can lead outside the trusted folder.
    if !path.is_absolute()
        || !path.starts_with(root)
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return None;
    }
    let resolved = path.canonicalize().ok()?;
    if !resolved.starts_with(canonical_root) || !resolved.is_file() {
        return None;
    }
    Doc::open(path).ok()
}

impl App {
    fn next_marker(&self, backward: bool) -> Option<(Destination, Diagnostic)> {
        let mut markers = self
            .language
            .diags
            .iter()
            .chain(&self.extensions.diags)
            .flat_map(|(path, entries)| entries.iter().map(move |d| (key(path, d), d)))
            .collect::<Vec<_>>();
        markers.sort_unstable_by_key(|m| m.0);
        markers.dedup_by_key(|m| m.0);
        if markers.is_empty() {
            return None;
        }

        let doc = self.doc();
        let cursor = doc.b.primary();
        let from = doc.b.row_col(cursor.start());
        let to = doc.b.row_col(cursor.end());
        let previous = self.diagnostic_nav.0.as_ref().filter(|last| {
            let d = &last.diagnostic;
            doc.path.as_ref() == Some(&last.path)
                && doc.b.revision == last.revision
                && from == (d.line, d.column)
                && to == (d.end_line, d.end_column)
        });
        if backward {
            markers.reverse();
        }
        let start = markers
            .iter()
            .position(|(order, _)| {
                if let Some(last) = previous {
                    let last = key(&last.path, &last.diagnostic);
                    return if backward {
                        *order < last
                    } else {
                        *order > last
                    };
                }
                let Some(current) = doc.path.as_deref() else {
                    return true;
                };
                if backward {
                    (order.0, order.1) <= (current, to)
                } else {
                    (order.0, order.2) >= (current, from)
                }
            })
            .unwrap_or(0);
        markers.rotate_left(start);

        let mut disk = None;
        let mut attempted = None;
        for ((path, begin, end, _, _), marker) in markers {
            if end < begin {
                continue;
            }
            let open = self
                .docs
                .iter()
                .position(|d| d.path.as_deref() == Some(path));
            let target = if let Some(index) = open {
                &self.docs[index]
            } else {
                if !self.has_folder || !self.trusted {
                    continue;
                }
                if attempted != Some(path) {
                    attempted = Some(path);
                    disk = self
                        .project
                        .root
                        .canonicalize()
                        .ok()
                        .and_then(|base| checked_doc(&self.project.root, &base, path));
                }
                let Some(file) = disk.as_ref() else { continue };
                file
            };
            // Stale coordinates must not jump to a different character after
            // an edit or disk change. An empty span at the end of a line is valid.
            let valid = |(line, col)| target.b.row_col(target.b.pos(line, col)) == (line, col);
            if valid(begin) && valid(end) {
                let destination = match open {
                    Some(index) => Destination::Tab(index),
                    None => Destination::File(Box::new(disk.take()?)),
                };
                return Some((destination, marker.clone()));
            }
        }
        None
    }

    pub(super) fn visit_diagnostic(&mut self, backward: bool) {
        let Some((destination, diagnostic)) = self.next_marker(backward) else {
            self.diagnostic_nav = State::default();
            self.language.hover = None;
            self.notice("No problems to navigate.");
            return;
        };
        self.remember();
        let index = match destination {
            Destination::Tab(index) => index,
            Destination::File(doc) => self.add(*doc),
        };
        self.activate(index);
        let doc = &mut self.docs[index];
        let Some(path) = doc.path.clone() else { return };
        let start = doc.b.pos(diagnostic.line, diagnostic.column);
        let end = doc.b.pos(diagnostic.end_line, diagnostic.end_column);
        doc.b.select(end, start);
        doc.view.reveal = true;
        let severity = match diagnostic.severity {
            1 => "Error",
            2 => "Warning",
            3 => "Information",
            _ => "Hint",
        };
        let text = format!("{severity} · {}", diagnostic.message);
        self.status = Some((
            text.lines().next().unwrap_or(severity).into(),
            Instant::now(),
        ));
        self.language.mouse.clear();
        self.language.dismiss_hints();
        self.language.verbosity = None;
        self.language.hover = Some((index, doc.b.revision, start, text));
        self.diagnostic_nav.0 = Some(Visit {
            path,
            revision: doc.b.revision,
            diagnostic,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(from: Position, to: Position, message: &str) -> Diagnostic {
        Diagnostic {
            source: "fixture".into(),
            line: from.0,
            column: from.1,
            end_line: to.0,
            end_column: to.1,
            severity: 1,
            message: message.to_owned(),
        }
    }

    fn f8(app: &mut App, ctx: &Context, backward: bool) {
        let event = Event::Key {
            key: Key::F8,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                shift: backward,
                ..Modifiers::NONE
            },
        };
        let _ = ctx.run(
            RawInput {
                events: vec![event],
                ..Default::default()
            },
            |ctx| app.keyboard(ctx),
        );
    }

    #[test]
    fn f8_merges_providers_and_wraps_in_both_directions_without_editing() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        fs::write(&a, "ab🙂yz\nnext\n").unwrap();
        fs::write(&b, "second").unwrap();
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            dir.path().to_owned(),
            vec![b.clone(), a.clone()],
            None,
        );
        app.prefs = Settings::default();
        app.trusted = false;
        let first = marker((0, 2), (0, 3), "First");
        let mut related = marker((0, 2), (0, 3), "Related");
        related.severity = 2;
        app.language.diags.insert(
            a.clone(),
            vec![marker((0, 3), (1, 2), "Multiline"), first.clone()],
        );
        app.extensions.diags.insert(a.clone(), vec![related, first]);
        app.extensions
            .diags
            .insert(b.clone(), vec![marker((0, 6), (0, 6), "At EOF")]);
        f8(&mut app, &ctx, false);
        assert_eq!(app.doc().b.selected_text(), "🙂");
        assert!(app.doc().view.reveal);
        assert!(app.language.hover.as_ref().unwrap().3.contains("First"));
        f8(&mut app, &ctx, false);
        assert!(
            app.language
                .hover
                .as_ref()
                .unwrap()
                .3
                .contains("Warning · Related")
        );
        f8(&mut app, &ctx, false);
        assert_eq!(app.doc().b.selected_text(), "yz\nne");
        f8(&mut app, &ctx, false);
        assert_eq!(app.doc().path.as_ref(), Some(&b));
        assert_eq!(app.doc().b.primary().head, 6);
        f8(&mut app, &ctx, false);
        assert_eq!(app.doc().path.as_ref(), Some(&a));
        assert_eq!(app.doc().b.selected_text(), "🙂");
        f8(&mut app, &ctx, true);
        assert_eq!(app.doc().path.as_ref(), Some(&b));
        f8(&mut app, &ctx, true);
        assert_eq!(app.doc().b.selected_text(), "yz\nne");
        assert!(app.docs.iter().all(|d| !d.dirty() && d.b.revision == 0));
    }

    #[test]
    fn unopened_files_require_trust_and_containment_and_invalid_ranges_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir(&root).unwrap();
        let open = root.join("a.txt");
        let file = root.join("b.txt");
        let outside = dir.path().join("outside.txt");
        for path in [&open, &file, &outside] {
            fs::write(path, "01234").unwrap();
        }
        let mut app = App::new(&Context::default(), root.clone(), vec![open.clone()], None);
        app.trusted = false;
        app.doc_mut().b.insert("unsaved");
        app.language.diags.insert(
            open.clone(),
            vec![
                marker((0, 3), (0, 1), "Reversed"),
                marker((1, 1), (3, 2), "Stale"),
            ],
        );
        for path in [
            root.join("../outside.txt"),
            outside,
            root.clone(),
            file.clone(),
        ] {
            app.extensions
                .diags
                .insert(path, vec![marker((0, 1), (0, 4), "Issue")]);
        }
        app.visit_diagnostic(false);
        assert_eq!(app.docs.len(), 1);
        assert_eq!(app.doc().b.text(), "unsaved01234");
        assert!(app.language.hover.is_none());
        app.trusted = true;
        app.visit_diagnostic(false);
        assert_eq!(app.doc().path.as_ref(), Some(&file));
        assert_eq!(app.doc().b.selected_text(), "123");
        app.visit_diagnostic(false);
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.doc().path.as_ref(), Some(&file));
        assert_eq!(app.docs[0].b.text(), "unsaved01234");
        assert_eq!(fs::read_to_string(open).unwrap(), "01234");
    }
}
