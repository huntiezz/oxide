//! Extension editor. The header works even if documentation is missing
//! or offline. Optional remote resources share the selected release's scope.
use super::*;
use marketplace::Details;
fn item<'a>(
    id: &str,
    local: Option<&'a Package>,
    remote: Option<&'a Listing>,
    results: &'a [Listing],
) -> Option<Item<'a>> {
    remote
        .filter(|p| p.id == id)
        .map(Item::Remote)
        .or_else(|| local.map(Item::Local))
        .or_else(|| results.iter().find(|p| p.id == id).map(Item::Remote))
}
fn metadata(ui: &mut Ui, entry: Item<'_>, local: Option<&Package>) {
    let c = colors();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8., 4.);
        if entry.verified() {
            ui.label(RichText::new(VERIFIED).size(15.).color(c.link))
                .on_hover_text("Verified publisher namespace on Open VSX");
        }
        ui.label(RichText::new(entry.publisher()).size(14.).color(c.strong));
        if let Item::Remote(p) = entry {
            ui.weak("|");
            ui.label(format!("{DOWNLOAD}  {}", downloads(p.downloads)))
                .on_hover_text(format!("{} downloads on Open VSX", p.downloads));
            if let Some(rating) = p.rating {
                ui.weak("|");
                ui.label(RichText::new(STAR).size(15.).color(c.orange));
                ui.label(format!("{rating:.1}  ({})", p.reviews))
                    .on_hover_text("Average rating and number of reviews");
            }
        }
        ui.weak("|");
        ui.weak(if entry.remote() {
            "Open VSX"
        } else if local.is_some_and(|p| p.owned) {
            "Installed in Oxide"
        } else {
            "VS Code · Read only"
        });
    });
}
fn controls(
    ui: &mut Ui,
    entry: Item<'_>,
    local: Option<&Package>,
    busy: bool,
    trusted: bool,
    pending: &mut Option<Event>,
) {
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(7., 6.);
            if let Some(pkg) = local {
                if let Item::Remote(next) = entry
                    && next.version != pkg.version
                    && pkg.owned
                    && primary(
                        ui,
                        &format!(
                            "Update to {}",
                            next.version.chars().take(24).collect::<String>()
                        ),
                    )
                {
                    *pending = Some(Event::Install(Box::new(next.clone())));
                }
                if pkg.paused && primary(ui, "Review Dependencies") {
                    *pending = Some(Event::Dependencies(pkg.id.clone()));
                }
                if pkg.enabled || pkg.paused {
                    if secondary(ui, "Disable") {
                        *pending = Some(Event::Disable(Box::new(pkg.clone())));
                    }
                } else if !crate::cli::profile().disabled(&pkg.id) && primary(ui, "Enable") {
                    *pending = Some(Event::Enable(Box::new(pkg.clone())));
                }
                if pkg.owned {
                    if secondary(ui, "Uninstall") {
                        *pending = Some(Event::Remove(Box::new(pkg.clone())));
                    }
                } else if let Item::Remote(item) = entry
                    && secondary(ui, "Install in Oxide")
                {
                    *pending = Some(Event::Install(Box::new(item.clone())));
                }
                if !trusted && pkg.enabled && ui.link("Manage Workspace Trust").clicked() {
                    *pending = Some(Event::Trust);
                }
            } else if let Item::Remote(p) = entry
                && primary(ui, "Install")
            {
                *pending = Some(Event::Install(Box::new(p.clone())));
            }
            ui.menu_button(i::SETTINGS_GEAR, |ui| {
                row_actions(ui, entry, local, busy, pending)
            })
            .response
            .on_hover_text("Manage Extension");
            if let Item::Remote(p) = entry
                && ui.link(format!("Open VSX  {}", i::LINK_EXTERNAL)).clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(p.public_link()));
            }
        });
    });
    if busy {
        ui.add(Spinner::new().size(14.));
    }
    if let Some(pkg) = local {
        if entry.version() != pkg.version {
            ui.weak(format!("Installed version   {}", pkg.version));
        }
        if pkg.enabled && !trusted && pkg.main.is_some() {
            ui.label(
                RichText::new("Extension code is paused in Restricted Mode.")
                    .color(colors().orange),
            );
        } else if pkg.paused {
            ui.label(
                RichText::new(
                    "This extension will resume when its required extensions are enabled.",
                )
                .color(colors().orange),
            );
        } else if crate::cli::profile().disabled(&pkg.id) {
            ui.weak("This extension was disabled by the command line for this window.");
        } else if !pkg.enabled {
            ui.weak("This extension is disabled in Oxide.");
        }
    } else if matches!(entry,Item::Remote(item) if item.deprecated) {
        ui.label(
            RichText::new("This release has been deprecated by its publisher.")
                .color(colors().orange),
        );
    } else {
        ui.weak("Oxide checks the Open VSX signature before installing. You choose when to enable the extension.");
    }
}
fn header(
    ui: &mut Ui,
    icons: &mut HashMap<String, TextureHandle>,
    entry: Item<'_>,
    local: Option<&Package>,
    busy: bool,
    trusted: bool,
    pending: &mut Option<Event>,
) {
    let width = ui.available_width();
    let side = if width > 740. {
        128.
    } else if width > 515. {
        82.
    } else {
        50.
    };
    let compact = width < 450.;
    ui.add_space(19.);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
        icon(ui, icons, &entry, r);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.;
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    Label::new(RichText::new(entry.name()).font(semibold(if compact {
                        19.
                    } else {
                        26.
                    })))
                    .wrap(),
                );
                ui.weak(format!("v{}", entry.version()));
            });
            metadata(ui, entry, local);
            if !compact {
                ui.add(Label::new(RichText::new(entry.description()).size(14.)).wrap());
                controls(ui, entry, local, busy, trusted, pending);
            }
        });
    });
    if compact {
        ui.label(entry.description());
        controls(ui, entry, local, busy, trusted, pending);
    }
    ui.add_space(8.);
}
fn tabbar(ui: &mut Ui, selected: &mut Tab, details: Option<&Details>, market: bool) {
    let c = colors();
    let narrow = ui.available_width() < 550.;
    let has_deps = details.is_some_and(|d| !d.pack.is_empty() || !d.dependencies.is_empty());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(if narrow { 10. } else { 20. }, 1.);
        for (tab, label) in [
            (Tab::Details, "Details"),
            (
                Tab::Features,
                if narrow {
                    "Features"
                } else {
                    "Feature Contributions"
                },
            ),
            (Tab::Changelog, "Changelog"),
            (Tab::Dependencies, "Dependencies"),
            (Tab::Versions, "Versions"),
        ] {
            if (tab == Tab::Versions && !market) || (tab == Tab::Dependencies && !has_deps) {
                continue;
            }
            let active = *selected == tab;
            let color = if active { c.strong } else { c.dim };
            let text = ui
                .painter()
                .layout_no_wrap(label.into(), FontId::proportional(13.), color);
            let (r, response) =
                ui.allocate_exact_size(vec2(text.size().x + 2., 33.), Sense::click());
            let (hover, press) = button_motion(ui, &response);
            ui.painter().galley_with_override_text_color(
                r.center() - text.size() * 0.5 + vec2(0., press * 0.4),
                text,
                color.lerp_to_gamma(c.strong, hover),
            );
            if active || hover > 0. {
                let line = if active {
                    c.link
                } else {
                    c.dim.gamma_multiply(hover)
                };
                ui.painter()
                    .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1f32, line));
            }
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                *selected = tab;
            }
        }
    });
    ui.separator();
    ui.add_space(5.);
}

