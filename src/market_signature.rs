//! Open VSX verification follows eclipse-openvsx/openvsx, CLI 1.5.0
//! (cli/src/verify-signature.ts). Ed25519 covers the original VSIX bytes.
//! The companion manifest is reconciled in the staging pass, including files
//! outside extension/. A package never publishes until both checks succeed.
use super::{MAX_BYTES, Result};
use base64::prelude::{BASE64_STANDARD, Engine};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

pub(super) const MAX_SIGNATURE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_MANIFEST: u64 = 64 * 1024 * 1024;
const KEY_URL: &str = "https://open-vsx.org/api/-/public-key/14ccb407-4e79-41ed-be5a-6d608325c45a";
// Raw Ed25519 key exported from the registry SPKI. Pinned to the
// validated PEM bytes (SHA-256 ef5759c51be559f00443ab7d568d26304430bdd422592bfa63e6ac584bfe983b).
// The release metadata must identify this key and cannot supply a new one.
const PUBLIC_KEY: [u8; 32] = [
    141, 239, 175, 1, 164, 146, 215, 49, 213, 229, 97, 194, 37, 38, 185, 81, 123, 241, 70, 142,
    190, 201, 234, 196, 83, 114, 4, 154, 219, 132, 184, 94,
];
pub(crate) const RECEIPT: &str = "open-vsx:14ccb407-4e79-41ed-be5a-6d608325c45a";

pub(super) fn signature_url<'a>(meta: &'a Value, vsix: &str) -> Result<&'a str> {
    let files = &meta["files"];
    let url = files["signature"]
        .as_str()
        .ok_or("This release has no Open VSX signature.")?;
    if files["publicKey"].as_str() != Some(KEY_URL) {
        return Err("The release does not use a trusted Open VSX signing key.".into());
    }
    if url.strip_suffix(".sigzip") != vsix.strip_suffix(".vsix") || !vsix.ends_with(".vsix") {
        return Err("The signature does not belong to this Open VSX release.".into());
    }
    Ok(url)
}

