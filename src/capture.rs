//! Opt-in visual regression tests. Only the bundled sample is read.
//! Capture the real GL framebuffer, without opening user projects or extensions.
use super::*;

const SCENES: &[(&str, &str)] = &[
    ("Aurora", "Dark 2026"),
    ("Aurora-Light", "Light 2026"),
    ("Aurora-Dracula", "Dracula Theme"),
    ("Aurora-Mocha", "Catppuccin Mocha"),
    ("Aurora-Nord", "Nord"),
    ("Aurora-Tokyo", "Tokyo Night Storm"),
    ("Aurora-OneDark", "One Dark Pro"),
    ("Aurora-GitHub", "GitHub Dark Default"),
    ("Aurora-Solarized", "Solarized Light"),
    ("Aurora-Palette", "Dark 2026"),
    ("Aurora-Quick", "Dark 2026"),
    ("Aurora-Language", "Dark 2026"),
    ("Aurora-Breadcrumbs", "Dark 2026"),
    ("Aurora-Find", "Dark 2026"),
    ("Aurora-Search", "Dark 2026"),
    ("Aurora-Changes", "Dark 2026"),
    ("Aurora-Git", "Dark 2026"),
    ("Aurora-Git-Diff", "Dark 2026"),
    ("Aurora-IntelliSense", "Dark 2026"),
    ("Aurora-Terminal", "Dark 2026"),
    ("Aurora-Testing", "Dark 2026"),
    ("Aurora-Signature", "Dark 2026"),
    ("Aurora-Hover", "Dark 2026"),
    ("Aurora-Rename", "Dark 2026"),
    ("Aurora-References", "Dark 2026"),
    ("Aurora-QuickFix", "Dark 2026"),
    ("Aurora-Symbols", "Dark 2026"),
    ("Aurora-InlayHints", "Dark 2026"),
    ("Aurora-Marketplace", "Dark 2026"),
    ("Aurora-ExtensionDetails", "Dark 2026"),
    ("Aurora-ExtensionFeatures", "Dark 2026"),
    ("Aurora-Agents", "Dark 2026"),
    ("Aurora-MCP", "Dark 2026"),
    ("Aurora-Skills", "Dark 2026"),
    ("Aurora-Chat", "Dark 2026"),
    ("Aurora-Themes", "Dark 2026"),
    ("Aurora-Problems","Dark 2026"),
    ("Aurora-Ports","Dark 2026"),
    ("Aurora-Output","Dark 2026"),
    ("Aurora-Comments","Dark 2026"),
    ("Aurora-CommentThread","Dark 2026"),
    ("Aurora-Notes", "Dark 2026"),
    ("Aurora-Notebook", "Dark 2026"),
    ("Aurora-Hex", "Dark 2026"),
    ("Aurora-Binary", "Dark 2026"),
    ("Aurora-ZIP", "Dark 2026"),
    ("Aurora-Image", "Dark 2026"),
    ("Aurora-Markdown", "Dark 2026"),
    ("Aurora-Markdown-Side", "Dark 2026"),
];