fn key_value(ui: &mut Ui, key: &str, value: &str) {
    if value.trim().is_empty() {
        return;
    }
    ui.label(RichText::new(key).size(12.).color(colors().dim));
    ui.add(
        Label::new(RichText::new(value).size(13.))
            .wrap()
            .selectable(true),
    );
    ui.add_space(4.);
}
fn sidebar(ui: &mut Ui, entry: Item<'_>, data: &Details, pending: &mut Option<Event>) {
    ui.spacing_mut().item_spacing.y = 3.;
    ui.horizontal(|ui| {
        ui.label(RichText::new("More Info").font(semibold(14.)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if btn(ui, COPY, "Copy Extension ID") {
                ui.ctx().copy_text(entry.id().into());
            }
        });
    });
    ui.separator();
    ui.add_space(5.);
    key_value(ui, "Identifier", entry.id());
    key_value(ui, "Version", entry.version());
    if let Item::Local(pkg) = entry {
        key_value(
            ui,
            "Package signature",
            if pkg.signed {
                "Open VSX signature verified at installation"
            } else {
                "No signature checked by Oxide"
            },
        );
    }
    if let Item::Remote(r) = entry {
        key_value(ui, "Last updated", &r.published);
    }
    key_value(ui, "VS Code engine", &data.engine);
    key_value(ui, "License", &data.license);
    key_value(ui, "Platform", &data.target);
    if data.size != 0 {
        let size = if data.size >= 1024 * 1024 {
            format!("{:.1} MiB", data.size as f64 / 1048576.)
        } else {
            format!("{:.0} KiB", data.size as f64 / 1024.)
        };
        key_value(ui, "Download size", &size);
    }
    if !data.categories.is_empty() {
        ui.add_space(5.);
        ui.label(RichText::new("Categories").font(semibold(13.)));
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5., 4.);
            for label in &data.categories {
                if let Some(category) = marketplace::CATEGORIES
                    .iter()
                    .find(|c| label.eq_ignore_ascii_case(c))
                {
                    if ui
                        .button(label)
                        .on_hover_text("Browse category on Open VSX")
                        .clicked()
                    {
                        *pending = Some(Event::Browse(Query {
                            category: Some(category),
                            ..Default::default()
                        }));
                    }
                } else {
                    ui.label(label);
                }
            }
        });
    }
    if !data.tags.is_empty() {
        ui.add_space(9.);
        ui.label(RichText::new("Tags").font(semibold(13.)));
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(7., 3.);
            for tag in data.tags.iter().take(25) {
                if ui.link(tag).on_hover_text("Search Open VSX").clicked() {
                    *pending = Some(Event::Browse(Query {
                        term: tag.clone(),
                        ..Default::default()
                    }));
                }
            }
        });
    }
}
fn feature_list(
    ui: &mut Ui,
    details: &Details,
    local: Option<&Package>,
    pending: &mut Option<Event>,
) {
    let callable = local.filter(|p| p.enabled && extensions::use_node(p));
    if details.features.is_empty() && details.commands.is_empty() {
        ui.weak("No feature contributions in this manifest.");
    }
    for (heading, values) in [
        ("Contributions", &details.features),
        ("Languages", &details.languages),
        ("Activation Events", &details.activation),
    ] {
        if !values.is_empty() {
            key_value(ui, heading, &values.join("  ·  "));
        }
    }
    if !details.commands.is_empty() {
        ui.add_space(9.);
        ui.label(
            RichText::new(format!("Commands ({})", details.commands.len())).font(semibold(16.)),
        );
        ui.separator();
        for (id, label) in &details.commands {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 66.).max(60.));
                    ui.add(Label::new(label).wrap());
                    ui.add(
                        Label::new(RichText::new(id).monospace().size(12.).color(colors().dim))
                            .wrap()
                            .selectable(true),
                    );
                });
                if callable.is_some_and(|p| p.commands.iter().any(|(key, _)| key == id))
                    && secondary(ui, "Run")
                {
                    *pending = Some(Event::Command(id.clone()));
                }
            });
            ui.separator();
        }
    }
}
fn dependencies(
    ui: &mut Ui,
    source: &str,
    details: &Details,
    packages: &[Package],
    busy: bool,
    pending: &mut Option<Event>,
) {
    for (heading, ids) in [
        ("Extension Dependencies", &details.dependencies),
        ("Extension Pack", &details.pack),
    ] {
        if ids.is_empty() {
            continue;
        }
        let missing = extensions::missing_ids(ids, packages);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(heading).font(semibold(17.)));
            if !missing.is_empty() {
                ui.add_enabled_ui(!busy, |ui| {
                    if secondary(ui, &format!("Install Missing ({})", missing.len())) {
                        *pending = Some(Event::Review(source.to_owned(), missing));
                    }
                });
            }
        });
        ui.weak("Select a package to inspect it before installing or enabling it.");
        for id in ids {
            if !marketplace::valid_id(id) {
                ui.weak("Invalid extension identifier");
                continue;
            }
            let local = packages.iter().find(|p| p.id.eq_ignore_ascii_case(id));
            ui.horizontal_wrapped(|ui| {
                if ui.link(id).clicked() {
                    *pending = Some(match local {
                        Some(pkg) => Item::Local(pkg).select(),
                        None => Event::Browse(query_for(id)),
                    });
                }
                if let Some(pkg) = local {
                    if pkg.enabled {
                        ui.weak("Enabled");
                    } else if pkg.paused {
                        if ui.link("Review Dependencies").clicked() {
                            *pending = Some(Event::Dependencies(pkg.id.clone()));
                        }
                    } else if crate::cli::profile().disabled(&pkg.id) {
                        ui.weak("Disabled by the command line");
                    } else if !busy && ui.link("Enable").clicked() {
                        *pending = Some(Event::Enable(Box::new(pkg.clone())));
                    }
                } else {
                    ui.weak("Open VSX");
                }
            });
        }
        ui.separator();
    }
}

