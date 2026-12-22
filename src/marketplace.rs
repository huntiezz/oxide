//! Opt-in Open VSX registry. Resolve the matching release at install time.
//! Search results can point to an arbitrary platform's first published file.
use crate::packages::{self, Package};
use serde_json::Value;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use url::Url;
#[path = "market_docs.rs"]
pub mod docs;
#[path = "market_details.rs"]
mod metadata;
#[path = "market_query.rs"]
mod query;
#[path = "market_signature.rs"]
pub(crate) mod signature;
pub use metadata::{Details, details};
pub(crate) use query::valid_id;
pub use query::{CATEGORIES, Query, Scope, Sort};
use signature::{SignedVsix, receive};

type Result<T> = std::result::Result<T, String>;
const API: &str = "https://open-vsx.org/api";
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const PAGE: usize = 30;

#[derive(Clone, Debug)]
pub struct Listing {
    pub id: String,
    pub name: String,
    pub description: String,
    pub publisher: String,
    pub version: String,
    pub downloads: u64,
    pub verified: bool,
    pub rating: Option<f64>,
    pub reviews: u64,
    pub published: String,
    pub deprecated: bool,
    slug: String,
    universal: bool,
    icon_url: Option<String>,
}

fn platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "win32-x64",
        ("windows", "aarch64") => "win32-arm64",
        ("windows", "x86") => "win32-ia32",
        ("macos", "aarch64") => "darwin-arm64",
        ("macos", "x86_64") => "darwin-x64",
        ("linux", "aarch64") if cfg!(target_env = "musl") => "alpine-arm64",
        ("linux", "x86_64") if cfg!(target_env = "musl") => "alpine-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "arm") => "linux-armhf",
        _ => "universal",
    }
}

pub(crate) fn agent(seconds: u64) -> ureq::Agent {
    #[cfg(target_os = "linux")]
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(rustls::crypto::ring::default_provider().into())
        .build();
    #[cfg(not(target_os = "linux"))]
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();

    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(seconds)))
        .user_agent("Oxide")
        .build()
        .into()
}

// Never follow redirects outside the registry and its download service.
fn registry_url(s: &str) -> Result<Url> {
    let url = Url::parse(s).map_err(|_| "Invalid Open VSX URL")?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("open-vsx.org" | "openvsx.eclipsecontent.org")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return Err("Unexpected Open VSX download destination".into());
    }
    Ok(url)
}

fn fetch(client: &ureq::Agent, address: &str) -> Result<ureq::Body> {
    let mut url = registry_url(address)?;
    for _ in 0..4 {
        let response = client
            .get(url.as_str())
            .call()
            .map_err(|e| format!("Open VSX request failed. {e}"))?;
        let status = response.status();
        if status.as_u16() == 200 {
            return Ok(response.into_body());
        }
        if status.is_redirection() {
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or("Missing Open VSX redirect URL")?;
            url = registry_url(
                url.join(location)
                    .map_err(|_| "Invalid Open VSX redirect")?
                    .as_str(),
            )?;
        } else if status.as_u16() == 404 {
            return Err(format!("This version is unavailable on {}.", platform()));
        } else {
            return Err(format!("Open VSX returned HTTP {status}"));
        }
    }
    Err("Too many Open VSX redirects".into())
}

