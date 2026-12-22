use crate::style::palette as colors;
use super::*;
use Action::*;
use egui::Frame;
use icons as i;

enum Choice {
    Setting(crate::status_menu::Setting),
    Cmd(Action),
    Configure(Action),
    Browser(String),
    OpenBeside(PathBuf),
    RemoveTab(usize),
    Extension(String),
    File(PathBuf, Option<(usize, usize)>),
    Untitled(usize, Option<(usize, usize)>),
    Row(usize, usize),
    Symbol(usize,bool),
    Task(String, Option<PathBuf>),
    Root(PathBuf),
}
impl App {
    pub(super) fn split_divider(&mut self, ui: &mut Ui, area: Rect) -> f32 {
        let vertical=self.groups_below;
        let size=if vertical{area.height()}else{area.width()}.max(1.);
        let base=if vertical{area.top()}else{area.left()};
        let min=((if vertical{115.}else{185.})/size).min(0.5);
        let boundary=|ratio:f32|(base+size*ratio.clamp(min,1.-min)).round();
        let mid=boundary(self.prefs.split_ratio);
        let hit=if vertical{
            Rect::from_center_size(pos2(area.center().x,mid),vec2(area.width(),8.))
        }else{Rect::from_center_size(pos2(mid,area.center().y),vec2(8.,area.height()))};
        let resp=ui.interact(hit,ui.id().with("editor-divider"),Sense::click_and_drag())
            .on_hover_cursor(if vertical{CursorIcon::ResizeVertical}else{CursorIcon::ResizeHorizontal})
            .on_hover_text("Drag to resize editors. Double-click to reset.");
        if resp.double_clicked(){self.prefs.split_ratio=0.5;}
        else if resp.dragged() && let Some(p)=resp.interact_pointer_pos(){
            self.prefs.split_ratio=(((if vertical{p.y}else{p.x})-base)/size).clamp(min,1.-min);
        }
        let mid=boundary(self.prefs.split_ratio);
        let stroke=if resp.hovered()||resp.dragged(){Stroke::new(2f32,colors().focus)}else{Stroke::new(1f32,colors().line)};
        if vertical{ui.painter().hline(area.x_range(),mid,stroke);}else{ui.painter().vline(mid,area.y_range(),stroke);}
        mid
    }
    pub(super) fn group_tabs(&mut self, ui:&mut Ui, group:Option<bool>){
        let selected=match group{Some(true)=>self.second.unwrap_or(self.active),Some(false)=>self.active,None=>self.current()};
        let focused=group.is_none_or(|right|right==self.focus_right);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::hover());
        let corners = CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        };
        ui.painter().rect_filled(r, corners, colors().tab_inactive);
        let extension_title = self.extension_title();
        let note_title = format!("Release Notes: {}", env!("CARGO_PKG_VERSION"));
        let mut left = r;
        let notebook = !self.welcome && self.notebook_enabled(selected);
        let markdown = !self.welcome && !self.zen && self.multiple.is_none() && self.review.is_none()
            && self.extensions.selected.is_none() && self.markdown_available(selected);
        let side=group.unwrap_or(self.focus_right);
        let showing_markdown=markdown && self.markdown_preview(selected,side);
        let compare=self.review.is_some() && left.width()>408.;
        let git_file = !compare && !markdown && !notebook && !self.welcome
            && self.docs.get(selected).and_then(|d| d.path.as_deref()).and_then(|p|self.project.git_decoration(p)).is_some();
        left.max.x -= if compare { 152. } else if notebook || markdown || git_file { 80. } else { 54. };
        let mut n = None;
        let mut close = None;
        let mut markdown_tab=None;
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(left)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(left.intersect(ui.clip_rect()));
                ui.spacing_mut().interact_size.y = 33.;
                ScrollArea::horizontal()
                    .id_salt("tabs")
                    .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let utility = self.multiple.is_some() || self.review.is_some();
                            let count=self.docs.len()
                                + usize::from(self.page_open)
                                + usize::from(utility)
                                + usize::from(extension_title.is_some());
                            for slot in 0..2*count {
                                let j=slot/2;
                                let companion=self.has_markdown_tab(j,side);
                                let secondary=slot%2==1;
                                if secondary && !companion {continue;}
                                let page = self.page_open && j == self.docs.len();
                                let ext = extension_title.is_some()
                                    && j == self.docs.len()
                                        + usize::from(self.page_open)
                                        + usize::from(utility);
                                let doc = self.docs.get(j);
                                if let Some(right)=group
                                    && (doc.is_some_and(|d|!d.contains_group(right)) || right && doc.is_none()){
                                    continue;
                                }
                                if self.welcome
                                    && self.docs.len() == 1
                                    && doc.is_some_and(|d| {
                                        d.path.is_none() && d.b.is_empty() && !d.dirty()
                                    })
                                {
                                    continue;
                                }
                                if doc.is_some_and(|d| !d.listed && !d.dirty()) {
                                    continue;
                                }
                                let title = doc.map_or(
                                    if ext {
                                        extension_title.as_deref().unwrap_or_default()
                                    } else if page {
                                        if self.notes { &note_title } else { "Welcome" }
                                    } else if let Some(view) = &self.review {
                                        &view.title
                                    } else {
                                        "Search Results"
                                    },
                                    |d| &d.title,
                                );
                                let external = doc.and_then(Doc::file_suffix).map(|suffix|format!("{title}{suffix}"));
                                let title=external.as_deref().unwrap_or(title);
                                let showing_preview=self.markdown_preview(j,side);
                                let preview=if companion{secondary}else{showing_preview};
                                let preview_title=preview.then(||format!("Preview {title}"));
                                let title=preview_title.as_deref().unwrap_or(title);
                                let active = if extension_title.is_some() {
                                    ext
                                } else if page {
                                    self.welcome
                                } else if doc.is_none() {
                                    utility
                                } else {
                                    !self.welcome && !utility && j == selected
                                        && (!companion || showing_preview==secondary)
                                };
                                let dirty = (!companion || !preview) && doc.is_some_and(|d| d.dirty());
                                let git_path=if let Some(doc)=doc{doc.path.as_deref()}
                                    else if !page&&!ext{self.review.as_ref().and_then(diff::Diff::path)}else{None};
                                let status=git_path.and_then(|p|self.project.git_decoration(p)).map(crate::scm::decoration);
                                let w = (ui
                                    .painter()
                                    .layout_no_wrap(
                                        title.to_owned(),
                                        FontId::proportional(13.),
                                        colors().text,
                                    )
                                    .size()
                                    .x
                                    + if status.is_some() {73.} else {59.})
                                    .round().clamp(88., 265.);
                                let (r, resp) =
                                    ui.allocate_exact_size(vec2(w, 33.), Sense::click());
                                let p = ui.painter_at(r);
                                if active {
                                    p.rect_filled(r, corners, colors().bg);
                                    for x in [r.left() - 5., r.right() + 5.] {
                                        let clip = Rect::from_center_size(
                                            pos2(
                                                x + (if x < r.left() { 2.5 } else { -2.5 }),
                                                r.bottom() - 2.5,
                                            ),
                                            vec2(5., 5.),
                                        );
                                        let shoulder = ui.painter_at(clip);
                                        shoulder.rect_filled(clip, 0, colors().bg);
                                        shoulder.circle_filled(
                                            pos2(x, r.bottom() - 5.),
                                            5.,
                                            colors().tab_inactive,
                                        );
                                    }
                                } else if resp.hovered() {
                                    p.rect_filled(r.shrink(2.), 5, colors().active);
                                }
                                let center = r.left_center() + vec2(14., 0.);
                                if preview {
                                    p.text(center,Align2::CENTER_CENTER,"\u{eb2f}",FontId::proportional(16.),colors().text);
                                } else if let Some(d) = doc {
                                    paint_file(
                                        &p,
                                        center,
                                        d.path.as_deref().unwrap_or_else(|| Path::new(&d.title)),
                                        16.,
                                    );
                                } else {
                                    p.text(
                                        center,
                                        Align2::CENTER_CENTER,
                                        if ext {
                                            i::EXTENSIONS
                                        } else if page {
                                            i::VSCODE
                                        } else if self.review.is_some() {
                                            i::DIFF
                                        } else {
                                            i::SEARCH
                                        },
                                        FontId::proportional(16.),
                                        colors().text,
                                    );
                                }
                                let mut label = r;
                                label.max.x -= if status.is_some(){39.}else{25.};
                                if let Some((letter,fg,_))=status{
                                    p.text(r.right_center()-vec2(34.,0.),Align2::CENTER_CENTER,letter,semibold(11.),fg.gamma_multiply(0.82));
                                }
                                p.with_clip_rect(label).text(
                                    r.left_center() + vec2(28., 0.),
                                    Align2::LEFT_CENTER,
                                    title,
                                    FontId::proportional(13.),
                                    status.map(|(_,fg,_)|if active{fg}else{fg.gamma_multiply(0.80)}).unwrap_or_else(||
                                        if active { colors().inactive_selection_fg.unwrap_or(colors().tab_fg) } else { colors().tab_inactive_fg }),
                                );
                                let x = Rect::from_center_size(
                                    r.right_center() - vec2(16., 0.),
                                    vec2(20., 20.),
                                );
                                let hover = resp.hovered()
                                    && ui.input(|s| {
                                        s.pointer.hover_pos().is_some_and(|m| x.contains(m))
                                    });
                                if hover {
                                    p.rect_filled(x, 4, colors().hover);
                                }
                                if dirty && !hover {
                                    p.circle_filled(x.center(), 4., colors().text);
                                } else if resp.hovered() || active {
                                    p.text(
                                        x.center()+vec2(0.,0.5),
                                        Align2::CENTER_CENTER,
                                        i::CLOSE,
                                        FontId::proportional(14.),
                                        if active{colors().inactive_selection_fg.unwrap_or(colors().tab_fg)}else{colors().text},
                                    );
                                }
                                let closing=resp.middle_clicked() || (resp.clicked() && hover);
                                if companion && (closing||resp.clicked()){
                                    markdown_tab=Some((j,preview,closing));
                                } else if closing {
                                    close = Some(j)
                                } else if resp.clicked() && (doc.is_some() || page) {
                                    n = Some(j);
                                }
                                if active && focused && self.focus_tab {
                                    resp.scroll_to_me(None);
                                }
                                if let Some(p) = doc.and_then(|d| d.path.as_ref()) {
                                    resp.on_hover_text(p.display().to_string());
                                }
                            }
                        });
                    });
            },
        );
        if focused{self.focus_tab=false;}
        if let Some((j,preview,closing))=markdown_tab{
            if closing {self.close_markdown_tab(j,side,preview);}
            else {
                if let Some(right)=group {self.focus_group(right);}
                self.markdown_mode(j,if preview{crate::preview::View::Preview}else{crate::preview::View::Source});
                clear_focus(ui.ctx());
            }
        }
        if (n.is_some() || close.is_some()) && let Some(right)=group{self.focus_group(right);}
        if let Some(j) = n {
            if j == self.docs.len() {
                self.action(ui.ctx(), if self.notes { Notes } else { Welcome });
            } else {
                self.activate(j);
            }
            clear_focus(ui.ctx());
        }
        if let Some(j) = close {
            if j < self.docs.len() {
                let page_was_active = self.welcome;
                self.close(j);
                self.welcome = page_was_active;
            } else if j == self.docs.len() && self.page_open {
                self.welcome = false;
                self.page_open = false;
            } else if extension_title.is_some()
                && j == self.docs.len()
                    + usize::from(self.page_open)
                    + usize::from(self.multiple.is_some() || self.review.is_some())
            {
                self.extensions.selected = None;
            } else {
                self.multiple = None;
                self.review = None;
            }
        }
        let mut end = r;
        end.min.x = left.max.x + 1.;
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(end)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                if compare && let Some(view)=&mut self.review{view.tools(ui);}
                if git_file && btn(ui,i::GIT_COMPARE,"Open Changes"){
                    if let Some(right)=group {self.focus_group(right);}
                    self.action(ui.ctx(),GitOpenChanges);
                }
                if markdown {
                    let (icon,tip,action)=if showing_markdown {
                        (i::FILE_CODE,"Show Source",MarkdownSource)
                    } else {
                        ("\u{eb28}","Open Preview to the Side  Ctrl+K V",MarkdownBeside)
                    };
                    if btn(ui, icon, tip) {
                        if let Some(right)=group {self.focus_group(right);}
                        self.action(ui.ctx(), action);
                    }
                }
                if notebook && btn(ui, i::SETTINGS_GEAR, "Notebook Settings") {
                    self.action(ui.ctx(), Settings);
                }
                if btn(ui, i::SPLIT_HORIZONTAL, "Toggle Split Editor  Ctrl+\\") {
                    self.action(ui.ctx(), Split)
                }
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                ui.menu_button(RichText::new(i::ELLIPSIS).size(16.), |ui| {
                    ui.set_min_width(220.);
                    if let Some(a) = panels::toolbar(
                        ui,
                        &[
                            New,
                            Save,
                            SaveAs,
                            Review,
                            SplitRight,
                            SplitDown,
                            JoinGroups,
                            FileHistory,
                            Format,
                            StartTools,
                            Close,
                        ],
                    ) {
                        self.action(ui.ctx(), a);
                    }
                });
            },
        );
    }
    pub(super) fn editor_view(&mut self, ui: &mut Ui, ix: usize, active:bool) {
        if self.notebook_view(ui,ix,active){return;}
        if self.preview_view(ui,ix,active){return;}
        if self.binary_view(ui,ix,active){return;}
        if !self.zen {
            self.breadcrumbs(ui,ix,active);
        }
        if active && self.find.visible {self.find_widget(ui);}
        let linked=if active {None} else {self.linked_highlights(ix,ui.ctx())};
        let ghost=if active {self.inline_ghost(ui.ctx())} else {None};
        let comments=self.comment_gutter(ix);
        let d = &mut self.docs[ix];
        let diagnostics = d
            .path
            .as_ref()
            .and_then(|p| self.language.diags.get(p))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let merged;
        let diagnostics = if let Some(extra) = d
            .path
            .as_ref()
            .and_then(|p| self.extensions.diags.get(p))
            .filter(|ds| !ds.is_empty())
        {
            merged = diagnostics
                .iter()
                .chain(extra.iter())
                .cloned()
                .collect::<Vec<_>>();
            merged.as_slice()
        } else {
            diagnostics
        };
        let rules=self.prefs.languages.rules(d);
        let opt = editor::Options {
            comments,
            debug:d.path.as_deref().map(|path|self.debug.gutter(path)).unwrap_or_default(),
            size: self.prefs.size,
            motion: self.prefs.motion,
            numbers: rules.and_then(|m|m.line_numbers).unwrap_or(self.prefs.numbers),
            relative: self.prefs.relative,
            inline_diagnostics: self.prefs.inline_diagnostics,
            minimap: rules.and_then(|m|m.minimap).unwrap_or(self.prefs.minimap),
            overlay:active && self.provider.modal(),
            peek_preview:None,
            peek_height:self.provider.peek_height(ix,ui.available_height(),(self.prefs.size*1.38).round()),
            active: active && self.palette.is_none() && !self.provider.modal() && !self.debug.modal() && !self.agents.modal() && !self.workbench.open && !self.themes.is_open() && !self.extensions.modal() && !ui.ctx().wants_keyboard_input() && !Popup::is_any_open(ui.ctx()),
            block: self.prefs.vim && self.vim.label() != "INSERT",
            matches: if active && self.find.visible {
                &self.find.results
            } else if active && self.sidebar && self.side == Side::Search && !self.zen {
                self.search_view.matches(&self.project,&self.search,d)
            } else {
                &[]
            },
            diagnostics,
        };
        d.view.sticky=rules.and_then(|m|m.sticky_scroll).unwrap_or(self.prefs.sticky_scroll);
        d.view.highlights.configure(self.prefs.occurrences_highlight,self.prefs.selection_highlight,self.prefs.occurrences_delay);
        d.view.highlights.linked_view=linked;
        d.view.annotations.configure(self.prefs.annotations);
        d.view.annotations.ghost=ghost;
        let response = editor::show(ui, d, opt);
        let annotation=d.view.annotations.click.take();
        let comment=d.view.comments.click.take();
        if let Some(row)=d.view.breakpoint.take()
            && let Some(path)=d.path.clone(){
            self.debug_toggle_breakpoint(ui.ctx(),&path,row);
        }
        if let Some(target)=annotation {self.annotation_click(ui.ctx(),ix,target);}
        if response.clicked() || response.drag_started() || response.secondary_clicked() {
            if !active {
                self.activate(ix);
            }
            self.suggest = Default::default();
        }
        if let Some((first,last))=comment {
            self.comment_gutter_click(ui.ctx(),ix,first,last);
        }
        response.context_menu(|ui| {
            ui.spacing_mut().item_spacing = vec2(5., 3.);
            ui.set_min_width(215.);
            if let Some(a) = super::panels::toolbar(
                ui,
                &[
                    Definition,
                    TypeDefinition,
                    Implementations,
                    References,
                    Hover,
                    Rename,
                    QuickFix,
                    Format,
                    FormatSelection,
                    Symbol,
                    SelectAll,
                    NextMatch,
                    AllMatches,
                    Cut,
                    Copy,
                    Paste,
                    Find,
                    Blame,
                    FileHistory,
                    Palette,
                ],
            ) {
                self.action(ui.ctx(), a);
            }
        });
    }
}