fn versions(
    ui: &mut Ui,
    p: &Listing,
    data: &Details,
    local: Option<&Package>,
    busy: bool,
    pending: &mut Option<Event>,
) {
    ui.label(RichText::new("Available versions").font(semibold(17.)));
    ui.weak("Each package is checked for your platform. Replacing an installed version requires confirmation.");
    if data.versions.is_empty() {
        ui.weak("No release history was provided.");
    }
    for version in &data.versions {
        ui.horizontal_wrapped(|ui| {
            ui.monospace(version);
            if *version == p.version {
                ui.weak("Current listing");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if local.is_some_and(|pkg| pkg.version == *version) {
                    ui.weak("Installed");
                } else if !busy
                    && secondary(ui, "Install")
                    && let Some(item) = p.versioned(version)
                {
                    *pending = Some(Event::Install(Box::new(item)));
                }
            });
        });
        ui.separator();
    }
}

fn summary(ui: &mut Ui, entry: Item<'_>, data: &Details, pending: &mut Option<Event>) {
    if let Item::Local(pkg) = entry {
        let support = if pkg.id == luau::ID {
            "Uses the native Luau language adapter in trusted folders."
        } else if pkg.id == "johnnymorganz.stylua" {
            "Format Document uses a locally installed StyLua executable in trusted folders."
        } else if pkg.main.is_some() {
            "This package uses the local Node.js host. Some VS Code extension features require Oxide Workbench."
        } else {
            "Oxide reads declarative features including language associations, themes and snippets."
        };
        ui.label(support);
        ui.horizontal_wrapped(|ui| {
            if ui.link("Open Oxide Workbench").clicked() {
                *pending = Some(Event::Workbench);
            }
            if ui.link("Find versions on Open VSX").clicked() {
                *pending = Some(Event::Browse(query_for(entry.id())));
            }
        });
        ui.add_space(8.);
    }
    if let Some(readme) = &data.readme {
        render_readme(ui, readme);
    } else {
        ui.label(RichText::new(entry.name()).font(semibold(20.)));
        ui.label(entry.description());
        ui.weak("A README is unavailable for this release.");
    }
}