struct Suite {
    app: App,
    output: PathBuf,
    index: usize,
    frames: u32,
    started: Instant,
    pending: bool,
}
impl Suite {
    fn setup(&mut self, ctx: &Context, (name, theme): (&str, &str)) {
        let app = &mut self.app;
        app.prefs.color_theme = theme.into();
        app.side = Side::Explorer;
        app.sidebar = true;
        app.terminal_open=false;
        app.terminal=Default::default();
        app.testing=Default::default();
        app.panel=Default::default();
        app.right_bar=false;app.agents=Default::default();
        app.extensions=Default::default();
        app.find.visible = false;
        app.palette = None;
        app.status = None;
        app.suggest = Default::default();
        app.review = None;
        app.provider = Default::default();
        app.language.dismiss_hints();
        app.language.hover = None;
        app.prefs.annotations=Default::default();
        app.doc_mut().view.annotations=Default::default();
        app.themes = Default::default();
        if app.doc().dirty() {
            let path=app.doc().path.clone().unwrap();
            *app.doc_mut()=Doc::open(&path).unwrap();
            app.reset_tools();
        }
        app.sync_theme(ctx);
        clear_focus(ctx);
        Popup::close_all(ctx);
        app.doc_mut().go(9, 23);
        match name {
            "Aurora-Palette" => app.action(ctx, Action::Palette),
            "Aurora-Quick" => app.action(ctx, Action::Quick),
            "Aurora-Language" => app.action(ctx, Action::ChangeLanguage),
            "Aurora-Breadcrumbs" => app.action(ctx, Action::FocusBreadcrumbs),
            "Aurora-Find" => app.action(ctx, Action::Find),
            "Aurora-Search" => {
                app.action(ctx, Action::Search);
                app.search.text = "point".into();
                app.run_search();
            }
            "Aurora-Changes" => {
                let b=&mut app.doc_mut().b;
                let start=b.rope.line_to_char(2);
                let end=b.rope.line_to_char(3);
                b.replace_range(start, end, "const duration = 240;\nconst maxFrames = 120;\n");
                let p=b.rope.line_to_char(7);
                b.replace_range(p,p,"    const tClamped = Math.min(1, Math.max(0, t));\n");
                let a=b.rope.line_to_char(8);
                let z=b.rope.line_to_char(9);
                b.replace_range(a,z,"    const progress = 1 - (1 - tClamped) ** 3;\n");
                app.action(ctx, Action::Review);
            }
            "Aurora-Git" | "Aurora-Git-Diff" => {
                app.project.allow_git=true;
                app.side(Side::Git);
            }
            "Aurora-Testing" => app.prepare_testing_capture(ctx),
            "Aurora-Notebook" => app.prepare_notebook_capture(ctx),
            "Aurora-Hex" | "Aurora-Binary" | "Aurora-ZIP" => app.prepare_binary_capture(ctx,name),
            "Aurora-Image" | "Aurora-Markdown" | "Aurora-Markdown-Side" =>app.prepare_media_capture(ctx,name),
            "Aurora-Terminal" => {
                app.terminal.prepare_capture(ctx,&app.project.root);
                app.action(ctx,Action::Terminal);
            }
            "Aurora-InlayHints" => {
                app.start_tools(ctx);
                app.action(ctx, Action::ToggleTypeHints);
                app.action(ctx, Action::ToggleReferenceLenses);
            }
            "Aurora-IntelliSense" => {
                let b=&mut app.doc_mut().b;
                let row=b.text().lines().position(|s|s.contains("this.frames.push")).unwrap();
                b.set_cursor(b.rope.line_to_char(row)+"            this.frames.".len(),false);
                app.start_tools(ctx);
                app.action(ctx, Action::Suggest);
            }
            "Aurora-Signature" | "Aurora-Hover" | "Aurora-Rename" | "Aurora-References" |
            "Aurora-QuickFix" | "Aurora-Symbols" => {
                let b=&mut app.doc_mut().b;
                let start=b.text().find("interpolate(start").unwrap();
                b.set_cursor(b.rope.byte_to_char(start) + if name=="Aurora-Signature" {12} else {4},false);
                app.start_tools(ctx);
            }
            "Aurora-Marketplace" => {
                app.action(ctx,Action::Extensions);
                app.extensions.query=String::new();
                app.extensions.search_market(ctx,false);
            }
            "Aurora-ExtensionDetails" | "Aurora-ExtensionFeatures" => {
                app.action(ctx,Action::Extensions);
                app.extensions.query="error lens".into();
                app.extensions.search_market(ctx,false);
            }
            "Aurora-Agents"=>app.action(ctx,Action::AgentRegistry),
            "Aurora-MCP"=>app.action(ctx,Action::McpRegistry),
            "Aurora-Skills"=>app.action(ctx,Action::SkillRegistry),
            "Aurora-Chat"=>app.open_chat(false),
            "Aurora-Themes" => app.open_theme_picker(ctx),
            "Aurora-Problems"=>app.action(ctx,Action::Problems),
            "Aurora-Ports"=>app.action(ctx,Action::Ports),
            "Aurora-Output"=>app.action(ctx,Action::OutputPanel),
            "Aurora-Comments" | "Aurora-CommentThread"=>app.prepare_comments_capture(name=="Aurora-CommentThread"),
            "Aurora-Notes" => {
                app.themes = Default::default();
                app.action(ctx, Action::Notes);
            }
            _ => {}
        }
        self.started = Instant::now();
        self.pending = false;
    }
}
impl eframe::App for Suite {
    fn raw_input_hook(&mut self, _: &Context, input: &mut RawInput) {
        input.events.retain(|e| matches!(e, Event::Screenshot{..}));
        input.focused = true;
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if ctx.input(|i|i.viewport().close_requested()) {
            return;
        }
        if ctx.current_pass_index()==0 {
            if let Some(image) = ctx.input(|i| i.events.iter().find_map(|e|match e {
                Event::Screenshot{image,..}=>Some(image.clone()),
                _=>None,
            })) {
                let name = SCENES[self.index].0;
                let path = self.output.join(format!("{name}.png"));
                let rgb: Vec<u8> = image.pixels.iter().flat_map(|p| [p.r(),p.g(),p.b()]).collect();
                image::save_buffer(path,&rgb,image.width() as u32,image.height() as u32,image::ColorType::Rgb8)
                    .expect("write screenshot");
                self.index+=1;
                self.frames=0;
            }
            let names=std::env::var("OXIDE_VISUAL_SCENES").ok();
            let live=std::env::var_os("OXIDE_VISUAL_LIVE").is_some();
            while SCENES.get(self.index).is_some_and(|s|{
                if matches!(s.0,"Aurora-Git" | "Aurora-Git-Diff") && (!live || std::env::var_os("OXIDE_GIT_CAPTURE").is_none()){return true;}
                if matches!(s.0,"Aurora-Comments" | "Aurora-CommentThread")
                    && (!live || std::env::var_os("OXIDE_COMMENT_CAPTURE").is_none()){return true;}
                let needs_live=matches!(s.0,"Aurora-InlayHints" | "Aurora-Testing" | "Aurora-Notebook" | "Aurora-Terminal" | "Aurora-IntelliSense" |
                    "Aurora-Hex" | "Aurora-Binary" | "Aurora-ZIP" |
                    "Aurora-Image" | "Aurora-Markdown" | "Aurora-Markdown-Side" |
                    "Aurora-Signature" | "Aurora-Hover" | "Aurora-Rename" | "Aurora-References" |
                    "Aurora-QuickFix" | "Aurora-Symbols" | "Aurora-Marketplace" | "Aurora-ExtensionDetails" |
                    "Aurora-ExtensionFeatures" | "Aurora-Agents" | "Aurora-MCP" | "Aurora-Skills");
                (needs_live && !live) || names.as_ref().is_some_and(|names|!names.split(',').any(|name|name.trim()==s.0))
            }){
                self.index+=1;
            }
            let Some(&scene)=SCENES.get(self.index) else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            };
            if self.frames==0 {
                self.setup(ctx,scene);
            }
            self.frames+=1;
            let provider=match scene.0 {
                "Aurora-Signature"=>Some(Action::ParamHints),
                "Aurora-Hover"=>Some(Action::Hover),
                "Aurora-Rename"=>Some(Action::Rename),
                "Aurora-References"=>Some(Action::References),
                "Aurora-QuickFix"=>Some(Action::QuickFix),
                "Aurora-Symbols"=>Some(Action::Symbol),
                _=>None,
            };
            if let Some(action)=provider && self.frames == 12 {
                self.app.action(ctx,action);
            }
            let ready=match scene.0{
                "Aurora-Comments" | "Aurora-CommentThread"=>self.app.comments_capture_ready(ctx),
                "Aurora-Signature" | "Aurora-Hover"=>self.app.language.hover.is_some() && self.frames>20,
                "Aurora-References"=>self.frames>20 && self.app.provider.peek_ready(),
                "Aurora-Rename" | "Aurora-QuickFix" => self.frames>20 && self.app.provider.modal(),
                "Aurora-Symbols"=>self.frames>20 && self.app.palette.is_some() && self.started.elapsed()>Duration::from_secs(2),

                "Aurora-Testing"=>self.app.testing_capture_ready() && self.frames>20,
                "Aurora-Notebook"=>self.app.notebook_capture_ready() && self.frames>20,
                "Aurora-Hex" | "Aurora-Binary" | "Aurora-ZIP" =>self.app.binary_capture_ready(scene.0) && self.frames>20,
                "Aurora-Image" | "Aurora-Markdown" | "Aurora-Markdown-Side" => self.app.media_capture_ready(scene.0) && self.frames>20,
                "Aurora-Terminal"=>self.app.terminal.capture_ready() && self.frames>20,
                "Aurora-InlayHints"=>{
                    let doc=self.app.doc();
                    let layers=doc.view.annotations.layers(doc.b.revision,false);
                    layers.hints.is_some() && layers.lenses().iter().any(|l|l.title=="1 reference")
                }
                "Aurora-Git" | "Aurora-Git-Diff"=>{
                    let loaded=!self.app.project.git_busy&&!self.app.project.git.graph.commits.is_empty();
                    if scene.0=="Aurora-Git" {loaded} else if loaded && self.app.review.is_none() {
                        if !self.app.scm.preview_loading(){self.app.action(ctx,Action::GitOpenChanges);}
                        false
                    } else {self.app.review.is_some()}
                }
                "Aurora-IntelliSense"=>self.app.suggest.items.iter().any(|c|c.label=="push")
                    && self.app.suggest.items.first().is_some_and(|c|c.detail.len()>10),
                "Aurora-Marketplace"=>{
                    self.app.poll_marketplace(ctx);
                    !self.app.extensions.searching() && !self.app.extensions.results.is_empty()
                        && (self.app.extensions.icons.len()>=12 || self.started.elapsed()>Duration::from_secs(14))
                }
                "Aurora-ExtensionDetails" | "Aurora-ExtensionFeatures"=>{
                    self.app.poll_marketplace(ctx);
                    let mgr=&mut self.app.extensions;
                    if mgr.selected.is_none() && mgr.results.iter().any(|e|e.id=="usernamehw.errorlens"){
                        mgr.select_entry(ctx,"usernamehw.errorlens",true);
                        if scene.0=="Aurora-ExtensionFeatures"{mgr.browser.tab=extensions::Tab::Features;}
                        clear_focus(ctx);
                    }
                    mgr.browser.details.as_ref().is_some_and(|doc|doc.readme.is_some() && !doc.commands.is_empty())
                        && mgr.icons.contains_key("market/usernamehw.errorlens")
                        && self.started.elapsed()>Duration::from_millis(2200)
                }
                "Aurora-Agents" | "Aurora-MCP" | "Aurora-Skills"=>self.app.agents.loaded_catalog() && self.started.elapsed()>Duration::from_secs(5),
                _=>true,
            };
            // Avoid capturing a stale theme, the first gray frame of the
            // asynchronous syntax worker, or a mid-scroll reference peek.
            let rendered=if matches!(scene.0,"Aurora-InlayHints"|"Aurora-IntelliSense"|"Aurora-Signature"|"Aurora-Hover"|
                "Aurora-References"|"Aurora-Rename"|"Aurora-QuickFix"|"Aurora-Terminal"|"Aurora-Testing"){
                let doc=self.app.doc();
                let row=doc.b.row_col(doc.b.primary().head).0;
                doc.view.settled() && doc.syntax.cached_line(row,doc.b.revision).is_some()
                    && (matches!(scene.0,"Aurora-Terminal"|"Aurora-Testing") || doc.syntax.semantic_ready(doc.b.revision))
            }else{true};
            if ready && rendered && self.frames >= 7 && self.started.elapsed()>=Duration::from_millis(if self.index==0 { 3500 } else { 580 })
                && !self.pending && !self.app.project.indexing && !self.app.project.searching {
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
                self.pending=true;
            }
            assert!(self.started.elapsed()<Duration::from_secs(30),"Visual test timed out on {}. {} / {} / {} items",scene.0,self.app.extensions.hint,self.app.language.status,self.app.suggest.items.len());
        }
        self.app.render(ctx);
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}
pub(super) fn run(output: PathBuf) -> eframe::Result {
    std::fs::create_dir_all(&output).expect("create output directory");
    let root = std::env::var_os("OXIDE_GIT_CAPTURE").filter(|_|std::env::var_os("OXIDE_VISUAL_LIVE").is_some())
        .map(PathBuf::from).unwrap_or_else(||Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/aurora"));
    let files = vec![root.join("src/geometry.ts"),root.join("src/animation.ts")];
    // Optional high-DPI visual tests render at the requested scale directly
    // into the native framebuffer. No image resampling is involved.
    let scale=std::env::var("OXIDE_VISUAL_SCALE").ok()
        .and_then(|v|v.parse::<f32>().ok()).filter(|s| (1.0..=2.0).contains(s)).unwrap_or(1.);
    let native=eframe::NativeOptions{
        viewport:ViewportBuilder::default().with_inner_size([1440.*scale,900.*scale])
            .with_decorations(false).with_active(false),
        dithering:false,
        renderer:eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("Oxide · Visual tests",native,Box::new(move|cc|{
        let ctx=&cc.egui_ctx;
        if scale!=1. {ctx.set_zoom_factor(scale);}
        let prefs=Settings{auto_tools:false,sticky_scroll:false,..Default::default()};
        let mut app=App::configured(ctx, root, files, None, true, prefs);
        app.visual_test=true;
        app.ts_partial=Some(false);
        app.trusted=true;
        app.banner=false;
        Ok(Box::new(Suite{app,output,index:0,frames:0,started:Instant::now(),pending:false}))
    }))
}
