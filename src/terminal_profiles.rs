//! Explicit terminal profile choices. Resolve absolute installed programs
//! only when the picker is opened, outside the editor's hot render path.
use super::*;

struct Profile {
    title: &'static str,
    label: &'static str,
    executable: PathBuf,
    args: &'static [&'static str],
}
impl Profile {
    fn available(&self) -> bool {
        if !self.executable.is_absolute() || !self.executable.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            self.executable
                .metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(windows)]
        {
            self.executable
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        }
    }
    fn command(&self) -> CommandBuilder {
        let mut cmd = CommandBuilder::new(&self.executable);
        cmd.args(self.args);
        cmd.env("POWERSHELL_TELEMETRY_OPTOUT", "1");
        cmd
    }
}
#[cfg(windows)]
fn choices() -> Vec<Profile> {
    let windows =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32");
    let programs = PathBuf::from(
        std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into()),
    );
    let profiles = [
        Profile {
            title: "PowerShell",
            label: "pwsh",
            executable: programs.join("PowerShell/7/pwsh.exe"),
            args: &["-NoLogo", "-NoProfile"],
        },
        Profile {
            title: "Windows PowerShell",
            label: "powershell",
            executable: windows.join("WindowsPowerShell/v1.0/powershell.exe"),
            args: &["-NoLogo", "-NoProfile"],
        },
        Profile {
            title: "Command Prompt",
            label: "cmd",
            executable: windows.join("cmd.exe"),
            args: &["/d"],
        },
        Profile {
            title: "Git Bash",
            label: "bash",
            executable: programs.join("Git/bin/bash.exe"),
            args: &["--noprofile", "--norc", "-i"],
        },
    ];
    profiles.into_iter().filter(Profile::available).collect()
}
#[cfg(unix)]
fn choices() -> Vec<Profile> {
    let profiles = [
        Profile {
            title: "Bash",
            label: "bash",
            executable: "/bin/bash".into(),
            args: &["-i"],
        },
        Profile {
            title: "Zsh",
            label: "zsh",
            executable: "/bin/zsh".into(),
            args: &["-i"],
        },
        Profile {
            title: "Fish",
            label: "fish",
            executable: "/usr/bin/fish".into(),
            args: &["-i"],
        },
        Profile {
            title: "POSIX shell",
            label: "sh",
            executable: "/bin/sh".into(),
            args: &["-i"],
        },
    ];
    profiles.into_iter().filter(Profile::available).collect()
}
impl TerminalPanel {
    pub(crate) fn profile_picker(&mut self, ui: &mut Ui, cwd: &Path) {
        let profiles = choices();
        if profiles.is_empty() {
            return;
        }
        ui.separator();
        for profile in profiles {
            if ui
                .button(profile.title)
                .on_hover_text(profile.executable.display().to_string())
                .clicked()
            {
                if self.sessions.len() < 64 {
                    let size = self
                        .sessions
                        .get(self.active)
                        .map_or_else(PtySize::default, |s| s.size);
                    self.active = self.sessions.len();
                    self.sessions.push(Session::launch(
                        ui.ctx().clone(),
                        size,
                        cwd.to_owned(),
                        profile.label.into(),
                        profile.command(),
                    ));
                    self.focus();
                }
                ui.close();
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_only_absolute_executable_profiles_without_launching_them() {
        let profiles = choices();
        assert!(!profiles.is_empty());
        for profile in profiles {
            let command = profile.command();
            let argv = command.get_argv();
            assert!(Path::new(&argv[0]).is_absolute());
            assert!(profile.available());
            assert_eq!(argv.len(), profile.args.len() + 1);
        }
    }
}