impl App {
    pub fn extension_title(&self) -> Option<String> {
        let mgr = &self.extensions;
        let id = mgr.selected.as_ref()?;
        let local = mgr.packages.iter().find(|p| p.id == *id);
        let entry = item(id, local, mgr.browser.remote.as_ref(), &mgr.results)?;
        Some(format!("Extension: {}", entry.name()))
    }
    pub fn extension_details(&mut self, ui: &mut Ui) {
        let mgr = &mut self.extensions;
        let Some(id) = mgr.selected.clone() else {
            return;
        };
        let local = mgr.packages.iter().find(|p| p.id == id);
        let Some(entry) = item(&id, local, mgr.browser.remote.as_ref(), &mgr.results) else {
            mgr.selected = None;
            return;
        };
        let mut event = None;
        let busy = mgr.busy();
        let data = mgr.browser.details.as_ref();
        let margin = if ui.available_width() > 710. { 28 } else { 16 };
        let selected = mgr.browser.tab;
        let loading = mgr.browser.loading();
        ScrollArea::vertical()
            .id_salt(("extension-editor", &id, selected, entry.remote()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(margin, 0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = vec2(8., 7.);
                        header(
                            ui,
                            &mut mgr.icons,
                            entry,
                            local,
                            busy,
                            self.trusted,
                            &mut event,
                        );
                        tabbar(ui, &mut mgr.browser.tab, data, entry.remote());
                        if loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.weak("Loading extension details…");
                            });
                        } else if let Some(issue) = &mgr.browser.issue {
                            ui.label(issue);
                            if secondary(ui, "Try Again") {
                                event = Some(entry.select());
                            }
                        } else if let Some(data) = data {
                            match mgr.browser.tab {
                                Tab::Details if ui.available_width() >= 675. => {
                                    ui.horizontal_top(|ui| {
                                        let w = (ui.available_width() * 0.265).clamp(195., 264.);
                                        let body = ui.available_width() - w - 28.;
                                        ui.vertical(|ui| {
                                            ui.set_width(body);
                                            summary(ui, entry, data, &mut event);
                                        });
                                        ui.add_space(12.);
                                        ui.vertical(|ui| {
                                            ui.set_width(w);
                                            sidebar(ui, entry, data, &mut event);
                                        });
                                    });
                                }
                                Tab::Details => {
                                    summary(ui, entry, data, &mut event);
                                    ui.separator();
                                    sidebar(ui, entry, data, &mut event);
                                }
                                Tab::Features => feature_list(ui, data, local, &mut event),
                                Tab::Changelog => {
                                    if let Some(log) = &data.changelog {
                                        render_readme(ui, log);
                                    } else {
                                        ui.weak("A changelog is unavailable for this release.");
                                    }
                                }
                                Tab::Dependencies => dependencies(
                                    ui,
                                    entry.id(),
                                    data,
                                    &mgr.packages,
                                    busy,
                                    &mut event,
                                ),
                                Tab::Versions => {
                                    if let Item::Remote(p) = entry {
                                        versions(ui, p, data, local, busy, &mut event);
                                    }
                                }
                            }
                        }
                        ui.add_space(24.);
                    });
            });
        if let Some(action) = event {
            self.extension_action(ui.ctx(), action);
        }
    }
}
