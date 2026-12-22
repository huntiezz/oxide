//! Workspace boundary for the workbench, extension host and trust dialog.
use super::*;
use project::{Folder, Workspace};
use serde_json::{Value, json};

pub fn is_workspace_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("code-workspace"))
}
pub fn trusted(w: &Workspace) -> bool {
    !w.folders.is_empty() && w.folders.iter().all(|f| shell::is_trusted(&f.path))
}
pub fn descriptor(w: &Workspace) -> Value {
    json!({"op":"folders","folders":w.folders.iter()
        .map(|f|json!({"path":f.path,"name":f.name})).collect::<Vec<_>>(),
        "workspaceFile":w.file})
}
pub fn proposed(w: &Workspace, request: &Value) -> Result<Workspace, String> {
    let index = |field: &str| {
        request[field]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("Invalid folder index.")
    };
    let mut next = w.clone();
    let mut folders = vec![];
    for value in request["folders"]
        .as_array()
        .ok_or("Missing folder list.")?
    {
        let path = PathBuf::from(value["path"].as_str().ok_or("Missing folder path.")?);
        if !path.is_absolute() {
            return Err("Expected an absolute workspace path.".into());
        }
        let name = if value["name"].is_null() {
            None
        } else {
            Some(
                value["name"]
                    .as_str()
                    .ok_or("Invalid folder name.")?
                    .to_owned(),
            )
        };
        folders.push(Folder::new(path, name)?);
    }
    next.replace_folders(index("start")?, index("deleteCount")?, folders)?;
    if next.folders.is_empty() {
        return Err("An extension needs at least one folder.".into());
    }
    Ok(next)
}
impl App {
    pub fn workspace_name(&self) -> String {
        if let Some(path) = &self.project.workspace.file {
            format!(
                "{} (Workspace)",
                path.file_stem().unwrap_or_default().to_string_lossy()
            )
        } else if self.project.folders().len() > 1 {
            "Untitled (Workspace)".into()
        } else if self.has_folder {
            name(&self.project.root)
        } else {
            "Search".into()
        }
    }
    fn recent_workspace(&mut self, path: PathBuf) {
        if crate::cli::profile().skip_recent {
            return;
        }
        self.prefs.recent.retain(|p| p != &path);
        self.prefs.recent.insert(0, path);
        self.prefs.recent.truncate(12);
    }
    fn workspace_path_not_dirty(&self, path: &Path) -> Result<(), String> {
        if self.docs.iter().any(|d| {
            d.dirty() && d.path.as_deref().is_some_and(|other| {
                other == path
                    || matches!((other.canonicalize(),path.canonicalize()),(Ok(a),Ok(b)) if a==b)
            })
        }) {
            Err("Save the open workspace file before changing its folders.".into())
        } else {
            Ok(())
        }
    }
    pub fn save_workspace_as(&mut self) -> Result<(), String> {
        let dialog = rfd::FileDialog::new()
            .set_title("Save Workspace As")
            .add_filter("Code Workspace", &["code-workspace"])
            .set_directory(&self.project.root);
        let Some(mut file) = dialog.save_file() else {
            return Ok(());
        };
        if file.extension().is_none() {
            file.set_extension("code-workspace");
            if file.exists() {
                return Err("Choose the existing file by name to confirm replacement.".into());
            }
        }
        self.workspace_path_not_dirty(&file)?;
        self.project.workspace.save_as(&file)?;
        self.recent_workspace(file);
        self.extensions.send(descriptor(&self.project.workspace));
        self.notice(format!("Saved {}", self.workspace_name()));
        Ok(())
    }
    pub fn choose_workspace(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open Workspace from File")
            .add_filter("Code Workspace", &["code-workspace"])
            .set_directory(&self.project.root)
            .pick_file()
        {
            self.open_folder(path);
        }
    }
    pub fn add_folder(&mut self) -> Result<(), String> {
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Add Folder to Workspace")
            .set_directory(&self.project.root)
            .pick_folders()
        {
            let mut workspace = self.project.workspace.clone();
            for p in paths {
                workspace.add_folder(p)?;
            }
            self.apply_workspace(workspace)?;
            self.side(Side::Explorer);
        }
        Ok(())
    }
    pub fn apply_workspace(&mut self, mut workspace: Workspace) -> Result<(), String> {
        if let Some(path) = &workspace.file {
            self.workspace_path_not_dirty(path)?;
            workspace.save()?;
        }
        self.install_workspace(workspace, false);
        Ok(())
    }
    pub fn install_workspace(&mut self, w: Workspace, replace: bool) {
        let previously_trusted = self.trusted;
        let old = &self.project.workspace;
        // An open folder retains its trust on reorder. A newly added path
        // has to be trusted independently, even when another root is trusted.
        let new_trust = if replace {
            trusted(&w)
        } else {
            !w.folders.is_empty()
                && w.folders.iter().all(|f| {
                    if old
                        .folders
                        .iter()
                        .any(|o| o.path == f.path && old.root_for(&o.path).is_some())
                    {
                        previously_trusted
                    } else {
                        shell::is_trusted(&f.path)
                    }
                })
        };
        let primary_changed = self.project.root != w.primary();
        let restart = replace || primary_changed || !new_trust || !previously_trusted;
        self.reset_tools();
        self.agents = Default::default();
        self.debug = Default::default();
        self.testing = Default::default();
        self.notebooks = Default::default();
        if restart {
            if !self.has_folder || replace {
                for d in &mut self.docs {
                    if d.path.is_none() && !d.b.is_empty() {
                        d.uri = None;
                    }
                }
            }
            self.extensions.stop();
            self.terminal = Default::default();
            self.terminal_open = false;
            self.panel = Default::default();
            self.expanded.clear();
        } else {
            self.extensions.update_roots(&w);
        }
        self.task.clear();
        self.task_root = None;
        self.tasks.clear();
        self.scm = scm::State::default();
        self.git_view = None;
        self.review = None;
        self.multiple = None;
        self.search_view = Default::default();
        self.trusted = new_trust;
        self.has_folder = !w.folders.is_empty();
        self.banner = !new_trust;
        self.trust_dialog = false;
        if let Some(path) = w
            .file
            .clone()
            .or_else(|| w.folders.first().map(|f| f.path.clone()))
        {
            self.recent_workspace(path);
        }
        for f in &w.folders {
            if replace || !self.project.folders().iter().any(|p| p.path == f.path) {
                self.expanded.insert(f.path.clone());
            }
        }
        self.expanded
            .retain(|p| w.folders.iter().any(|f| p.starts_with(&f.path)));
        self.project = Project::from_workspace(w, new_trust);
        if replace {
            self.side(Side::Explorer);
        }
    }
}
