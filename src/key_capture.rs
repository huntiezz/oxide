//! Keyboard shortcut recording and key labels in the command picker.
use super::*;

pub(crate) struct Recorder {
    action:Action,
    keys:Vec<String>,
    first:bool,
    warning:Option<&'static str>,
}

fn key_label(key:Key,m:Modifiers)->String{
    let mut keys=vec![];
    if m.command||m.ctrl{keys.push(if cfg!(target_os="macos"){"Cmd"}else{"Ctrl"});}
    if m.shift{keys.push("Shift");}
    if m.alt{keys.push(if cfg!(target_os="macos"){"Option"}else{"Alt"});}
    keys.push(key.name());
    keys.join("+")
}

/// Returns the left edge, for clipping the adjacent command label.
pub(crate) fn paint(p:&Painter,right:Pos2,text:&str,active:bool)->f32{
    let palette=colors();
    let mut x=right.x;
    let font=FontId::proportional(11.);
    for (n,sequence) in text.split_ascii_whitespace().rev().enumerate(){
        if n>0{x-=9.;}
        for (m,key) in sequence.split('+').rev().enumerate(){
            let color=if active {palette.quick_selected_fg}else{palette.quick_fg};
            if m>0{
                x-=6.;
                p.text(pos2(x,right.y),Align2::CENTER_CENTER,"+",font.clone(),color);
                x-=6.;
            }
            let display=match key{
                "Up"|"ArrowUp"=>"UpArrow","Down"|"ArrowDown"=>"DownArrow",
                "Right"|"ArrowRight"=>"RightArrow","Left"|"ArrowLeft"=>"LeftArrow",
                "Backtick"=>"\u{60}","Backslash"=>"\\","Slash"=>"/","OpenBracket"=>"[","CloseBracket"=>"]",
                "Period"=>".","Comma"=>",","Semicolon"=>";","Minus"=>"-","Equals"=>"=",
                s=>s,
            };
            let g=p.layout_no_wrap(display.into(),font.clone(),color);
            let width=(g.size().x+12.).ceil().max(23.);
            let r=Rect::from_center_size(pos2(x-width/2.,right.y),vec2(width,17.));
            let ink=if active {palette.quick_selected_fg}else{palette.quick_fg};
            p.rect_filled(r,3,ink.gamma_multiply(if palette.dark{0.085}else{0.065}));
            p.rect_stroke(r,3,Stroke::new(1f32,ink.gamma_multiply(0.10)),StrokeKind::Inside);
            p.hline((r.left()+2.)..=(r.right()-2.),r.bottom()-0.5,Stroke::new(1f32,ink.gamma_multiply(0.2)));
            p.galley(r.center()-g.size()*0.5,g,color);
            x-=width;
        }
    }
    x
}

impl App{
    pub(crate) fn record_shortcut(&mut self,ctx:&Context,action:Action){
        self.recorder=Some(Recorder{action,keys:vec![],first:true,warning:None});
        self.chord_until=None;
        clear_focus(ctx);
    }

    pub(crate) fn recorder_ui(&mut self,ctx:&Context){
        let Some(mut item)=self.recorder.take() else{return};
        let mut cancel=false;
        let mut save=false;
        let mut reset=false;
        if !item.first && ctx.current_pass_index()==0{
            for event in ctx.input(|i|i.events.clone()){
                if let Event::Key{key,modifiers,pressed:true,repeat:false,..}=event{
                    item.warning=None;
                    match key{
                        Key::Escape=>cancel=true,
                        Key::Enter if modifiers.is_none()=>save=true,
                        Key::Backspace if modifiers.is_none()=>{item.keys.pop();}
                        _=>{
                            if item.keys.len()==4{item.keys.clear();}
                            let value=key_label(key,modifiers);
                            if item.keys.is_empty() && !keymap::Keymap::can_assign(item.action,&value){
                                item.warning=Some("Begin with a modified key or a function key.");
                            }else{
                                item.keys.push(value);
                            }
                        }
                    }
                }
            }
        }
        let current=self.prefs.keymap.label(item.action);
        let shortcut=item.keys.join(" ");
        let valid=keymap::Keymap::can_assign(item.action,&shortcut);
        let conflict=if valid{self.prefs.keymap.conflict(item.action,&shortcut)}else{None};
        let dialog=Modal::new(Id::new("shortcut-recorder"))
            .frame(Frame::popup(ctx.style().as_ref()).fill(colors().quick_bg).inner_margin(16).corner_radius(8))
            .show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-60.).clamp(230.,440.));
            ui.spacing_mut().item_spacing.y=9.;
            ui.label(RichText::new(item.action.info().0).font(semibold(14.)));
            ui.label("Press a combination of keys, then Enter.");
            let (r,_)=ui.allocate_exact_size(vec2(ui.available_width(),40.),Sense::hover());
            ui.painter().rect(r,4,colors().input_bg,Stroke::new(1f32,colors().focus),StrokeKind::Inside);
            if shortcut.is_empty(){
                ui.painter().text(r.left_center()+vec2(12.,0.),Align2::LEFT_CENTER,
                    if current.is_empty(){"No shortcut assigned".to_string()}else{format!("Current shortcut   {current}")},
                    FontId::proportional(13.),colors().dim);
            }else{
                paint(&ui.painter_at(r),r.right_center()-vec2(12.,0.),&shortcut,false);
            }
            if let Some(message)=item.warning{
                ui.colored_label(colors().orange,message);
            }else if let Some(other)=conflict{
                ui.colored_label(colors().orange,format!("This will override {other} where both shortcuts apply."));
            }else{
                ui.weak("Backspace removes a key. Esc cancels.");
            }
            ui.horizontal(|ui|{
                if self.prefs.keymap.assigned(item.action) && action_button(ui,"Reset",false).clicked(){reset=true;}
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    ui.add_enabled_ui(valid,|ui|{if action_button(ui,"Save",true).clicked(){save=true;}});
                    if action_button(ui,"Cancel",false).clicked(){cancel=true;}
                });
            });
        });
        if !item.first{cancel|=dialog.should_close();}
        item.first=false;
        if cancel{clear_focus(ctx);return;}
        if reset || (save && valid){
            self.prefs.keymap.assign(item.action,(!reset).then_some(shortcut.as_str()));
            self.notice(if reset{"Default shortcut restored."}else{"Keyboard shortcut saved."});
            clear_focus(ctx);
        }else{self.recorder=Some(item);}
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn recorder_round_trips_new_and_conflicting_commands(){
        let mut map=keymap::Keymap::default();
        assert_eq!(map.conflict(Action::Quick,"Ctrl+S"),Some(Action::Save.info().0));
        assert!(!map.assign(Action::New,Some("a")));
        assert!(!map.assign(Action::New,Some("Ctrl+V")));
        assert!(map.assign(Action::Quick,Some("Ctrl+Alt+J")));
        let mut copy:keymap::Keymap=serde_json::from_str(&serde_json::to_string(&map).unwrap()).unwrap();
        assert_eq!(copy.label(Action::Quick),"Ctrl+Alt+J");
        assert!(matches!(copy.press(Key::J,Modifiers::CTRL|Modifiers::ALT,1.,true,false,false),keymap::Outcome::Run(Action::Quick)));
        assert!(copy.assign(Action::Quick,None));
        assert_eq!(copy.label(Action::Quick),Action::Quick.info().1);
    }
}