fn location(query: &str) -> Option<(usize, usize)> {
    let mut parts = query.trim_start_matches(':').split(':');
    let r = parts
        .next()?
        .trim()
        .parse::<usize>()
        .ok()?
        .saturating_sub(1);
    let col = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .saturating_sub(1);
    Some((r, col))
}
// Accept source locations copied from a stack trace without splitting Windows
// drive prefixes or non-numeric colon suffixes in Unix file names.
pub(super) fn file_location(q: &str) -> (&str, Option<(usize, usize)>) {
    fn number(s: &str) -> Option<(&str, usize)> {
        let (prefix, tail) = s.rsplit_once(':')?;
        if prefix.is_empty() || tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((prefix, tail.parse::<usize>().ok()?.saturating_sub(1)))
    }
    let Some((head, last)) = number(q) else {
        return (q, None);
    };
    if let Some((file, row)) = number(head) {
        (file, Some((row, last)))
    } else {
        (head, Some((last, 0)))
    }
}
fn choices(app: &mut App, pal: &PaletteState) -> Vec<(String, String, Choice)> {
    let raw = pal.query.trim();
    let (mode, q) = if pal.mode == Quick {
        if let Some(q) = raw.strip_prefix('>') {
            (Palette, q.trim_start())
        } else if let Some(q) = raw.strip_prefix('@') {
            (Symbol, q)
        } else if let Some(q) = raw.strip_prefix(':') {
            (Line, q)
        } else {
            (Quick, raw)
        }
    } else {
        (pal.mode, raw)
    };
    let mut results = vec![];
    match mode {
        ChangeLanguage|ChangeEncoding|ChangeEol|ChangeIndent=>{
            results.extend(crate::status_menu::choices(app,mode,q,&pal.status).into_iter().map(|(label,hint,value)|(label,hint,Choice::Setting(value))));
        }
        Palette | Shortcuts => {
            let mut list: Vec<_> = Action::ALL
                .iter()
                .copied()
                .filter_map(|a| {
                    let title = a.info().0;
                    let shortcut=app.prefs.keymap.label(a);
                    let score = if q.is_empty() {0} else if mode==Shortcuts {
                        project::fuzzy_score(q,title).or_else(|| project::fuzzy_score(q,shortcut))?
                    } else { project::fuzzy_score(q, title)? };
                    Some((
                        std::cmp::Reverse(score),
                        (title.to_owned(), shortcut.to_owned(), Choice::Cmd(a)),
                    ))
                })
                .collect();
            if mode != Shortcuts { for (id, title) in app.extensions.commands() {
                if let Some(score) = if q.is_empty() {
                    Some(0)
                } else {
                    project::fuzzy_score(q, &title)
                } {
                    list.push((
                        std::cmp::Reverse(score),
                        (title, "Extension".to_owned(), Choice::Extension(id)),
                    ));
                }
            }
            }
            list.sort_by_cached_key(|(score, (label,_,_))| (*score,label.to_ascii_lowercase()));
            results.extend(list.into_iter().map(|(_, entry)| entry));
        }
        Quick => {
            if let Some(link)=quick_open::pasted(q) {
                match link {
                    quick_open::Link::Browser(url) => return vec![("Open in Browser".into(),url.clone(),Choice::Browser(url))],
                    quick_open::Link::File(file,at) => return vec![(name(&file),file.display().to_string(),Choice::File(file,at))],
                }
            }
            let (query, at) = file_location(q);
            let exact = (!query.is_empty() && query.contains(['/', '\\']))
                .then(||app.project.resolve(Path::new(query))).flatten().filter(|p|p.is_file());
            let relative=if Path::new(query).is_absolute(){app.project.relative_path(Path::new(query))}else{PathBuf::from(query)};
            let query=relative.to_str().unwrap_or(query);
            let mut seen = HashSet::new();
            let mut files = vec![];
            let include = |files: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: &Path| {
                if files.len() < 80 && !seen.contains(path) {
                    seen.insert(path.to_owned());
                    files.push(path.to_owned());
                }
            };
            // In an empty picker show the open editors and the user's history.
            // Matching files elsewhere in the workspace appear when they type.
            if query.is_empty() {
                if let Some(path)=&app.doc().path {include(&mut files,&mut seen,path);}
                for (p, _, _) in app.history.iter().rev() {
                    if app.doc().path.as_ref() != Some(p) {
                        include(&mut files, &mut seen, p);
                    }
                }
            } else {
                if let Some(path)=exact.as_deref(){include(&mut files,&mut seen,path);}
                if app.has_folder {
                    for p in app.project.pick(query, 80) {
                        include(&mut files, &mut seen, &p);
                    }
                }
            }
            for (ix, d) in app
                .docs
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, d)| d.listed || d.dirty())
            {
                if !query.is_empty() && project::fuzzy_score(query, &d.title).is_none() {
                    continue;
                }
                if let Some(path) = &d.path {
                    include(&mut files, &mut seen, path);
                } else if results.len() < 80 {
                    results.push((d.title.clone(), "Unsaved".into(), Choice::Untitled(ix, at)));
                }
            }
            let open_count = files.len();
            if app.has_folder && query.is_empty() && files.is_empty() && results.is_empty() {
                for p in app.project.pick("", 80) {
                    include(&mut files, &mut seen, &p);
                }
            }
            let unsaved = results.len();
            for path in files {
                let folder = app.project.relative_path(&path)
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let label = if let Some((line, col)) = at {
                    format!("{}:{}:{}", name(&path), line + 1, col + 1)
                } else {
                    name(&path)
                };
                results.push((label, folder, Choice::File(path, at)));
            }
            if query.is_empty() {
                results[..open_count + unsaved].rotate_left(unsaved);
            }
            results.truncate(80);
        }
        Symbol => {
            app.update_outline();
            for ix in outline::matches(&app.outline,q){
                let item=&app.outline[ix];
                let container=item.parent.map(|p|app.outline[p].label.clone()).unwrap_or_default();
                results.push((item.label.clone(),container,Choice::Symbol(ix,false)));
            }
        }
        Line => {
            if let Some((r, c)) = location(q) {
                results.push((
                    format!("Go to line {}, column {}", r + 1, c + 1),
                    format!("{} lines", app.doc().b.lines()),
                    Choice::Row(r, c),
                ))
            }
        }
        Recent => {
            for p in &app.prefs.recent {
                if q.is_empty() || project::fuzzy_score(q, &p.display().to_string()).is_some() {
                    results.push((name(p), p.display().to_string(), Choice::Root(p.clone())))
                }
            }
        }
        Task => {
            for task in app
                .tasks
                .iter()
                .filter(|t| q.is_empty() || project::fuzzy_score(q, &t.label).is_some())
                .take(100)
            {
                results.push((
                    task.label.clone(),
                    task.detail.clone(),
                    Choice::Task(task.command.clone(), Some(task.cwd.clone())),
                ));
            }
            if !q.is_empty() {
                results.push((
                    q.to_owned(),
                    "Run in a new terminal".into(),
                    Choice::Task(q.to_owned(), None),
                ))
            } else if !app.task.is_empty() {
                results.push((
                    app.task.clone(),
                    "Last task".into(),
                    Choice::Task(app.task.clone(), app.task_root.clone()),
                ))
            }
        }
        _ => {}
    }
    results
}

