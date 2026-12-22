//! Resolve required extensions once per discovery, after per-window CLI
//! exclusions. Grants stay independent so a temporary exclusion, failed
//! update or missing dependency cannot erase another extension's approval.
use super::Package;
use std::collections::HashMap;

fn eligible(packages: &[Package], exclude: Option<&str>) -> Vec<bool> {
    let active = packages
        .iter()
        .enumerate()
        .filter(|(_, pkg)| pkg.enabled && Some(pkg.id.as_str()) != exclude)
        .map(|(index, pkg)| (pkg.id.as_str(), index))
        .collect::<HashMap<_, _>>();
    // Visit each edge at most once. Dependencies absent from the active set
    // and cycles never resolve. Extension packs only suggest optional installs.
    let mut dependents = vec![Vec::new(); packages.len()];
    let mut remaining = vec![0usize; packages.len()];
    let mut ready = Vec::new();
    for &index in active.values() {
        let dependencies = &packages[index].dependencies;
        if dependencies.is_empty() {
            ready.push(index);
        }
        remaining[index] = dependencies.len();
        for id in dependencies {
            if let Some(&dependency) = active.get(id.as_str()) {
                dependents[dependency].push(index);
            }
        }
    }
    let mut valid = vec![false; packages.len()];
    while let Some(index) = ready.pop() {
        valid[index] = true;
        for &dependent in &dependents[index] {
            remaining[dependent] -= 1;
            if remaining[dependent] == 0 {
                ready.push(dependent);
            }
        }
    }
    valid
}

pub(super) fn apply(packages: &mut [Package]) {
    let active = eligible(packages, None);
    for (pkg, enabled) in packages.iter_mut().zip(active) {
        pkg.paused = pkg.enabled && !enabled;
        pkg.enabled = enabled;
    }
}

pub(crate) fn paused_by<'a>(packages: &'a [Package], id: &str) -> Vec<&'a str> {
    if !packages
        .iter()
        .any(|pkg| pkg.enabled && pkg.dependencies.iter().any(|dep| dep == id))
    {
        return vec![];
    }
    packages
        .iter()
        .zip(eligible(packages, Some(id)))
        .filter(|(pkg, remains)| pkg.enabled && pkg.id != id && !remains)
        .map(|(pkg, _)| pkg.id.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::{self, RECEIPT, Store, receipt};
    use serde_json::json;
    use std::{fs, path::Path};

    fn add(store: &Store, name: &str, required: &[&str], pack: &[&str]) {
        let id = format!("demo.{name}");
        let path = store.oxide.join(&id);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("package.json"),
            json!({
                "publisher":"demo","name":name,"version":"1.0.0",
                "extensionDependencies":required,"extensionPack":pack,
            })
            .to_string(),
        )
        .unwrap();
        fs::write(path.join(RECEIPT), receipt(&id, "1.0.0", false)).unwrap();
        let package = Package::parse(&path, true).unwrap();
        store.set_enabled(&package, true).unwrap();
    }
    fn fixture(root: &Path) -> Store {
        let store = Store {
            oxide: root.join("extensions"),
            vscode: root.join("external"),
        };
        add(&store, "base", &[], &[]);
        add(&store, "middle", &["DEMO.base"], &[]);
        add(&store, "top", &["demo.middle", "demo.base"], &[]);
        add(&store, "optional", &[], &["demo.base"]);
        store
    }
    fn package<'a>(packages: &'a [Package], id: &str) -> &'a Package {
        packages.iter().find(|p| p.id == id).unwrap()
    }

    #[test]
    fn cycles_and_missing_dependencies_pause_only_the_required_chain() {
        let dir = tempfile::tempdir().unwrap();
        let store = fixture(dir.path());
        add(&store, "a", &["demo.b"], &[]);
        add(&store, "b", &["demo.a"], &[]);
        add(&store, "dependent", &["demo.b"], &[]);
        let mut installed = store.discover();
        apply(&mut installed);
        assert_eq!(
            paused_by(&installed, "demo.base"),
            ["demo.middle", "demo.top"]
        );
        for id in ["demo.a", "demo.b", "demo.dependent"] {
            let p = package(&installed, id);
            assert!(p.paused && !p.enabled);
        }
        store.uninstall(package(&installed, "demo.base")).unwrap();
        let mut remaining = store.discover();
        apply(&mut remaining);
        assert!(package(&remaining, "demo.optional").enabled);
        assert!(package(&remaining, "demo.top").paused);
        assert!(package(&remaining, "demo.middle").paused);
        add(&store, "base", &[], &[]);
        let mut restored = store.discover();
        apply(&mut restored);
        assert!(package(&restored, "demo.top").enabled);
    }

    #[test]
    fn profile_grants_and_cli_filters() {
        // The global profile is deliberately initialized exactly once.
        // Run each startup in a separate test process and a fresh directory.
        const MODE: &str = "OXIDE_TEST_DEPENDENCY_CLI";
        if let Ok(mode) = std::env::var(MODE) {
            let dir = tempfile::tempdir().unwrap();
            let store = fixture(dir.path());
            let mut args = vec![
                "--extensions-dir".into(),
                store.oxide.clone().into_os_string(),
            ];
            match mode.as_str() {
                "one" => args.extend(["--disable-extension".into(), "DEMO.base".into()]),
                "all" => args.push("--disable-extensions".into()),
                "normal" => {}
                _ => panic!("Unexpected test mode"),
            }
            crate::cli::start(args).unwrap();
            let installed = packages::discover();
            let base = package(&installed, "demo.base");
            let top = package(&installed, "demo.top");
            assert_eq!(base.enabled, mode == "normal");
            assert_eq!(top.enabled, mode == "normal");
            assert_eq!(top.paused, mode == "one");
            assert_eq!(package(&installed, "demo.optional").enabled, mode != "all");
            if mode != "normal" {
                assert!(packages::set_enabled(base, true).is_err());
            }
            assert!(store.discover().iter().all(|p| p.enabled));
            println!("verified-{mode}");
            return;
        }
        for mode in ["one", "all", "normal"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "packages::dependency::tests::profile_grants_and_cli_filters",
                    "--nocapture",
                ])
                .env(MODE, mode)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains(&format!("verified-{mode}")),
                "{stdout} {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
