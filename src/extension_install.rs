//! Installation review for local VSIX replacement, extension dependencies
//! and extension packs. Nothing in a manifest can initiate a registry request.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct Choice {
    id: String,
    selected: bool,
}
enum Review {
    Local(Box<packages::PreparedVsix>),
    Related {
        source: String,
        choices: Vec<Choice>,
    },
}
struct Progress {
    cancelled: Arc<AtomicBool>,
    updates: Receiver<(usize, String)>,
    current: String,
    position: usize,
    count: usize,
}
impl Drop for Progress {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}
#[derive(Default)]
pub(super) struct State {
    preparing: Option<Receiver<Result<packages::PreparedVsix, String>>>,
    queued: Option<PathBuf>,
    review: Option<Review>,
    progress: Option<Progress>,
}
impl State {
    pub(super) fn preparing(&self) -> bool {
        self.preparing.is_some()
    }
    pub(super) fn modal(&self) -> bool {
        self.review.is_some()
    }
}

pub(crate) fn missing_ids(ids: &[String], packages: &[Package]) -> Vec<String> {
    let mut existing = packages
        .iter()
        .map(|p| p.id.clone())
        .collect::<HashSet<_>>();
    ids.iter()
        .filter(|id| marketplace::valid_id(id))
        .map(|id| id.to_ascii_lowercase())
        .filter(|id| existing.insert(id.clone()))
        .collect()
}
pub(crate) fn dependency_notice(ui: &mut Ui, packages: &[Package], id: &str) {
    let affected = packages::paused_by(packages, id);
    if affected.is_empty() {
        return;
    }
    let text = if affected.len() == 1 {
        "One extension will pause until its dependencies are enabled again.".to_owned()
    } else {
        format!(
            "{} extensions will pause until their dependencies are enabled again.",
            affected.len()
        )
    };
    ui.label(RichText::new(text).color(colors().orange));
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.;
        let height = (ui.ctx().content_rect().height() - 322.).clamp(22., 88.);
        ScrollArea::vertical().max_height(height).show_rows(
            ui,
            20.,
            affected.len(),
            |ui, range| {
                for id in &affected[range] {
                    ui.add_sized(vec2(ui.available_width(), 20.), Label::new(*id).truncate())
                        .on_hover_text(*id);
                }
            },
        );
    });
}

fn run_batch(
    ids: Vec<String>,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(usize, &str),
    mut install: impl FnMut(&str) -> Result<(), String>,
) -> Result<String, String> {
    let total = ids.len();
    let mut installed = 0;
    let mut failed = 0;
    let mut errors = Vec::new();
    for (index, id) in ids.into_iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        progress(index + 1, &id);
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        match install(&id) {
            Ok(()) => installed += 1,
            Err(error) => {
                failed += 1;
                if errors.len() < 6 {
                    errors.push(format!(
                        "{id}  {}",
                        error.chars().take(240).collect::<String>()
                    ));
                }
            }
        }
    }
    let left = total - installed - failed;
    let mut message = format!("Installed {installed} of {total} extensions.");
    if installed > 0 {
        message.push_str(" Enable each one to use it.");
    }
    if left > 0 {
        message.push_str(&format!(" Skipped {left}."));
    }
    if failed > 0 {
        message.push_str(&format!(" {failed} failed.\n{}", errors.join("\n")));
    }
    if installed == 0 {
        Err(message)
    } else {
        Ok(message)
    }
}