fn bounded(source: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Extension package or signature exceeds the size limit.".into());
    }
    Ok(bytes)
}
#[derive(Deserialize)]
struct Digests {
    sha256: String,
}
#[derive(Deserialize)]
struct Record {
    size: Option<u64>,
    digests: Digests,
}
impl Record {
    fn matches(&self, n: u64, hash: &[u8]) -> bool {
        self.size.is_none_or(|size| size == n)
            && self.digests.sha256 == BASE64_STANDARD.encode(hash)
    }
}
#[derive(Deserialize)]
struct Manifest {
    package: Record,
    entries: HashMap<String, Record>,
}
pub(crate) struct EntryHashes(HashMap<String, Record>);
impl EntryHashes {
    /// Hash while extracting. Never decompress the entire package a second time.
    pub(crate) fn copy(
        &mut self,
        name: &str,
        mut source: impl Read,
        mut target: impl Write,
    ) -> Result<u64> {
        let key = BASE64_STANDARD.encode(name.as_bytes());
        let Some(record) = self.0.remove(&key) else {
            return Err("An archive entry is absent from the Open VSX manifest.".into());
        };
        let mut hash = Sha256::new();
        let mut total = 0;
        let mut chunk = [0; 32 * 1024];
        loop {
            let n = source.read(&mut chunk).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hash.update(&chunk[..n]);
            target.write_all(&chunk[..n]).map_err(|e| e.to_string())?;
            total += n as u64;
        }
        if !record.matches(total, &hash.finalize()) {
            return Err("A VSIX entry does not match the Open VSX signature manifest.".into());
        }
        Ok(total)
    }
    pub(crate) fn finish(self) -> Result<()> {
        if !self.0.is_empty() {
            return Err("The Open VSX manifest lists files missing from the VSIX.".into());
        }
        Ok(())
    }
}
pub(super) struct Download {
    bytes: Vec<u8>,
    digest: [u8; 32],
}
pub(super) fn receive(source: impl Read, checksum: Option<&str>) -> Result<Download> {
    let bytes = bounded(source, MAX_BYTES)?;
    let digest = Sha256::digest(&bytes);
    if let Some(expected) = checksum {
        use std::fmt::Write as _;
        let mut actual = String::with_capacity(64);
        for byte in &digest {
            write!(&mut actual, "{byte:02x}").expect("write to string");
        }
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            return Err("Open VSX checksum mismatch. The extension was not installed.".into());
        }
    }
    Ok(Download {
        bytes,
        digest: digest.into(),
    })
}
pub(crate) struct SignedVsix {
    bytes: Vec<u8>,
    entries: EntryHashes,
}
impl SignedVsix {
    pub(crate) fn local(package: impl Read, proof: impl Read) -> Result<Self> {
        receive(package, None)?.verify(proof)
    }
    pub(crate) fn into_parts(self) -> (Cursor<Vec<u8>>, EntryHashes) {
        (Cursor::new(self.bytes), self.entries)
    }
}
impl Download {
    pub(super) fn verify(self, proof: impl Read) -> Result<SignedVsix> {
        let bytes = bounded(proof, MAX_SIGNATURE_BYTES)?;
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|_| "Invalid Open VSX signature archive.")?;
        if archive.len() > 16 || archive.has_overlapping_entries().unwrap_or(true) {
            return Err("Invalid signature archive layout.".into());
        }
        let (mut signature, mut manifest) = (None, None);
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|_| "Could not read the Open VSX signature.")?;
            if entry.encrypted() || entry.is_symlink() || entry.is_dir() {
                return Err("Unsupported signature archive entry.".into());
            }
            let name = entry
                .name()
                .map_err(|_| "Unreadable signature entry name.")?
                .to_string();
            match name.as_str() {
                ".signature.sig" if signature.is_none() && entry.size() == 64 => {
                    signature = Some(bounded(entry, 64)?)
                }
                ".signature.manifest"
                    if manifest.is_none() && (1..=MAX_MANIFEST).contains(&entry.size()) =>
                {
                    manifest = Some(bounded(entry, MAX_MANIFEST)?)
                }
                // Open VSX supplies a compatibility placeholder for Microsoft's signature.
                ".signature.p7s" => {}
                _ => return Err("Unexpected entry in the Open VSX signature archive.".into()),
            }
        }
        let signature = signature.ok_or("Missing Open VSX signature.")?;
        UnparsedPublicKey::new(&ED25519, &PUBLIC_KEY)
            .verify(&self.bytes, &signature)
            .map_err(|_| "The Open VSX signature is invalid. The extension was not installed.")?;
        let document = manifest.ok_or("Missing Open VSX signature manifest.")?;
        let manifest: Manifest = serde_json::from_slice(&document)
            .map_err(|_| "Invalid Open VSX signature manifest.")?;
        if manifest.entries.len() > 50_000
            || !manifest
                .package
                .matches(self.bytes.len() as u64, &self.digest)
        {
            return Err("The Open VSX signature manifest does not describe this VSIX.".into());
        }
        Ok(SignedVsix {
            bytes: self.bytes,
            entries: EntryHashes(manifest.entries),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{marketplace, packages};
    use serde_json::json;
    use zip::write::{SimpleFileOptions, ZipWriter};
    fn archive(signature: &[u8], manifest: &Value) -> Vec<u8> {
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        archive
            .start_file(".signature.sig", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(signature).unwrap();
        archive
            .start_file(".signature.manifest", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(manifest.to_string().as_bytes()).unwrap();
        archive.finish().unwrap().into_inner()
    }
    #[test]
    fn registry_metadata_must_point_to_pinned_key_and_exact_release_sidecar() {
        let url = "https://open-vsx.org/api/foo/demo/1.0.0/file/foo.demo-1.0.0.vsix";
        let proof = url.replace(".vsix", ".sigzip");
        let mut meta = json!({"files":{"publicKey":KEY_URL,"signature":proof}});
        assert_eq!(signature_url(&meta, url).unwrap(), proof);
        meta["files"]["signature"] = json!(proof.replace("1.0.0", "2.0.0"));
        assert!(signature_url(&meta, url).is_err());
        meta["files"]["signature"] = json!(proof);
        meta["files"]["publicKey"] = json!("https://example.org/key");
        assert!(signature_url(&meta, url).is_err());
        assert!(signature_url(&json!({"files":{}}), url).is_err());
    }
    #[test]
    fn malformed_or_untrusted_signatures_are_rejected() {
        let package = b"fixture";
        for proof in [
            vec![],
            archive(&[0; 64], &json!({})),
            archive(&[0; 12], &json!({})),
        ] {
            assert!(SignedVsix::local(&package[..], &proof[..]).is_err());
        }
    }
    #[test]
    fn manifest_requires_exact_utf8_names_contents_and_a_complete_file_set() {
        let content = "data".as_bytes();
        let name = "extension/Äble.txt";
        let entry = json!({"size":content.len(),"digests":{"sha256":BASE64_STANDARD.encode(Sha256::digest(content))}});
        let entries = json!({(BASE64_STANDARD.encode(name)):entry});
        let make = || EntryHashes(serde_json::from_value(entries.clone()).unwrap());
        assert!(make().finish().is_err());
        assert!(
            make()
                .copy("extension/äble.txt", content, std::io::sink())
                .is_err()
        );
        assert!(make().copy(name, &b"byte"[..], std::io::sink()).is_err());
        let mut hashes = make();
        let mut result = Vec::new();
        assert_eq!(hashes.copy(name, content, &mut result).unwrap(), 4);
        assert_eq!(result, content);
        assert!(hashes.copy(name, content, std::io::sink()).is_err());
        hashes.finish().unwrap();
    }
    #[test]
    #[ignore = "Uses a local OXIDE_OPENVSX_FIXTURE or downloads the signed One Dark theme from Open VSX"]
    fn production_signature_checks_raw_vsix_and_all_manifest_entries() {
        let artifact = |suffix: &str| {
            if let Some(dir) = std::env::var_os("OXIDE_OPENVSX_FIXTURE") {
                return std::fs::read(std::path::Path::new(&dir).join(format!("theme.{suffix}")))
                    .unwrap();
            }
            let url = format!(
                "https://open-vsx.org/api/akamud/vscode-theme-onedark/2.3.0/file/akamud.vscode-theme-onedark-2.3.0.{suffix}"
            );
            marketplace::fetch(&marketplace::agent(45), &url)
                .unwrap()
                .with_config()
                .limit(512 * 1024)
                .read_to_vec()
                .unwrap()
        };
        let package = artifact("vsix");
        let proof = artifact("sigzip");
        let verify = |pack: &[u8], sig: &[u8]| SignedVsix::local(pack, sig);
        let mut edited = package.clone();
        edited[0] ^= 1;
        assert!(verify(&edited, &proof).is_err());
        let mut zip = zip::ZipArchive::new(Cursor::new(&proof)).unwrap();
        let signature = bounded(zip.by_name(".signature.sig").unwrap(), 64).unwrap();
        let raw = bounded(zip.by_name(".signature.manifest").unwrap(), 65536).unwrap();
        let manifest: Value = serde_json::from_slice(&raw).unwrap();
        let mut changed = manifest.clone();
        changed["package"]["digests"]["sha256"] = json!("invalid");
        assert!(verify(&package, &archive(&signature, &changed)).is_err());
        let dir = tempfile::tempdir().unwrap();
        let install = |artifact| {
            packages::install_fixture(dir.path(), artifact, "akamud.vscode-theme-onedark", "2.3.0")
        };
        for name in ["extension/package.json", "extension.vsixmanifest"] {
            let mut changed = manifest.clone();
            changed["entries"][BASE64_STANDARD.encode(name)]["digests"]["sha256"] =
                json!("invalid");
            assert!(install(verify(&package, &archive(&signature, &changed)).unwrap()).is_err());
            assert!(
                !dir.path()
                    .join("extensions/akamud.vscode-theme-onedark")
                    .exists()
            );
        }
        let installed = install(verify(&package, &proof).unwrap()).unwrap();
        assert!(installed.owned && !installed.enabled && installed.signed);
        assert!(installed.path.join("package.json").is_file());
    }
}