impl App {
    pub fn palette_ui(&mut self, ctx: &Context) {
        let Some(mut palette) = self.palette.take() else {
            return;
        };
        let screen = ctx.content_rect();
        let width = (screen.width()-38.).clamp(160.,588.);
        let first = palette.focus;
        let mut chosen = None;
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let subtitle=palette.status.hint();
        let hint = match palette.mode {
            ChangeLanguage => &subtitle,
            ChangeEncoding => "Select File Encoding",
            ChangeEol => "Select End of Line Sequence",
            ChangeIndent if self.provider.indent_mode.is_some() => "Select Tab Size for the Current File",
            ChangeIndent => "Select Action",
            Palette => "",
            Shortcuts => "Search Keyboard Shortcuts",
            Symbol => "",
            Line => "Line number, optionally followed by :column",
            Task => "Select a task or type a shell command",
            Recent => "Open a recent project in a new window",
            _ => "Search files by name (append : to go to line or @ to go to symbol), or paste a link",
        };
        let res = Area::new(Id::new("omni"))
            .order(Order::Foreground)
            .fixed_pos(pos2(((screen.width()-width-14.)*0.5).round()+1.,6.))
            .show(ctx, |ui| {
                Frame::popup(ui.style())
                    .inner_margin(Margin{left:6,right:6,top:6,bottom:0})
                    .shadow(epaint::Shadow{offset:[0,5],blur:11,spread:0,color:Color32::from_black_alpha(95)})
                    .stroke(Stroke::new(1f32,colors().rule))
                    .corner_radius(8)
                    .fill(colors().quick_bg)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let (field,_)=ui.allocate_exact_size(vec2(width,27.),Sense::hover());
                        ui.painter().rect(field,4,colors().input_bg,Stroke::new(1f32,colors().focus),StrokeKind::Inside);
                        let prefix=match palette.mode {Palette=>">",Line=>":",Symbol=>"@",_=>""};
                        let mark=ui.painter().text(field.left_center()+vec2(7.,0.),Align2::LEFT_CENTER,prefix,FontId::proportional(13.),colors().quick_fg);
                        let input_rect=Rect::from_min_max(pos2(mark.right().ceil().max(field.left()+7.),field.top()),field.right_bottom()-vec2(5.,0.));
                        let input=ui.put(input_rect,TextEdit::singleline(&mut palette.query)
                            .id_salt("palette-query")
                            .font(FontId::proportional(13.))
                            .text_color(colors().quick_fg)
                            .hint_text(RichText::new(hint).color(colors().dim.gamma_multiply(0.58)))
                            .margin(Margin::ZERO).frame(false)
                            .vertical_align(Align::Center)
                            .desired_width(input_rect.width()));
                        if palette.focus {
                            input.request_focus();
                            palette.focus = false;
                        }
                        if input.changed() {
                            palette.index = 0;
                            palette.navigation.manual = false;
                        }
                        let symbol_query=match palette.mode {
                            Quick=>palette.query.trim_start().strip_prefix('@'),
                            Symbol=>Some(palette.query.as_str()),
                            _=>None,
                        };
                        if symbol_query.is_some(){
                            self.update_breadcrumbs(ctx,self.current());
                        }
                        let list = choices(self, &palette);
                        let len = list.len();
                        let mut move_to = input.changed() || first;
                        let with_provider = symbol_query.is_some() && self.doc().navigation.current_symbols(self.doc().b.revision).is_some();
                        let mut sections=std::collections::BTreeMap::new();
                        if let Some(q)=symbol_query {
                            if !palette.navigation.manual && q.trim().is_empty() &&
                               (move_to || palette.navigation.provider!=with_provider){
                                let b=&self.doc().b;
                                palette.index=outline::enclosing(&self.outline,b.row_col(b.primary().head)).unwrap_or_default();
                                move_to=true;
                            }
                            if q.starts_with(':'){
                                let mut first=0;
                                let mut last="";
                                for (n,(_,_,choice)) in list.iter().enumerate(){
                                    if let Choice::Symbol(ix,_)=choice{
                                        let current=outline::group(self.outline[*ix].kind);
                                        if current!=last{
                                            if !last.is_empty(){sections.insert(first,format!("{last} ({})",n-first));}
                                            last=current;
                                            first=n;
                                        }
                                    }
                                }
                                if !last.is_empty(){sections.insert(first,format!("{last} ({})",len-first));}
                            }else{
                                sections.insert(0,format!("symbols ({len})"));
                            }
                        }
                        if let Some(first)=list.iter().position(|(_,_,choice)|matches!(choice,Choice::Setting(value) if value.is_mode())){
                            sections.insert(first,"languages (identifier)".into());
                        }
                        palette.navigation.provider=with_provider;
                        ui.add_space(6.);
                        if list.is_empty() {
                            palette.navigation.preview(self,None);
                            ui.label(
                                RichText::new(match palette.mode {
                                    Task => "Enter runs the command in the integrated terminal",
                                    Line => "Type a line number",
                                    Quick if self.project.indexing => "Indexing files…",
                                    _ => "No matching results",
                                })
                                .color(colors().dim),
                            );
                            return;
                        }
                        palette.index = palette.index.min(len - 1);
                        let height=(screen.height()*0.406).clamp(44.,606.).round().min(len as f32 * 22.);
                        ui.visuals_mut().clip_rect_margin=0.;
                        let page=((height/22.).floor() as usize).saturating_sub(1).max(1);
                        let pressed=ctx.input(|i|[Key::ArrowDown,Key::ArrowUp,Key::PageDown,Key::PageUp].iter().any(|k|i.key_pressed(*k)));
                        if pressed{palette.navigation.manual=true;}
                        if ctx.input(|i|i.key_pressed(Key::PageDown)){
                            palette.index=(palette.index+page).min(len-1);
                            move_to=true;
                        }
                        if ctx.input(|i|i.key_pressed(Key::PageUp)){
                            palette.index=palette.index.saturating_sub(page);
                            move_to=true;
                        }
                        if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
                            palette.index = (palette.index + 1) % len;
                            move_to = true;
                        }
                        if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
                            palette.index = (palette.index + len - 1) % len;
                            move_to = true;
                        }
                        let point=match list[palette.index].2{
                            Choice::Symbol(ix,_)=>Some((self.outline[ix].line,self.outline[ix].column)),
                            Choice::Row(line,column)=>Some((line,column)),_=>None,
                        };
                        palette.navigation.preview(self,point);
                        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
                        let beside=enter && ctx.input(|i|i.modifiers.command || i.events.iter().any(|e|matches!(e,Event::Key{key:Key::Enter,modifiers,pressed:true,..} if modifiers.command)));
                        if !enter && !close {
                            input.request_focus();
                        }
                        let id=ui.make_persistent_id(Id::new("picklist"));
                        let mut scroll=ScrollArea::vertical().min_scrolled_height(height).max_height(height).id_salt("picklist");
                        if move_to || enter {
                            let old=if first || input.changed(){0.}else{
                                scroll_area::State::load(ctx,id).map_or(0.,|s|s.offset.y)
                            };
                            let target=palette.index as f32 *22.;
                            scroll=scroll.vertical_scroll_offset(old.clamp((target+22.-height).max(0.),target));
                        }
                        let rows=scroll.scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden).show_rows(ui,22.,len,|ui,range| {
                                for (n, (label, detail, choice)) in list.into_iter().enumerate().skip(range.start).take(range.len()) {
                                    let (r, resp) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 22.),
                                        Sense::click(),
                                    );
                                    let p = ui.painter_at(r);
                                    let active = palette.index == n;
                                    if active || resp.hovered() {
                                        p.rect_filled(r, 4, if active { colors().quick_selected } else { colors().hover });
                                    }
                                    let mut x=r.left()+9.;
                                    let mut end=r.right()-5.;
                                    let fg=if active {colors().quick_selected_fg}else{colors().quick_fg};
                                    let dim=if active {fg.gamma_multiply(0.90)}else{colors().dim};
                                    let selected=active || resp.hovered();
                                    if let Some(section)=sections.get(&n){
                                        if n>0{
                                            p.hline(r.x_range().shrink(2.),r.top(),Stroke::new(1f32,colors().rule));
                                        }
                                        end=p.text(pos2(end-1.,r.center().y),Align2::RIGHT_CENTER,section,FontId::proportional(11.),dim).left()-6.;
                                    }
                                    let mut tool_choice=None;
                                    let mut button=|glyph:&str,label:&str| {
                                        let rect=Rect::from_center_size(pos2(end-9.,r.center().y),vec2(21.,21.));
                                        let hit=ui.interact(rect,resp.id.with(label),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                                        let (hover,press)=button_motion(ui,&hit);
                                        if hover>0.{p.rect_filled(rect.shrink(1.+press),4,fg.gamma_multiply(hover*0.16));}
                                        p.text(rect.center(),Align2::CENTER_CENTER,glyph,FontId::proportional(16.),fg);
                                        end-=24.;
                                        hit.on_hover_text(label).clicked()
                                    };
                                    match &choice{
                                        Choice::Browser(_)=>{
                                            p.text(pos2(x+8.,r.center().y),Align2::CENTER_CENTER,i::LINK_EXTERNAL,FontId::proportional(16.),fg);
                                            x+=22.;
                                        }
                                        Choice::File(path,_)=>{
                                            paint_file(&p,pos2(x+8.,r.center().y),path,16.);
                                            x+=22.;
                                            if selected{
                                                if let Some(ix)=self.docs.iter().position(|doc|doc.path.as_ref()==Some(path)) && button(i::CLOSE,"Close Editor"){tool_choice=Some(Choice::RemoveTab(ix));}
                                                if button(i::SPLIT_HORIZONTAL,"Open to the Side") || active && beside{
                                                    tool_choice=Some(Choice::OpenBeside(path.clone()));
                                                }
                                            }
                                            if n==0 && palette.query.is_empty(){
                                                end=p.text(pos2(end-2.,r.center().y),Align2::RIGHT_CENTER,"recently opened",FontId::proportional(11.),dim).left()-6.;
                                            }
                                        },
                                        Choice::Symbol(ix,_)=>{
                                            let (glyph,tint)=breadcrumbs::glyph(self.outline[*ix].kind);
                                            p.text(pos2(x+8.,r.center().y),Align2::CENTER_CENTER,glyph,FontId::proportional(16.),if active{fg}else{tint});
                                            x+=19.;
                                            if selected && (button(i::SPLIT_HORIZONTAL,"Open to the Side") || active && beside){
                                                tool_choice=Some(Choice::Symbol(*ix,true));
                                            }
                                        },
                                        Choice::Cmd(action)=>{
                                            if selected && button(i::GEAR,"Configure Keybinding"){tool_choice=Some(Choice::Configure(*action));}
                                            end=key_capture::paint(&p,pos2(end-1.,r.center().y),&detail,active)-8.;
                                        },
                                        Choice::Setting(value)=>{
                                            if let Some(id)=value.language_id(){
                                                material::paint_language(&p,pos2(x+8.,r.center().y),id,16.);
                                                x+=22.;
                                            }
                                        },
                                        _=>{},
                                    }
                                    let title=p.with_clip_rect(Rect::from_min_max(pos2(x,r.top()),pos2(end.max(x),r.bottom()))).text(
                                        pos2(x,r.center().y-1.),Align2::LEFT_CENTER,&label,FontId::proportional(13.),fg);
                                    if !matches!(&choice,Choice::Cmd(_)) && title.right()+10.<end {
                                        p.with_clip_rect(Rect::from_min_max(pos2(title.right()+5.,r.top()),pos2(end,r.bottom()))).text(
                                            pos2(title.right()+6.,r.center().y),Align2::LEFT_CENTER,detail,FontId::proportional(12.),dim);
                                    }
                                    if let Some(tool)=tool_choice{
                                        chosen=Some(tool)
                                    }else if resp.clicked() || (active && enter) {
                                        chosen=Some(choice);
                                    }
                                    resp.on_hover_cursor(CursorIcon::PointingHand);
                                }
                            });
                        if rows.content_size.y<=rows.inner_rect.height(){ui.add_space(7.);}
                        quick_open::scroll_thumb(ui,rows);
                    });
            });
        close |= !first && res.response.clicked_elsewhere();
        if close || chosen.is_some(){
            palette.navigation.preview(self,None);
        }
        if let Some(choice) = chosen {
            clear_focus(ctx);
            match choice {
                Choice::Setting(setting)=>self.apply_status(ctx,setting),
                Choice::Cmd(a) if palette.mode==Shortcuts=>self.record_shortcut(ctx,a),
                Choice::Configure(a)=>self.record_shortcut(ctx,a),
                Choice::Browser(url)=>ctx.open_url(OpenUrl::new_tab(url)),
                Choice::OpenBeside(path)=>self.open_file_beside(path),
                Choice::RemoveTab(ix)=>{if ix<self.docs.len(){self.close(ix);}},
                Choice::Cmd(a) => self.action(ctx, a),
                Choice::Extension(id) => self.run_extension_command(ctx, &id),
                Choice::File(p, at) => {
                    if at.is_some() && self.doc().path.as_ref() == Some(&p) {
                        self.remember();
                    }
                    self.open(p.clone());
                    if self.doc().path.as_ref() == Some(&p)
                        && let Some((row, col)) = at
                    {
                        self.doc_mut().go(row, col);
                    }
                }
                Choice::Untitled(ix, at) => {
                    self.activate(ix);
                    if let Some((row, col)) = at {
                        self.doc_mut().go(row, col);
                    }
                }
                Choice::Root(p) => self.open_folder(p),
                Choice::Symbol(ix,beside) => {
                    let item=&self.outline[ix];
                    let (r,c)=(item.line,item.column);
                    self.multiple=None;
                    self.welcome=false;
                    self.review=None;
                    self.remember();
                    if beside{self.duplicate_group(false);}
                    self.doc_mut().go(r,c);
                }
                Choice::Row(r, c) => {
                    self.multiple = None;
                    self.welcome = false;
                    self.review = None;
                    self.remember();
                    self.doc_mut().go(r, c);
                }
                Choice::Task(cmd, cwd) => self.run_at(cmd, cwd),
            }
        } else if !close {
            self.palette = Some(palette)
        } else {
            clear_focus(ctx)
        }
    }
}

#[cfg(test)]
mod quick_open_tests {
    use super::*;
    #[test]
    fn path_colons_and_source_coordinates() {
        for (q, expected, location) in [
            (r"C:\app\main.rs:32:5", r"C:\app\main.rs", Some((31, 4))),
            (r"C:\app\main.rs", r"C:\app\main.rs", None),
            ("nested/foo.rs:18", "nested/foo.rs", Some((17, 0))),
            ("a:b.txt", "a:b.txt", None),
            ("x:0:0", "x", Some((0, 0))),
            ("a:8:test", "a:8:test", None),
        ] {
            assert_eq!(file_location(q), (expected, location));
        }
    }
}
