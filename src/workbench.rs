//! Launch the optional upstream extension host in its own application profile.
//! The binary must be supplied with the editor or selected outside the workspace.
use super::*;
use std::process::Command;

fn installed() -> Option<PathBuf> {
    if let Some(exe) = std::env::var_os("OXIDE_WORKBENCH_BINARY").map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file()) {
        return Some(exe);
    }
    let exe=std::env::current_exe().ok()?;
    let base=exe.parent()?;
    #[cfg(target_os = "windows")]
    let rel="workbench/Oxide Workbench.exe";
    #[cfg(target_os = "macos")]
    let rel="workbench/Oxide Workbench.app/Contents/MacOS/Oxide Workbench";
    #[cfg(not(any(target_os = "windows",target_os = "macos")))]
    let rel="workbench/oxide-workbench";
    #[cfg(target_os = "macos")]
    if base.ends_with("Contents/MacOS") &&
        let Some(p)=base.ancestors().nth(3).and_then(|b| lsp::installed_file(b,rel)) {
        return Some(p);
    }
    lsp::installed_file(base,rel)
}
impl App {
    pub fn extension_workbench(&mut self,ctx:&Context) {
        let Some(binary)=installed() else {
            let choice=rfd::MessageDialog::new()
                .set_title("Oxide Workbench")
                .set_description("The optional Code – OSS workbench supports extensions that require the full upstream API, webviews and debugging. It has a separate profile.\n\nExtract its workbench folder beside the Oxide executable, or set OXIDE_WORKBENCH_BINARY to its full path.")
                .set_buttons(rfd::MessageButtons::OkCancelCustom("Get Workbench".into(),"Cancel".into())).show();
            if matches!(choice,rfd::MessageDialogResult::Custom(ref s) if s=="Get Workbench") {
                ctx.open_url(egui::OpenUrl::new_tab("https://github.com/huntiezz/oxide/releases/latest"));
            }
            return;
        };
        if !self.welcome && self.doc().dirty() {
            let response=rfd::MessageDialog::new().set_title("Open in Oxide Workbench")
                .set_description("Save this editor before switching? The workbench opens its own copy from disk.")
                .set_buttons(rfd::MessageButtons::YesNoCancel).show();
            match response {
                rfd::MessageDialogResult::Yes => if !self.save_doc(self.current(),false){return;},
                rfd::MessageDialogResult::No => (),
                _=>return,
            }
        }
        let mut cmd=Command::new(&binary);
        cmd.args(["--disable-telemetry","--disable-crash-reporter","--disable-updates","--reuse-window"]);
        if let Some(dir)=binary.parent() {cmd.current_dir(dir);}
        if let Ok(native)=std::env::current_exe(){cmd.env("OXIDE_NATIVE_BINARY",native);}
        cmd.env_remove("ELECTRON_RUN_AS_NODE").env_remove("NODE_OPTIONS").env("DO_NOT_TRACK","1");
        if let Some(file)=&self.project.workspace.file {
            cmd.arg(file);
        }else if self.has_folder{
            for folder in self.project.folders(){cmd.arg(&folder.path);}
        }
        if !self.welcome && self.extensions.selected.is_none() && let Some(file)=&self.doc().path {
            let doc=self.doc();
            let (r,_)=doc.b.row_col(doc.b.primary().head);
            let col=doc.b.rope.char_to_utf16_cu(doc.b.primary().head)
                -doc.b.rope.char_to_utf16_cu(doc.b.rope.line_to_char(r));
            let mut item=file.as_os_str().to_os_string();
            item.push(format!(":{}:{}",r+1,col+1));
            cmd.arg("--goto").arg(item);
        }
        match cmd.spawn(){
            Ok(mut child)=>{
                std::thread::spawn(move||{let _=child.wait();});
                self.notice("Opened Oxide Workbench.");
            }
            Err(e)=>self.notice(format!("Workbench launch failed. {e}")),
        }
    }
}