impl Manager {
    pub fn install_vsix(&mut self, ctx: &Context, path: PathBuf) {
        if self.busy() || self.modal() {
            if self.installation.queued.is_none() {
                self.installation.queued = Some(path);
            } else {
                self.hint = "Another VSIX is waiting for review.".into();
            }
            return;
        }
        let (send, recv) = mpsc::channel();
        self.installation.preparing = Some(recv);
        self.hint = "Checking the VSIX package...".into();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let _ = send.send(packages::PreparedVsix::prepare(&path));
            repaint.request_repaint();
        });
    }
    fn publish_vsix(&mut self, ctx: &Context, plan: packages::PreparedVsix) {
        let replacing = plan.previous.is_some();
        if replacing {
            self.stop();
        }
        self.submit(ctx, move || {
            plan.publish().map(|pkg| {
                let action = if replacing { "Updated" } else { "Installed" };
                format!(
                    "{action} {} v{}. Select Enable to use it.",
                    pkg.name, pkg.version
                )
            })
        });
    }
    pub(super) fn poll_install(&mut self, ctx: &Context) {
        if self.job.is_none() {
            self.installation.progress = None;
        }
        if let Some(progress) = self.installation.progress.as_mut() {
            while let Ok((index, id)) = progress.updates.try_recv() {
                progress.position = index;
                progress.current = id;
            }
        }
        if self.modal() {
            return;
        }
        if let Some(receiver) = &self.installation.preparing {
            let next = receiver.try_recv();
            if matches!(next, Err(TryRecvError::Empty)) {
                return;
            }
            self.installation.preparing = None;
            self.hint.clear();
            match next {
                Ok(Ok(plan)) if plan.previous.is_none() => self.publish_vsix(ctx, plan),
                Ok(Ok(plan)) => self.installation.review = Some(Review::Local(Box::new(plan))),
                Ok(Err(message)) => self.hint = message,
                Err(_) => self.hint = "VSIX review stopped.".into(),
            }
        }
        if !self.busy()
            && !self.modal()
            && let Some(path) = self.installation.queued.take()
        {
            self.install_vsix(ctx, path);
        }
    }
    pub(crate) fn review_related(&mut self, source: String, ids: Vec<String>) {
        if self.busy() || self.modal() {
            return;
        }
        let choices = missing_ids(&ids, &self.packages)
            .into_iter()
            .filter(|id| !id.eq_ignore_ascii_case(&source))
            .map(|id| Choice { id, selected: true })
            .collect::<Vec<_>>();
        if choices.is_empty() {
            self.hint = "No missing extensions.".into();
            return;
        }
        self.installation.review = Some(Review::Related { source, choices });
    }
    fn install_related(&mut self, ctx: &Context, choices: Vec<Choice>) {
        let selected = choices
            .into_iter()
            .filter(|c| c.selected)
            .map(|c| c.id)
            .collect::<Vec<_>>();
        let ids = missing_ids(&selected, &self.packages);
        if ids.is_empty() || self.busy() {
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let (send, updates) = mpsc::channel();
        self.installation.progress = Some(Progress {
            cancelled: cancelled.clone(),
            updates,
            current: ids[0].clone(),
            position: 1,
            count: ids.len(),
        });
        let repaint = ctx.clone();
        self.submit(ctx, move || {
            run_batch(
                ids,
                &cancelled,
                |index, id| {
                    let _ = send.send((index, id.to_owned()));
                    repaint.request_repaint();
                },
                |id| {
                    let query = marketplace::Query {
                        exact: Some(id.to_owned()),
                        ..Default::default()
                    };
                    let item = marketplace::search_page(&query, 0)?
                        .items
                        .into_iter()
                        .find(|p| p.id == id)
                        .ok_or("Extension not found on Open VSX.")?;
                    if cancelled.load(Ordering::Relaxed) {
                        return Err("Stopped before downloading.".into());
                    }
                    marketplace::install(&item).map(|_| ())
                },
            )
        });
    }
    pub(crate) fn install_progress(&self, ui: &mut Ui) {
        let Some(p) = &self.installation.progress else {
            return;
        };
        let stopped = p.cancelled.load(Ordering::Relaxed);
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(4., 4.);
                ui.horizontal(|ui| {
                    let label = if stopped {
                        "Stopping after this request".into()
                    } else {
                        format!("Installing {} of {}   {}", p.position, p.count, p.current)
                    };
                    ui.add_sized(
                        vec2((ui.available_width() - 30.).max(42.), 22.),
                        Label::new(RichText::new(&label).size(12.)).truncate(),
                    )
                    .on_hover_text(label);
                    if !stopped && btn(ui, icons::CLOSE, "Stop installing the remaining extensions")
                    {
                        p.cancelled.store(true, Ordering::Relaxed);
                    }
                });
                ui.add(
                    egui::ProgressBar::new((p.position - 1) as f32 / p.count as f32)
                        .desired_height(3.),
                );
            });
    }
    pub(crate) fn install_review(&mut self, ctx: &Context) -> bool {
        let Some(review) = &mut self.installation.review else {
            return false;
        };
        let mut accept = false;
        let mut cancel = false;
        let response = egui::Modal::new(Id::new("vsix-install-review")).show(ctx, |ui| {
            let viewport = ctx.content_rect();
            ui.set_width((viewport.width() - 56.).clamp(204., 450.));
            ui.spacing_mut().item_spacing = vec2(8., 10.);
            let mut can_install = true;
            let title = match review {
                Review::Local(plan) => {
                    let old = plan.previous.as_ref().expect("replacement package");
                    ui.label(RichText::new("Replace this extension?").font(semibold(18.)));
                    ui.label(format!(
                        "{}    v{}  \u{2192}  v{}",
                        old.id, old.version, plan.package.version
                    ));
                    let (status, tint) = if plan.package.signed {
                        ("Open VSX signature verified.", colors().dim)
                    } else {
                        (
                            "This local VSIX has no verified signature.",
                            colors().orange,
                        )
                    };
                    ui.label(RichText::new(status).size(12.).color(tint));
                    dependency_notice(ui, &self.packages, &old.id);
                    ui.label("After replacement, review and enable the new version separately.");
                    "Replace".to_owned()
                }
                Review::Related { source, choices } => {
                    ui.label(RichText::new("Install missing extensions?").font(semibold(18.)));
                    ui.add(Label::new(format!("Requested by {source}")).truncate())
                        .on_hover_text(source.as_str());
                    ui.label(
                        "Oxide will send the selected identifiers to Open VSX and verify each \
                         signature. Installed extensions stay disabled until you enable them.",
                    );
                    ui.horizontal(|ui| {
                        let mut all = choices.iter().all(|c| c.selected);
                        if ui.checkbox(&mut all, "Select All").changed() {
                            for item in choices.iter_mut() {
                                item.selected = all;
                            }
                        }
                        ui.weak(format!("{} missing", choices.len()));
                    });
                    ScrollArea::vertical()
                        .max_height((viewport.height() - 294.).clamp(55., 286.))
                        .show_rows(ui, 20., choices.len(), |ui, range| {
                            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                            for item in &mut choices[range] {
                                ui.checkbox(&mut item.selected, &item.id)
                                    .on_hover_text(&item.id);
                            }
                        });
                    let count = choices.iter().filter(|c| c.selected).count();
                    can_install = count > 0;
                    format!("Install {count}")
                }
            };
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(can_install, |ui| {
                    accept = action_button(ui, &title, true).clicked();
                });
                cancel = action_button(ui, "Cancel", false).clicked();
            });
        });
        if accept {
            match self
                .installation
                .review
                .take()
                .expect("pending installation")
            {
                Review::Local(plan) => self.publish_vsix(ctx, *plan),
                Review::Related { choices, .. } => self.install_related(ctx, choices),
            }
        } else if cancel || response.should_close() {
            let previous = self.installation.review.take();
            if matches!(previous, Some(Review::Local(_))) {
                // Removing a large staging tree must not block a frame.
                thread::spawn(move || drop(previous));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_package_review_excludes_existing_duplicates_and_unparseable_ids() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"publisher":"fixture","name":"local","version":"1.0.0"}"#,
        )
        .unwrap();
        let package = Package::parse(dir.path(), false).unwrap();
        let requested = [
            "Fixture.Local",
            "fixture.remote",
            "Fixture.REMOTE",
            "https://example.invalid",
            "other.valid",
            "extra.parts.invalid",
            "@id:other.valid",
        ]
        .map(String::from);
        assert_eq!(
            missing_ids(&requested, &[package]),
            ["fixture.remote", "other.valid"]
        );
    }
    #[test]
    fn partial_batches_report_failures_and_cancel_before_another_download() {
        let stop = AtomicBool::new(false);
        let mut requested = Vec::new();
        let result = run_batch(
            vec!["one".into(), "two".into(), "three".into(), "four".into()],
            &stop,
            |n, _| {
                if n == 3 {
                    stop.store(true, Ordering::Relaxed);
                }
            },
            |id| {
                requested.push(id.to_owned());
                if id == "two" {
                    Err("Unable to verify".into())
                } else {
                    Ok(())
                }
            },
        );
        let summary = result.unwrap();
        assert_eq!(requested, ["one", "two"]);
        assert!(
            summary.contains("Installed 1 of 4")
                && summary.contains("Skipped 2")
                && summary.contains("two  Unable to verify")
        );
        assert!(
            run_batch(
                vec!["one".into()],
                &stop,
                |_, _| panic!("cancelled"),
                |_| panic!("cancelled")
            )
            .is_err()
        );
    }
}
