//! Search and configure external tools without executing them.
use super::*;
use crate::{agent_install::{Connection,Settings as Connections}, registry::{self, Item, Kind, Source, Skill}};
use std::{sync::mpsc::{self,Receiver,TryRecvError},thread};
use icons as i;
type Reply=Result<ResultItem,String>;
enum ResultItem {
    Page(registry::Page,bool),
    Preview(registry::Preview),
    Downloaded(Box<Connection>),
    Installed(Skill),
}
pub(super) enum Intent {
    Connect(Box<Connection>),
    Attach(String,String),
    RefreshSkills,
}
#[derive(Default)]
pub(super) struct Catalog {
    pub open:bool,
    kind:Kind,
    query:String,
    installed:bool,
    items:Vec<Item>,
    next:Option<String>,
    search:Option<Receiver<Reply>>,
    after:Option<Instant>,
    focus:bool,
    selected:Option<String>,
    preview:Option<registry::Preview>,
    icons:HashMap<String,TextureHandle>,
    images:Vec<Receiver<(String,ColorImage)>>,
    draft:Option<Draft>,
    message:String,
    confirm_remove:bool,
    confirm_download:bool,
    downloaded:bool,
}
struct Draft {
    config:Connection,
    endpoint:String,
    args:String,
    target:String,
    variable:String,
}
impl Draft{
    fn new(config:Connection)->Self {
        let endpoint=match &config.item.source{
            Source::Local{program}=>program.display().to_string(),
            Source::Http{url}=>url.clone(),
            _=>String::new(),
        };
        let args=config.item.args.join("\n");
        Self{config,endpoint,args,target:String::new(),variable:String::new()}
    }
}
pub(super) fn button(ui:&mut Ui,label:&str)->bool{
    action_button(ui,label,true).clicked()
}
pub(super) fn logo(ui:&mut Ui,tex:Option<&TextureHandle>,kind:Kind,size:f32) {
    let (r,_)=ui.allocate_exact_size(Vec2::splat(size),Sense::hover());
    if let Some(texture)=tex{
        if kind==Kind::Agent {ui.painter().rect_filled(r,6,Color32::from_gray(46));}
        let area=if kind==Kind::Agent{r.shrink(4.)}else{r};
        let scale=(area.width()/texture.size_vec2().max_elem()).min(1.);
        let dest=Rect::from_center_size(area.center(),texture.size_vec2()*scale);
        ui.painter().image(texture.id(),dest,Rect::from_min_max(Pos2::ZERO,pos2(1.,1.)),Color32::WHITE);
    }else{
        ui.painter().rect_filled(r,6,colors().active);
        ui.painter().text(r.center(),Align2::CENTER_CENTER,kind.symbol(),FontId::proportional(size*0.63),colors().link);
    }
}
impl Catalog{
    #[cfg(feature="visual-tests")]
    pub fn loaded_catalog(&self)->bool{self.search.is_none() && !self.items.is_empty()}
    pub fn texture(&self,item:&Item)->Option<&TextureHandle>{
        self.icons.get(item.icon.as_deref()?)
    }
    pub fn open(&mut self,ctx:&Context,kind:Kind,installed:bool) {
        self.open=true;self.search=None;self.images.clear();self.downloaded=false;self.after=None;
        self.draft=None;
        self.selected=None;
        self.query.clear();
        self.preview=None;
        self.message.clear();
        self.confirm_remove=false;
        self.confirm_download=false;
        self.kind=kind;
        self.installed=installed;
        self.focus=true;
        self.items.clear();
        self.next=None;
        if !installed {
            if kind==Kind::Skill{self.query="code".into();}
            self.search(ctx,false);
        }
    }
    fn job(&mut self,ctx:&Context,f:impl FnOnce()->Reply+Send+'static){
        let (send,recv)=mpsc::channel();
        self.search=Some(recv);
        self.message.clear();
        let ctx=ctx.clone();
        thread::spawn(move||{let _=send.send(f());ctx.request_repaint();});
    }
    fn search(&mut self,ctx:&Context,more:bool){
        if self.installed{return;}
        self.after=None;
        let kind=self.kind;
        let q=self.query.clone();
        let cursor=if more{self.next.clone()}else{
            self.items.clear();self.next=None;self.selected=None;self.preview=None;self.draft=None;
            self.images.clear();None
        };
        self.job(ctx,move||registry::search(kind,&q,cursor.as_deref()).map(|page|ResultItem::Page(page,more)));
    }
    fn load_icons(&mut self,ctx:&Context){
        self.images.clear();
        if self.icons.len()>240 {self.icons.clear();}
        let mut urls=HashSet::new();
        let all:Vec<_>=self.items.iter().filter_map(|i|i.icon.clone())
            .filter(|url|!self.icons.contains_key(url) && urls.insert(url.clone())).take(80).collect();
        for n in 0..3 {
            let jobs:Vec<_>=all.iter().skip(n).step_by(3).cloned().collect();
            if jobs.is_empty(){continue;}
            let (send,recv)=mpsc::sync_channel(3);
            self.images.push(recv);
            let ctx=ctx.clone();
            thread::spawn(move||{
                for url in jobs{
                    if let Some(img)=registry::icon(&url){
                        if send.send((url,img)).is_err(){break;}
                        ctx.request_repaint();
                    }
                }
            });
        }
    }
    pub fn poll(&mut self,ctx:&Context)->bool {
        let mut changed=false;
        for job in &self.images {
            while let Ok((id,image))=job.try_recv(){
                self.icons.insert(id.clone(),ctx.load_texture(id,image,TextureOptions::LINEAR));
            }
        }
        let Some(work)=self.search.as_ref()else{return false;};
        let result=match work.try_recv(){
            Ok(reply)=>reply,
            Err(TryRecvError::Disconnected)=>Err("Registry task ended unexpectedly.".into()),
            Err(TryRecvError::Empty)=>return false,
        };
        self.search=None;
        match result {
            Err(s)=>self.message=s,
            Ok(ResultItem::Page(page,more))=>{
                self.next=page.next;
                if !more{self.items.clear();}
                for item in page.items {
                    if !self.items.iter().any(|e|e.id==item.id){self.items.push(item);}
                }
                self.load_icons(ctx);
                if self.selected.is_none(){self.selected=self.items.first().map(Item::key);}
            }
            Ok(ResultItem::Preview(p))=>self.preview=Some(p),
            Ok(ResultItem::Downloaded(c))=>{
                self.draft=Some(Draft::new(*c));
                self.downloaded=true;
                self.message="SHA-256 verified. Review the arguments before adding this agent.".into();
            }
            Ok(ResultItem::Installed(s))=>{
                self.message=format!("Installed {}. Attach it from Chat or Installed.",s.name);
                self.preview=None;
                changed=true;
            }
        }
        changed
    }
    fn installed_items(&self,settings:&Connections,skills:&[Skill])->Vec<Item>{
        let mut items:Vec<_>=settings.entries.iter().filter(|c|c.item.kind==self.kind).map(|c|c.item.clone()).collect();
        if self.kind==Kind::Skill{
            items.extend(skills.iter().enumerate().map(|(index,s)|Item{
                id:format!("local-{index}"),kind:Kind::Skill,name:s.name.clone(),description:s.description.clone(),
                note:s.source.clone(),..Default::default()
            }));
        }
        let query=self.query.trim().to_lowercase();
        items.retain(|v|format!("{} {}",v.name,v.description).to_lowercase().contains(&query));
        items
    }
    fn select(&mut self,key:String){
        self.selected=Some(key);
        self.draft=None;
        self.preview=None;
        self.confirm_remove=false;
        self.confirm_download=false;
        self.downloaded=false;
        self.message.clear();
    }
    fn row(&self,ui:&mut Ui,item:&Item,active:bool,installed:bool)->bool{
        let width=ui.available_width();
        let (rect,response)=ui.allocate_exact_size(vec2(width,60.),Sense::click());
        if active || response.hovered(){
            ui.painter().rect_filled(rect.shrink2(vec2(4.,1.)),4,if active{colors().list_selected}else{colors().hover});
        }
        let mut icon=ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(rect.min+vec2(13.,12.),Vec2::splat(36.))));
        logo(&mut icon,self.texture(item),item.kind,36.);
        let p=ui.painter_at(Rect::from_min_max(rect.min+vec2(56.,0.),rect.max-vec2(18.,0.)));
        let name=pos2(rect.left()+59.,rect.top()+12.);
        let draw=|pos:Pos2,text:&str,font:FontId,color:Color32|{
            let mut j=egui::text::LayoutJob::simple_singleline(text.split_whitespace().collect::<Vec<_>>().join(" "),font,color);
            j.wrap.max_width=(rect.right()-pos.x-20.).max(10.);
            j.wrap.max_rows=1;
            j.wrap.break_anywhere=true;
            p.galley(pos,p.layout_job(j),color);
        };
        draw(name,&item.name,semibold(13.),colors().strong);
        let desc=if self.installed && item.kind==Kind::Skill {&item.note}else if item.kind==Kind::Mcp{&item.id}else{&item.description};
        draw(name+vec2(0.,20.),desc,FontId::proportional(12.),colors().dim);
        if installed{
            ui.painter().text(rect.right_center()-vec2(11.,9.),Align2::CENTER_CENTER,i::CHECK,FontId::proportional(13.),colors().green);
        }
        response.on_hover_text(&item.description).clicked()
    }
    fn save_connection(&mut self,c:Connection,settings:&mut Connections)->bool{
        if let Err(e)=c.validate(){self.message=e;return false;}
        let old=settings.entries.clone();
        let selected=settings.selected.clone();
        settings.upsert(c.clone());
        if let Err(e)=settings.save(){
            settings.entries=old;settings.selected=selected;self.message=e;return false;
        }
        self.message=format!("{} saved on this device.",c.item.name);
        self.draft=None;self.selected=Some(c.item.key());
        self.installed=true;self.query.clear();
        true
    }
    fn configure(&mut self,ui:&mut Ui,settings:&mut Connections) {
        let Some(draft)=&mut self.draft else{return;};
        let item=&mut draft.config.item;
        let custom=item.id.is_empty() || item.id.starts_with("custom/");
        let mut save=false;
        let mut cancel=false;
        ui.horizontal(|ui|{
            cancel=btn(ui,i::ARROW_LEFT,"Back to details");
            ui.label(RichText::new(if custom{"New connection"}else{"Configure"}).font(semibold(16.)));
        });
        ui.separator();
        ui.label("Display name");
        ui.add(TextEdit::singleline(&mut item.name).desired_width(f32::INFINITY).hint_text("Name"));
        if custom && item.kind==Kind::Mcp {
            ui.horizontal(|ui|{
                if ui.selectable_label(!matches!(item.source,Source::Http{..}),"Local process").clicked(){
                    draft.endpoint.clear();item.source=Source::Manual;
                }
                if ui.selectable_label(matches!(item.source,Source::Http{..}),"Streamable HTTP").clicked(){
                    draft.endpoint.clear();item.source=Source::Http{url:String::new()};
                }
            });
        }
        let http=matches!(item.source,Source::Http{..});
        match &item.source{
            Source::Manual | Source::Local{..}=>{
                ui.horizontal(|ui|{
                    ui.label("Executable");
                    if ui.link("Browse…").clicked() && let Some(p)=rfd::FileDialog::new().pick_file(){
                        draft.endpoint=p.display().to_string();
                    }
                });
                ui.add(TextEdit::singleline(&mut draft.endpoint).desired_width(f32::INFINITY).hint_text("Absolute path to the executable"));
            }
            Source::Http{..}=>{
                ui.label("Server URL");
                ui.add(TextEdit::singleline(&mut draft.endpoint).desired_width(f32::INFINITY).hint_text("https://example.com/mcp"));
            }
            _=>{ui.monospace(item.source.display(&[]));}
        }
        if !http{
            ui.label("Arguments");
            ui.add(TextEdit::multiline(&mut draft.args).desired_width(f32::INFINITY).desired_rows(2).font(TextStyle::Monospace)
                .hint_text("One argument per line"));
            if item.kind==Kind::Agent && !self.downloaded && !matches!(item.source,Source::Local{..}|Source::Manual)
                && ui.link("Choose an installed executable instead").clicked(){item.source=Source::Manual;}
        }
        if item.kind==Kind::Mcp {
            ui.checkbox(&mut draft.config.attach,"Offer to connected agents in new sessions");
        }
        ui.add_space(3.);
        ui.label(RichText::new(if http{"Request headers"}else{"Environment variables"}).font(semibold(13.)));
        ui.weak("Map to variable names from your environment. Keep keys and tokens out of these fields.");
        let mut remove=None;
        for (k,v) in &mut draft.config.variables {
            let input=item.inputs.iter().find(|i|i.name==*k);
            let name=if input.is_some_and(|i|i.required){format!("{k} *")}else{k.clone()};
            ui.label(RichText::new(name).monospace().size(12.)).on_hover_text(input.map(|i|i.description.as_str()).unwrap_or_default());
            ui.horizontal(|ui|{
                ui.add(TextEdit::singleline(v).desired_width((ui.available_width()-32.).max(40.)).hint_text("Environment variable name"));
                if input.is_none() && btn(ui,i::REMOVE,"Remove variable"){remove=Some(k.clone());}
            });
        }
        if let Some(k)=remove{draft.config.variables.remove(&k);}
        ui.horizontal(|ui|{
            let width=((ui.available_width()-44.)/2.).max(44.);
            ui.add(TextEdit::singleline(&mut draft.target).desired_width(width).hint_text(if http{"Header"}else{"Variable"}));
            ui.add(TextEdit::singleline(&mut draft.variable).desired_width(width).hint_text("From environment"));
            if btn(ui,i::ADD,"Add mapping") && !draft.target.is_empty() && registry::valid_env(draft.variable.trim()){
                draft.config.variables.insert(draft.target.trim().to_owned(),draft.variable.trim().to_owned());
                draft.target.clear();draft.variable.clear();
            }
        });
        if !item.note.is_empty(){ui.label(RichText::new(&item.note).color(colors().orange));}
        ui.separator();
        ui.horizontal(|ui|{
            save=button(ui,"Save");
            cancel|=ui.button("Cancel").clicked();
        });
        if save{
            if !draft.target.is_empty() || !draft.variable.is_empty(){
                if draft.target.trim().is_empty() || !registry::valid_env(draft.variable.trim()){
                    self.message="Complete the variable mapping first.".into();return;
                }
                draft.config.variables.insert(draft.target.trim().to_owned(),draft.variable.trim().to_owned());
                draft.target.clear();draft.variable.clear();
            }
            if http {item.source=Source::Http{url:draft.endpoint.trim().into()};}
            else if matches!(item.source,Source::Manual | Source::Local{..}){
                item.source=Source::Local{program:PathBuf::from(draft.endpoint.trim())}
            }
            item.args=draft.args.lines().filter(|s|!s.trim().is_empty()).map(str::to_owned).collect();
            if item.id.is_empty(){
                item.id=format!("custom/{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
                item.description="Local configuration".into();
            }
            let copy=draft.config.clone();
            self.save_connection(copy,settings);
        } else if cancel {
            self.draft=None;
            self.message.clear();
        }
    }

    fn details(&mut self,ui:&mut Ui,item:&Item,settings:&mut Connections,skills:&[Skill])->Option<Intent>{
        let mut intent=None;
        ui.horizontal(|ui|{
            logo(ui,self.texture(item),item.kind,48.);
            ui.add_space(4.);
            ui.vertical(|ui|{
                ui.add(Label::new(RichText::new(&item.name).font(semibold(19.))).wrap());
                let sub=if self.installed && self.kind==Kind::Skill {item.note.clone()}else{
                    let version=if item.version.is_empty(){String::new()}else{format!("   ·   {}",item.version)};
                    format!("{}{}",item.source.label(),version)
                };
                ui.label(RichText::new(sub).color(colors().dim));
            });
        });
        ui.add_space(4.);
        ui.label(&item.description);
        if item.kind==Kind::Mcp{ui.weak(&item.id);}
        if let Some(repo)=item.repository.as_ref().and_then(|s|registry::remote(s)){
            ui.horizontal_wrapped(|ui|{
                if ui.link(format!("Source  {}",i::LINK_EXTERNAL)).clicked(){
                    ui.ctx().open_url(egui::OpenUrl::new_tab(repo.as_str()));
                }
                if let Some(n)=item.installs{ui.weak(format!("{n} installs"));}
            });
        }
        ui.separator();
        if self.installed && item.kind==Kind::Skill {
            let skill=skills.get(item.id.strip_prefix("local-")?.parse::<usize>().ok()?)?;
            let text=match skill.read(){Ok(s)=>s,Err(e)=>{ui.weak(e);return None;}};
            ui.horizontal_wrapped(|ui|{
                if button(ui,"Attach to Chat"){intent=Some(Intent::Attach(skill.name.clone(),text.clone()));}
                if skill.source=="Oxide" && ui.button("Remove…").clicked(){self.confirm_remove=true;}
            });
            if self.confirm_remove {
                ui.label("Move this skill to the local recovery folder?");
                if ui.button("Move to recovery").clicked(){
                    match registry::remove_skill(skill){
                        Ok(())=>{self.selected=None;intent=Some(Intent::RefreshSkills);}
                        Err(e)=>self.message=e,
                    }
                    self.confirm_remove=false;
                }
            }
            ui.monospace(skill.path.display().to_string());
            ui.separator();ui.label(text);
            return intent;
        }
        if let Source::Skill{repo,slug}=&item.source{
            if let Some(p)=self.preview.as_ref(){
                ui.label(RichText::new(&p.description).font(semibold(13.)));
                ui.weak(format!("{} files  ·  {}",p.files.len(),p.commit.chars().take(10).collect::<String>()));
                ui.label("Review these third-party instructions before installing or attaching them. Files stay local.");
                let install=button(ui,"Install Skill");
                if install{
                    let preview=self.preview.take().unwrap();
                    self.job(ui.ctx(),move||preview.install(&registry::data_root()?).map(ResultItem::Installed));
                }else{
                    ui.collapsing("Files",|ui|for (name,bytes) in &p.files{
                        ui.monospace(format!("{name}    {} B",bytes.len()));
                    });
                    ui.separator();
                    ui.label(&p.body);
                }
            }else if self.search.is_none() && button(ui,"Preview Skill"){
                let (repo,slug)=(repo.clone(),slug.clone());
                self.job(ui.ctx(),move||registry::preview(&repo,&slug).map(ResultItem::Preview));
            }
            return None;
        }
        if let Some(c)=settings.entries.iter().find(|c|c.item.key()==item.key()).cloned(){
            ui.monospace(c.label());
            if !c.variables.is_empty(){ui.weak("Uses mapped environment variables");}
            if c.attach{ui.weak("Available to new agent sessions");}
            ui.horizontal_wrapped(|ui|{
                if button(ui,if self.kind==Kind::Agent{"Open Chat"}else{"Connect…"}){
                    intent=Some(Intent::Connect(Box::new(c.clone())));
                }
                if ui.button("Configure…").clicked(){self.draft=Some(Draft::new(c.clone()));}
                if ui.button("Remove…").clicked(){self.confirm_remove=true;}
            });
            if self.confirm_remove{
                ui.label("Remove this connection from Oxide?");
                ui.horizontal(|ui|{
                    if ui.button("Remove connection").clicked(){
                        let old=settings.entries.clone();
                        settings.entries.retain(|e|e.item.key()!=item.key());
                        if let Err(e)=settings.save(){settings.entries=old;self.message=e;}
                        else{self.selected=None;self.message="Connection removed.".into();}
                        self.confirm_remove=false;
                    }
                    if ui.button("Cancel").clicked(){self.confirm_remove=false;}
                });
            }
        }else{
            ui.monospace(item.source.display(&item.args));
            if !item.note.is_empty(){ui.label(RichText::new(&item.note).color(colors().orange));}
            if let Source::Download{url,digest,..}=&item.source{
                ui.label(url);
                ui.weak("SHA-256");ui.monospace(digest);
                if self.confirm_download {
                    ui.label("Download and verify the publisher's executable? Starting it requires a separate confirmation.");
                    ui.horizontal(|ui|{
                        if button(ui,"Download"){
                            let item=item.clone();
                            self.job(ui.ctx(),move||{
                                let path=registry::install_binary(&item)?;
                                let mut c=Connection::from_item(item);
                                c.item.source=Source::Local{program:path};
                                Ok(ResultItem::Downloaded(Box::new(c)))
                            });
                            self.confirm_download=false;
                        }
                        if ui.button("Cancel").clicked(){self.confirm_download=false;}
                    });
                }else if self.search.is_none(){
                    if button(ui,"Download…"){self.confirm_download=true;}
                    if ui.link("Choose an installed executable").clicked(){
                        let mut local=item.clone();local.source=Source::Manual;
                        self.draft=Some(Draft::new(Connection::from_item(local)));
                    }
                }
            }else{
                ui.weak("Adding a connection saves its settings locally. Oxide will ask before running it.");
                if button(ui,"Configure…"){self.draft=Some(Draft::new(Connection::from_item(item.clone())));}
            }
        }
        intent
    }

    fn listing(&mut self,ui:&mut Ui,ctx:&Context,items:&[Item],settings:&Connections) {
        let height=ui.available_height();
        let width=ui.available_width();
        ui.set_min_size(vec2(width,height));
        egui::ScrollArea::vertical().id_salt(("registry-list",self.kind.label(),self.installed))
        .max_height(height).auto_shrink([false,false]).show(ui,|ui|{
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y=0.;
            if items.is_empty(){
                ui.add_space(16.);
                ui.vertical_centered(|ui|{
                    if self.search.is_some() {
                        ui.spinner();
                    }else if self.installed && self.query.is_empty(){
                        ui.weak("Nothing installed");
                    }else{
                        ui.weak("No matches");
                    }
                });
            }
            for item in items{
                let key=item.key();
                let active=self.selected.as_ref()==Some(&key);
                let installed=self.installed || settings.entries.iter().any(|e|e.item.key()==key);
                if self.row(ui,item,active,installed) && self.search.is_none() {
                    self.select(key);
                }
            }
            if self.next.is_some() && self.search.is_none() && ui.button("Load more").clicked(){
                self.search(ctx,true);
            }
        });
    }
    fn inspector(&mut self,ui:&mut Ui,item:Option<&Item>,settings:&mut Connections,skills:&[Skill])->Option<Intent>{
        let size=ui.available_size();
        ui.set_min_size(size);
        let mut action=None;
        egui::ScrollArea::vertical()
            .id_salt(("registry-details",self.selected.as_deref(),self.draft.is_some()))
            .max_height(size.y).auto_shrink([false,false]).show(ui,|ui|{
                ui.set_width(ui.available_width());
                egui::Frame::NONE.inner_margin(Margin::symmetric(12,10)).show(ui,|ui|{
                    ui.set_width(ui.available_width());
                    ui.style_mut().wrap_mode=Some(TextWrapMode::Wrap);
                    ui.spacing_mut().item_spacing.y=8.;
                    if self.draft.is_some(){self.configure(ui,settings);}
                    else if let Some(item)=item {
                        action=self.details(ui,item,settings,skills);
                    }else if self.search.is_none() {
                        ui.add_space(18.);
                        ui.vertical_centered(|ui|{
                            ui.label(RichText::new(self.kind.symbol()).size(36.).color(colors().dim));
                            ui.heading(self.kind.label());
                            if self.installed {
                                if button(ui,"Browse Registry"){self.open(ui.ctx(),self.kind,false);}
                            }else{ui.weak("Select a result to see its details.");}
                        });
                    }
                });
        });
        action
    }
    pub fn show(&mut self,ctx:&Context,settings:&mut Connections,skills:&[Skill])->Option<Intent>{
        if !self.open{return None;}
        let size=(ctx.content_rect().size()-vec2(54.,60.)).min(vec2(898.,640.)).max(vec2(254.,245.));
        let compact=size.x<586.;
        let mut intent=None;
        let modal=egui::Modal::new(Id::new("tools-registry"))
            .frame(egui::Frame::popup(&ctx.style()).inner_margin(16).corner_radius(8).fill(colors().menu)
                .stroke(Stroke::new(1f32,colors().rule))).show(ctx,|ui|{
            ui.set_width(size.x);
            ui.set_height(size.y);
            let bottom=ui.max_rect().bottom();
            ui.horizontal(|ui|{
                ui.label(RichText::new("Registry").font(semibold(16.)));
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    if btn(ui,i::CLOSE,"Close (Escape)"){self.open=false;}
                    if self.kind!=Kind::Skill && self.search.is_none() && ui.button(format!("{}  New connection",i::ADD)).clicked(){
                        self.selected=None;
                        self.message.clear();
                        self.draft=Some(Draft::new(Connection::from_item(Item{kind:self.kind,..Default::default()})));
                    }
                });
            });
            ui.horizontal_wrapped(|ui|{
                for kind in [Kind::Agent,Kind::Mcp,Kind::Skill]{
                    if ui.selectable_label(kind==self.kind,format!("{}  {}",kind.symbol(),kind.label())).clicked() && kind!=self.kind {
                        self.open(ctx,kind,self.installed);
                    }
                }
            });
            ui.add_space(4.);
            ui.horizontal_wrapped(|ui|{
                for (installed,label) in [(false,"Browse"),(true,"Installed")]{
                    if ui.selectable_label(self.installed==installed,label).clicked() && self.installed!=installed{
                        self.open(ctx,self.kind,installed);
                    }
                }
                let hint=if self.installed{format!("Filter {}",self.kind.label())}else{format!("Search {}",self.kind.source())};
                let w=if compact{size.x-58.}else{ui.available_width()-65.};
                let edit=ui.add(TextEdit::singleline(&mut self.query).id_salt("catalog-search").desired_width(w)
                    .margin(Margin::symmetric(8,5)).hint_text(hint));
                if std::mem::take(&mut self.focus){edit.request_focus();}
                let enter=edit.lost_focus() && ctx.input(|i|i.key_pressed(Key::Enter));
                if self.search.is_some(){ui.spinner();}
                else if !self.installed && (enter || btn(ui,i::SEARCH,"Search (Enter)")){self.search(ctx,false);}
                if self.installed && edit.changed(){self.selected=None;self.draft=None;}
                if !self.installed && edit.changed(){self.after=Some(Instant::now()+Duration::from_millis(365));}
                if let Some(after)=self.after{
                    if after<=Instant::now() && self.search.is_none(){self.search(ctx,false);}
                    else if self.search.is_none(){ctx.request_repaint_after(after.saturating_duration_since(Instant::now()));}
                }
            });
            ui.separator();
            let items=if self.installed{self.installed_items(settings,skills)}else{self.items.clone()};
            if self.draft.is_none() && !items.iter().any(|e|Some(e.key())==self.selected){
                self.selected=items.first().map(Item::key);
                self.confirm_remove=false;
            }
            let h=(bottom-ui.cursor().top()-38.).max(95.);
            let (body,_)=ui.allocate_exact_size(vec2(size.x,h),Sense::hover());
            let mut list=body;
            let mut detail=body;
            if compact {
                list.max.y=list.min.y+(h*0.32).max(64.);
                detail.min.y=list.max.y+9.;
                ui.painter().hline(body.x_range(),list.bottom()+4.,Stroke::new(1f32,colors().rule));
            }else{
                list.max.x=list.min.x+(size.x*0.36).min(327.);
                detail.min.x=list.max.x+12.;
                ui.painter().vline(list.right()+6.,body.y_range(),Stroke::new(1f32,colors().rule));
            }
            let pane=|ui:&mut Ui,area:Rect,id| {
                let mut child=ui.new_child(UiBuilder::new().id_salt(id).max_rect(area).layout(Layout::top_down(Align::Min)));
                child.set_clip_rect(area.intersect(ui.clip_rect()));
                child
            };
            self.listing(&mut pane(ui,list,"catalog-list"),ctx,&items,settings);
            let selected=items.iter().find(|e|Some(e.key())==self.selected);
            intent=self.inspector(&mut pane(ui,detail,"catalog-details"),selected,settings,skills);
            ui.separator();
            ui.horizontal(|ui|{
                if self.message.is_empty(){
                    let state=if self.installed{"Installed".into()}else{format!("{}   ·   {}",self.kind.source(),self.kind.label())};
                    ui.weak(format!("{state}   ·   {}",items.len()));
                }else{ui.add(Label::new(&self.message).truncate()).on_hover_text(&self.message);}
            });
        });
        if modal.should_close() || matches!(intent,Some(Intent::Connect(_)|Intent::Attach(..))){self.open=false;}
        intent
    }
}