fn json(client: &ureq::Agent, address: &str) -> Result<Value> {
    let bytes = fetch(client, address)?
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|_| "Invalid Open VSX response".to_owned())
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 128
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
}
fn listing(entry: &Value) -> Option<Listing> {
    let publisher = entry["namespace"].as_str()?;
    let slug = entry["name"].as_str()?;
    let version = entry["version"].as_str()?;
    if !packages::identifier(publisher) || !packages::identifier(slug) || !valid_version(version) {
        return None;
    }
    let download = entry["files"]["download"].as_str()?;
    let prefix = format!("{API}/{publisher}/{slug}/");
    let path = download.strip_prefix(&prefix)?;
    if !path.ends_with(".vsix") {
        return None;
    }
    Some(Listing {
        id: format!("{publisher}.{slug}").to_ascii_lowercase(),
        name: entry["displayName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(slug)
            .to_owned(),
        publisher: publisher.to_owned(),
        slug: slug.to_owned(),
        version: version.to_owned(),
        description: entry["description"].as_str().unwrap_or("").to_owned(),
        downloads: entry["downloadCount"].as_u64().unwrap_or(0),
        verified: entry["verified"].as_bool().unwrap_or(false),
        rating: entry["averageRating"]
            .as_f64()
            .filter(|value| (0.0..=5.0).contains(value)),
        reviews: entry["reviewCount"].as_u64().unwrap_or(0),
        published: entry["timestamp"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(10)
            .collect(),
        deprecated: entry["deprecated"].as_bool().unwrap_or_default(),
        universal: path.starts_with(&format!("{version}/file/")) || path.starts_with("universal/"),
        icon_url: entry["files"]["icon"]
            .as_str()
            .filter(|url| {
                [".png", ".jpg", ".jpeg", ".webp", ".svg"]
                    .iter()
                    .any(|e| url.to_ascii_lowercase().ends_with(e))
                    && url.rsplit_once('/').map(|s| s.0) == download.rsplit_once('/').map(|s| s.0)
            })
            .map(str::to_owned),
    })
}

/// Fetch an icon for a visible search result. Reuse verified TLS connections
/// across workers without keeping cookies or making requests at startup.
pub fn icon(item: &Listing) -> Option<Vec<u8>> {
    static CLIENT: std::sync::LazyLock<ureq::Agent> = std::sync::LazyLock::new(|| agent(10));
    let url = item.icon_url.as_deref()?;
    let data = fetch(&CLIENT, url)
        .ok()?
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .ok()?;
    packages::art_bytes(data)
}

pub struct Page {
    pub items: Vec<Listing>,
    pub total: usize,
    pub next: Option<usize>,
}
fn parse_page(response: &Value, offset: usize) -> Result<Page> {
    let entries = response["extensions"]
        .as_array()
        .ok_or("Missing Open VSX results")?;
    let total = response["totalSize"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(entries.len());
    let consumed = entries.len().min(PAGE);
    let next = offset.saturating_add(consumed);
    Ok(Page {
        items: entries.iter().take(PAGE).filter_map(listing).collect(),
        total,
        next: (consumed > 0 && next < total).then_some(next),
    })
}
fn search_url(query: &Query, offset: usize) -> Result<Url> {
    if query.local() || query.error.is_some() {
        return Err("Use a complete Open VSX search.".into());
    }
    if let Some(id) = &query.exact {
        if !query::valid_id(id) {
            return Err("Expected a complete extension identifier.".into());
        }
        let (ns, name) = id.split_once('.').unwrap();
        return Url::parse(&format!("{API}/{ns}/{name}")).map_err(|e| e.to_string());
    }
    let mut url = Url::parse(&format!("{API}/-/search")).expect("Open VSX search URL");
    url.query_pairs_mut()
        .append_pair("query", &query.term)
        .append_pair("offset", &offset.to_string())
        .append_pair("size", &PAGE.to_string())
        .append_pair("sortBy", query.sort.key(query.term.is_empty()));
    if let Some(category) = query.category {
        url.query_pairs_mut().append_pair("category", category);
    }
    Ok(url)
}
pub fn search_page(query: &Query, offset: usize) -> Result<Page> {
    static CLIENT: std::sync::LazyLock<ureq::Agent> = std::sync::LazyLock::new(|| agent(20));
    let url = search_url(query, offset)?;
    let response = json(&CLIENT, url.as_str())?;
    if let Some(id) = &query.exact {
        let item = listing(&response)
            .filter(|p| p.id == *id)
            .ok_or("The registry did not return this extension.")?;
        return Ok(Page {
            items: vec![item],
            total: 1,
            next: None,
        });
    }
    let mut page = parse_page(&response, offset)?;
    // Open VSX relevance ranking may place a partial result first even
    // when the query is a complete publisher.extension identifier.
    if offset == 0
        && query::valid_id(&query.term)
        && let Some(n) = page
            .items
            .iter()
            .position(|p| p.id.eq_ignore_ascii_case(&query.term))
    {
        page.items[..=n].rotate_right(1);
    }
    Ok(page)
}
#[cfg(test)]
fn search(query: &str, offset: usize) -> Result<Vec<Listing>> {
    search_page(&Query::parse(query), offset).map(|p| p.items)
}

fn checked_files<'a>(
    item: &Listing,
    meta: &'a Value,
    target: &str,
) -> Result<(&'a str, Option<&'a str>)> {
    if meta["namespace"] != item.publisher
        || meta["name"] != item.slug
        || meta["version"] != item.version
        || meta["targetPlatform"] != target
    {
        return Err("Open VSX returned a different extension, version or platform".into());
    }
    let os = if target == "universal" {
        String::new()
    } else {
        format!("{target}/")
    };
    let prefix = format!(
        "{API}/{}/{}/{os}{}/file/",
        item.publisher, item.slug, item.version
    );
    let url = meta["files"]["download"]
        .as_str()
        .ok_or("No VSIX available")?;
    let file = url
        .strip_prefix(&prefix)
        .ok_or("Unexpected Open VSX file URL")?;
    if !file.ends_with(".vsix")
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+@".contains(&b))
    {
        return Err("Unexpected Open VSX filename".into());
    }
    let sha = meta["files"]["sha256"].as_str();
    if sha.is_some_and(|s| s != format!("{}.sha256", url.trim_end_matches(".vsix"))) {
        return Err("Unexpected Open VSX checksum URL".into());
    }
    Ok((url, sha))
}

fn platform_for<'a>(item: &Listing, meta: &'a Value, current: &'static str) -> Result<&'a str> {
    if meta["namespace"] != item.publisher
        || meta["name"] != item.slug
        || meta["version"] != item.version
    {
        return Err("The registry returned an unexpected release.".into());
    }
    if let Some(targets) = meta["downloads"].as_object().filter(|m| !m.is_empty()) {
        if targets.get(current).is_some_and(Value::is_string) {
            return Ok(current);
        }
        if targets.get("universal").is_some_and(Value::is_string) {
            return Ok("universal");
        }
        return Err(format!("This version is unavailable on {current}."));
    }
    Ok(if item.universal { "universal" } else { current })
}
fn release(client: &ureq::Agent, item: &Listing) -> Result<Value> {
    let metadata = format!("{API}/{}/{}/{}", item.publisher, item.slug, item.version);
    let meta = json(client, &metadata)?;
    // A publisher may ship both a universal fallback and a native server.
    // Prefer the file for this device even if search returned a different one.
    let target = platform_for(item, &meta, platform())?;
    let target_meta = if meta["targetPlatform"] == target {
        None
    } else {
        let address = format!(
            "{API}/{}/{}/{target}/{}",
            item.publisher, item.slug, item.version
        );
        Some(json(client, &address)?)
    };
    let value = target_meta.as_ref().unwrap_or(&meta);
    checked_files(item, value, target)?;
    Ok(target_meta.unwrap_or(meta))
}
impl Listing {
    pub fn versioned(&self, version: &str) -> Option<Self> {
        if !valid_version(version) {
            return None;
        }
        let mut item = self.clone();
        item.version = version.into();
        Some(item)
    }
    pub fn public_link(&self) -> String {
        format!(
            "https://open-vsx.org/extension/{}/{}",
            self.publisher, self.slug
        )
    }
}
fn download(item: &Listing) -> Result<SignedVsix> {
    let client = agent(120);
    let meta = release(&client, item)?;
    let target = meta["targetPlatform"].as_str().ok_or("Missing platform.")?;
    let (url, sha) = checked_files(item, &meta, target)?;
    let signature = signature::signature_url(&meta, url)?;
    let checksum = sha
        .map(|address| {
            fetch(&client, address)?
                .with_config()
                .limit(1024)
                .read_to_string()
                .map_err(|e| e.to_string())
        })
        .transpose()?;
    let mut body = fetch(&client, url)?;
    let archive = receive(
        body.with_config().limit(MAX_BYTES).reader(),
        checksum.as_deref(),
    )?;
    let mut proof = fetch(&client, signature)?;
    archive.verify(
        proof
            .with_config()
            .limit(signature::MAX_SIGNATURE_BYTES)
            .reader(),
    )
}

pub fn install(item: &Listing) -> Result<Package> {
    let file = download(item)?;
    packages::install_listing(file, &item.id, &item.version)
}

/// Called only after confirming the old and new version in the Extensions view.
pub fn update(item: &Listing, old: &Package) -> Result<Package> {
    if !old.owned || old.id != item.id || old.version == item.version {
        return Err("Choose a different version of the same Oxide extension.".into());
    }
    let file = download(item)?;
    packages::update_listing(file, &item.id, &item.version, old)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn invalid_rows_do_not_skip_the_next_registry_page() {
        let page = parse_page(
            &json!({"extensions":[null,{"files":{}},false],"totalSize":15}),
            5,
        )
        .unwrap();
        assert!(page.items.is_empty());
        assert_eq!(page.next, Some(8));
        let q = Query::parse("category:\"Programming Languages\" @sort:rating rust & go");
        let url = search_url(&q, 15).unwrap();
        let pairs = url
            .query_pairs()
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(pairs["category"], "Programming Languages");
        assert_eq!(pairs["sortBy"], "rating");
        assert_eq!(pairs["query"], "rust & go");
        assert_eq!(pairs["offset"], "15");
        assert!(search_url(&Query::parse("@installed private"), 0).is_err());
        assert!(search_url(&Query::parse("@enab"), 0).is_err());
    }

    #[test]
    fn chooses_device_specific_extensions_over_universal_fallbacks() {
        let row = json!({"name":"demo","namespace":"Test","version":"1.0.0",
            "downloads":{"linux-x64":"linux","win32-x64":"win","universal":"fallback"},
            "files":{"download":"https://open-vsx.org/api/Test/demo/1.0.0/file/Test.demo-1.0.0.vsix"}});
        let ext = listing(&row).unwrap();
        assert_eq!(platform_for(&ext, &row, "win32-x64").unwrap(), "win32-x64");
        assert_eq!(
            platform_for(&ext, &row, "darwin-arm64").unwrap(),
            "universal"
        );
        assert!(ext.versioned("3.4.0-alpha.1").is_some());
        assert!(ext.versioned("malformed/../latest").is_none());
        assert!(platform_for(&ext, &json!({}), "win32-x64").is_err());
    }

    #[test]
    #[ignore = "Read-only Open VSX metadata and documentation requests"]
    fn live_details_category_sort_and_explicit_version() {
        let page = search_page(&Query::parse("@id:usernamehw.errorlens"), 0).unwrap();
        assert_eq!(page.total, 1);
        let item = &page.items[0];
        let docs = details(item).unwrap();
        assert!(!docs.readme.unwrap_or_default().is_empty());
        assert!(!docs.versions.is_empty());
        assert!(docs.features.iter().any(|k| k == "commands"));
        let other = docs.versions.iter().find(|v| *v != &item.version).unwrap();
        let exact = release(&agent(15), &item.versioned(other).unwrap()).unwrap();
        assert_eq!(exact["version"], *other);
        let q = Query::parse("category:Themes @sort:installs");
        let first = search_page(&q, 0).unwrap();
        let next = search_page(&q, first.next.unwrap()).unwrap();
        assert!(first.total > 30 && !first.items.is_empty() && !next.items.is_empty());
        assert_ne!(first.items[0].id, next.items[0].id);
        let page = search_page(&Query::parse("@id:ms-python.python"), 0).unwrap();
        let meta = release(&agent(20), &page.items[0]).unwrap();
        assert!(meta["targetPlatform"] == "universal" || meta["targetPlatform"] == platform());
    }

    #[test]
    fn checks_identity_and_platform_instead_of_trusting_first_search_link() {
        let mut row = json!({
            "name":"demo","displayName":"Example","namespace":"Test","version":"1.0.0",
            "files":{"download":"https://open-vsx.org/api/Test/demo/darwin-arm64/1.0.0/file/Test.demo-1.0.0@darwin-arm64.vsix"}
        });
        let item = listing(&row).unwrap();
        assert_eq!(item.id, "test.demo");
        assert!(!item.universal);
        row["targetPlatform"] = json!("win32-x64");
        assert!(checked_files(&item, &row, "win32-x64").is_err());
        row["files"]["download"] = json!(
            "https://open-vsx.org/api/Test/demo/win32-x64/1.0.0/file/Test.demo-1.0.0@win32-x64.vsix"
        );
        assert!(checked_files(&item, &row, "win32-x64").is_ok());
        row["version"] = json!("2.0.0");
        assert!(checked_files(&item, &row, "win32-x64").is_err());
        row["namespace"] = json!("../other");
        assert!(listing(&row).is_none());
    }

    #[test]
    fn rejects_wrong_download_hosts_and_bad_checksum() {
        for url in [
            "http://open-vsx.org/",
            "https://open-vsx.org.example.com",
            "https://a@open-vsx.org/",
            "https://open-vsx.org:8000",
        ] {
            assert!(registry_url(url).is_err());
        }
        assert!(registry_url("https://openvsx.eclipsecontent.org/demo").is_ok());
        assert!(receive(&b"abc"[..], Some("wrong")).is_err());
    }

    #[test]
    #[ignore = "Uses Open VSX to download a small extension in a temporary folder"]
    fn live_registry_search_and_disabled_install() {
        let results = search("usernamehw.errorlens", 0).unwrap();
        let item = results
            .iter()
            .find(|r| r.id == "usernamehw.errorlens")
            .unwrap();
        assert!(item.universal);
        assert!(icon(item).is_some());
        let file = download(item).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let package =
            packages::install_fixture(temp.path(), file, &item.id, &item.version).unwrap();
        assert_eq!(item.id, package.id);
        assert!(package.owned && !package.enabled && package.main.is_some() && package.signed);
    }
}
