//! Fetch documentation only for a selected Open VSX entry. Every file
//! URL must match the validated release URL up to the final file name.
use super::docs::Document;
use super::*;

#[derive(Default, Debug)]
pub struct Details {
    pub readme: Option<Document>,
    pub changelog: Option<Document>,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    pub dependencies: Vec<String>,
    pub pack: Vec<String>,
    pub versions: Vec<String>,
    pub engine: String,
    pub license: String,
    pub target: String,
    pub size: u64,
    pub features: Vec<String>,
    pub commands: Vec<(String, String)>,
    pub languages: Vec<String>,
    pub activation: Vec<String>,
}

fn documented_id(v: &Value) -> Option<String> {
    let id =
        format!("{}.{}", v["namespace"].as_str()?, v["extension"].as_str()?).to_ascii_lowercase();
    query::valid_id(&id).then_some(id)
}
fn doc_url<'a>(meta: &'a Value, key: &str) -> Option<&'a str> {
    let src = meta["files"][key].as_str()?;
    let download = meta["files"]["download"].as_str()?;
    let (parent, leaf) = src.rsplit_once('/')?;
    if parent != download.rsplit_once('/')?.0
        || leaf.is_empty()
        || leaf.starts_with('.')
        || !leaf
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    {
        return None;
    }
    match key {
        "manifest" if leaf.eq_ignore_ascii_case("package.json") => Some(src),
        "changelog" | "readme" if leaf.to_ascii_lowercase().ends_with(".md") => Some(src),
        _ => None,
    }
}
fn text(client: &ureq::Agent, meta: &Value, key: &str, limit: u64) -> Option<String> {
    let url = doc_url(meta, key)?;
    let bytes = fetch(client, url)
        .ok()?
        .with_config()
        .limit(limit)
        .read_to_vec()
        .ok()?;
    let s = String::from_utf8(bytes).ok()?;
    if s.contains('\0') {
        return None;
    }
    Some(s.trim_start_matches('\u{feff}').to_owned())
}
fn sorted_versions(m: &Value) -> Vec<String> {
    let Some(map) = m["allVersions"].as_object() else {
        return vec![];
    };
    let mut list = map
        .keys()
        .filter(|v| valid_version(v))
        .cloned()
        .collect::<Vec<_>>();
    list.sort_by_cached_key(|s| {
        let mut parts = s
            .split(['.', '-', '+'])
            .map(|p| p.parse::<u64>().unwrap_or(0));
        std::cmp::Reverse((
            parts.next(),
            parts.next(),
            parts.next(),
            !s.contains('-'),
            parts.next(),
            s.clone(),
        ))
    });
    list.truncate(256);
    list
}
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(128)
        .map(|s| s.chars().take(180).collect())
        .collect()
}
fn manifest_info(item: &Listing, manifest: &Value, details: &mut Details) {
    if !manifest["publisher"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(&item.publisher))
        || !manifest["name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(&item.slug))
        || manifest["version"] != item.version
    {
        return;
    }
    let c = &manifest["contributes"];
    details.features = c
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .take(128)
        .cloned()
        .collect();
    details.commands = c["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["command"].as_str()?.to_owned();
            let name = row["title"]
                .as_str()
                .filter(|s| !s.starts_with('%'))
                .unwrap_or(&id)
                .to_owned();
            Some((id, name))
        })
        .take(256)
        .collect();
    details.languages = c["languages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["id"].as_str().map(str::to_owned))
        .take(128)
        .collect();
    details.activation = strings(&manifest["activationEvents"]);
}
impl Details {
    pub fn from_local(p: &Package) -> Self {
        Self {
            readme: packages::readme(p).map(Document::parse),
            changelog: packages::changelog(p).map(Document::parse),
            categories: p.categories.clone(),
            tags: p.tags.clone(),
            dependencies: p.dependencies.clone(),
            pack: p.pack.clone(),
            engine: p.engine.clone(),
            license: p.license.clone(),
            features: p.features.clone(),
            commands: p.commands.clone(),
            languages: p.languages.clone(),
            activation: p.activation.clone(),
            ..Self::default()
        }
    }
}
pub fn details(item: &Listing) -> Result<Details> {
    let client = agent(14);
    let meta = release(&client, item)?;
    let target = meta["targetPlatform"]
        .as_str()
        .ok_or("Missing release platform.")?;
    let ids = |key: &str| {
        meta[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(documented_id)
            .take(200)
            .collect()
    };
    let mut details = Details {
        categories: strings(&meta["categories"]),
        tags: strings(&meta["tags"])
            .into_iter()
            .filter(|s| !s.starts_with("__"))
            .collect(),
        dependencies: ids("dependencies"),
        pack: ids("bundledExtensions"),
        versions: sorted_versions(&meta),
        engine: meta["engines"]["vscode"]
            .as_str()
            .unwrap_or_default()
            .into(),
        license: meta["license"].as_str().unwrap_or_default().into(),
        target: target.into(),
        size: meta["downloadSizes"][target].as_u64().unwrap_or(0),
        ..Default::default()
    };
    // These are optional resources. An oversized changelog or missing
    // package.json must not hide a valid listing or its install action.
    std::thread::scope(|s| {
        let readme = s.spawn(|| text(&client, &meta, "readme", 1024 * 1024));
        let changelog = s.spawn(|| text(&client, &meta, "changelog", 512 * 1024));
        if let Some(raw) = text(&client, &meta, "manifest", 1024 * 1024)
            && let Ok(manifest) = serde_json::from_str::<Value>(&raw)
        {
            manifest_info(item, &manifest, &mut details);
        }
        details.readme = readme.join().unwrap_or_default().map(Document::parse);
        details.changelog = changelog.join().unwrap_or_default().map(Document::parse);
    });
    Ok(details)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn readme_and_versions_are_release_scoped() {
        let mut v = json!({"files":{"download":"https://open-vsx.org/api/foo/demo/2.0.0/file/demo.vsix",
            "readme":"https://open-vsx.org/api/foo/demo/2.0.0/file/readme.md"},
            "allVersions":{"latest":1,"2.0.0":1,"1.7.0":1,"1.12.0":1,"2.0.0-beta.3":1,
            "2/other":1,"2.0.0?":1}});
        assert!(doc_url(&v, "readme").is_some());
        assert_eq!(
            sorted_versions(&v),
            ["2.0.0", "2.0.0-beta.3", "1.12.0", "1.7.0"]
        );
        for url in [
            "https://example.org/readme.md",
            "https://open-vsx.org/api/foo/demo/2.0.0/file/../test.md",
            "https://open-vsx.org/api/foo/demo/2.0.0/file/test.html",
            "https://open-vsx.org/api/foo/demo/1.0.0/file/readme.md",
        ] {
            v["files"]["readme"] = json!(url);
            assert!(doc_url(&v, "readme").is_none());
        }
    }
}
