//! Original public JSON bytes travel as immutable gzip objects.
use crate::archive_cache;
use flate2::{Compression, GzBuilder, read::GzDecoder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
};

pub const MAP_PATH: &str = "data/pages-public-inputs.v1.json";
pub(crate) const MAP_CAP: u64 = 4 * 1024 * 1024;
pub const DECODED_CAP: u64 = 512 * 1024 * 1024;
pub const EVIDENCE: &str = "data/atlas-lean-evidence.v1.json";
pub const TRUTH_EXPORT: &str = "data/truth-export.v1.json";
const PART_BYTES: usize = 64 * 1024 * 1024;
const MAX_PARTS: usize = 32;
const THRESHOLD: u64 = 1024 * 1024;
pub const SCHEMA: &str = "pages-public-inputs.v1";
pub fn replace(site: &Path, path: &str, raw: &[u8]) -> Result<(), String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    struct Pending(std::path::PathBuf);
    impl Drop for Pending {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let parent = site
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let pending_path = parent.join(format!(
        ".pages-input-{}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let target = site.join(path);
    fs::create_dir_all(target.parent().ok_or("public input parent missing")?)
        .map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&pending_path)
        .map_err(|e| e.to_string())?;
    let pending = Pending(pending_path);
    file.write_all(raw).map_err(|e| e.to_string())?;
    drop(file);
    fs::rename(&pending.0, target).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn digest(raw: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(raw))
}
fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub fn logical_path(path: &str) -> bool {
    let parts = path.split('/').collect::<Vec<_>>();
    if parts
        .iter()
        .any(|s| s.is_empty() || *s == "." || *s == "..")
        || !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'.' | b'-' | b'_'))
        || !path.ends_with(".json")
    {
        return false;
    }
    path.starts_with("data/") && !matches!(path, MAP_PATH | crate::archive_store::MAP_PATH)
        || parts.len() == 3
            && parts[0] == "release"
            && hex(parts[1])
            && parts[2] == "relations.v1.json"
}
pub fn candidate(path: &str, bytes: u64) -> bool {
    bytes >= THRESHOLD
        && logical_path(path)
        && archive_cache::coordinate(path).is_err()
        && !matches!(
            path,
            "data/library-history.v1.json"
                | "data/architecture-history.v1.json"
                | "data/ingestion-receipts.v1.json"
                | "data/version-status.v1.json"
                | "data/pipeline-health.v1.json"
                | "data/pages-render-inputs.v1.json"
                | "data/pages-atlas-manifest.v1.json"
                | "data/atlas-startup.v1.json"
                | "data/verified-truth-release.v1.json"
        )
}
pub fn frozen(path: &str) -> Option<&str> {
    let parts = path.split('/').collect::<Vec<_>>();
    (parts.len() == 5
        && parts[0] == "release"
        && hex(parts[1])
        && parts[2] == "node"
        && hex(parts[3])
        && parts[4] == "index.html")
        .then(|| parts[1])
}
pub fn verify_route(site: &Path, path: &str) -> Result<(), String> {
    let release = frozen(path).ok_or("invalid frozen concept path")?;
    let history: Value = serde_json::from_slice(
        &fs::read(site.join("data/library-history.v1.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|_| "invalid concept history")?;
    if history["schema_version"] != "pages-library-history.v1"
        || !history["entries"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| {
                row["truth_release_digest"].as_str() == Some(format!("sha256:{release}").as_str())
            })
        })
    {
        return Err("frozen concept has no original Library release".into());
    }
    let fallback = fs::read_to_string(site.join("404.html")).map_err(|e| e.to_string())?;
    if !fallback.contains("archivedRoute")
        || !fallback.contains("library-version.html")
        || !site.join("library-version.html").is_file()
        || !site.join("assets/library-version.js").is_file()
    {
        return Err("verified historical concept reader is unavailable".into());
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    pub digest: String,
    pub bytes: u64,
    pub artifact: String,
}
impl Payload {
    pub fn validate(&self) -> Result<(), String> {
        if !self.digest.strip_prefix("sha256:").is_some_and(hex)
            || self.bytes == 0
            || self.bytes > DECODED_CAP
            || !self.artifact.starts_with("data/public-inputs/")
            || !self.artifact.ends_with(".json.gz")
        {
            return Err("invalid compressed public input".into());
        }
        archive_cache::coordinate(&self.artifact)?;
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceParts {
    pub digest: String,
    pub bytes: u64,
    pub parts: Vec<Payload>,
}
impl EvidenceParts {
    fn validate(&self) -> Result<(), String> {
        if !self.digest.strip_prefix("sha256:").is_some_and(hex)
            || !(2..=MAX_PARTS).contains(&self.parts.len())
        {
            return Err("invalid Atlas evidence parts".into());
        }
        let mut total = 0;
        for part in &self.parts {
            part.validate()?;
            if part.bytes > PART_BYTES as u64 {
                return Err("oversized Atlas evidence part".into());
            }
            total += part.bytes;
        }
        if total != self.bytes {
            return Err("Atlas evidence size mismatch".into());
        }
        Ok(())
    }

    pub fn verify(&self, raw: &[u8]) -> Result<(), String> {
        self.validate()?;
        if raw.len() as u64 != self.bytes || digest(raw) != self.digest {
            return Err("Atlas evidence digest mismatch".into());
        }
        let mut start = 0;
        for part in &self.parts {
            let end = start + part.bytes as usize;
            if digest(&raw[start..end]) != part.digest {
                return Err("Atlas evidence part mismatch".into());
            }
            start = end;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    pub schema_version: String,
    pub objects: BTreeMap<String, Payload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub atlas_evidence: Option<EvidenceParts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truth_export: Option<EvidenceParts>,
}
impl Inputs {
    pub fn empty() -> Self {
        Self {
            schema_version: SCHEMA.into(),
            objects: BTreeMap::new(),
            atlas_evidence: None,
            truth_export: None,
        }
    }
    pub fn multipart(&self, path: &str) -> Option<&EvidenceParts> {
        match path {
            EVIDENCE => self.atlas_evidence.as_ref(),
            TRUTH_EXPORT => self.truth_export.as_ref(),
            _ => None,
        }
    }
    pub fn decode(raw: &[u8]) -> Result<Self, String> {
        if raw.len() as u64 > MAP_CAP {
            return Err("public input map exceeds bound".into());
        }
        let value: Self = serde_json::from_slice(raw).map_err(|_| "invalid public input JSON")?;
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA || self.objects.len() > 10000 {
            return Err("invalid public input map".into());
        }
        for path in [EVIDENCE, TRUTH_EXPORT] {
            if let Some(evidence) = self.multipart(path) {
                if self.objects.contains_key(path) {
                    return Err(format!("ambiguous multipart input binding: {path}"));
                }
                evidence.validate()?;
            }
        }
        for (path, item) in &self.objects {
            if !logical_path(path) {
                return Err("foreign public input path".into());
            }
            item.validate()?;
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let mut raw = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        raw.push(b'\n');
        if raw.len() as u64 > MAP_CAP {
            return Err("public input map exceeds bound".into());
        }
        Ok(raw)
    }
}
pub fn decode_payload(raw: &[u8], item: &Payload) -> Result<Vec<u8>, String> {
    item.validate()?;
    if format!("sha256:{}", archive_cache::coordinate(&item.artifact)?) != digest(raw) {
        return Err("compressed public input digest mismatch".into());
    }
    let mut decoded = vec![];
    GzDecoder::new(raw)
        .take(item.bytes + 1)
        .read_to_end(&mut decoded)
        .map_err(|_| "invalid public input gzip")?;
    if decoded.len() as u64 != item.bytes || digest(&decoded) != item.digest {
        return Err("original public input bytes failed verification".into());
    }
    Ok(decoded)
}
pub fn prepare(
    site: &Path,
    inventory: &[(String, u64)],
    catalog: &BTreeMap<String, Payload>,
) -> Result<(Inputs, BTreeMap<String, Payload>, usize), String> {
    prepare_bounded(site, inventory, catalog, DECODED_CAP, PART_BYTES)
}
fn prepare_bounded(
    site: &Path,
    inventory: &[(String, u64)],
    catalog: &BTreeMap<String, Payload>,
    cap: u64,
    part_bytes: usize,
) -> Result<(Inputs, BTreeMap<String, Payload>, usize), String> {
    let mut result = Inputs::empty();
    let mut catalog = catalog.clone();
    let mut compressed = 0;
    let mut pack = |raw: &[u8]| -> Result<Payload, String> {
        let bytes = raw.len() as u64;
        let original = digest(raw);
        let payload = if let Some(item) = catalog.get(&original) {
            item.validate()?;
            if item.bytes != bytes {
                return Err("conflicting original public input".into());
            }
            item.clone()
        } else {
            let mut gzip = GzBuilder::new()
                .mtime(0)
                .write(Vec::new(), Compression::fast());
            gzip.write_all(raw).map_err(|e| e.to_string())?;
            let encoded = gzip.finish().map_err(|e| e.to_string())?;
            if encoded.len() > 100_000_000 {
                return Err("compressed input exceeds Git object bound".into());
            }
            let artifact = format!("data/public-inputs/{}.json.gz", &digest(&encoded)[7..]);
            replace(site, &artifact, &encoded)?;
            let item = Payload {
                digest: original.clone(),
                bytes,
                artifact,
            };
            catalog.insert(original, item.clone());
            compressed += 1;
            item
        };
        Ok(payload)
    };
    for (path, bytes) in inventory {
        if !candidate(path, *bytes) {
            continue;
        }
        if *bytes > cap
            && (!matches!(path.as_str(), EVIDENCE | TRUTH_EXPORT)
                || *bytes > (part_bytes * MAX_PARTS) as u64)
        {
            return Err(format!("public JSON exceeds consumer bound: {path}"));
        }
        let raw = fs::read(site.join(path)).map_err(|e| e.to_string())?;
        if raw.len() as u64 != *bytes {
            return Err("public input changed while reading".into());
        }
        if *bytes > cap {
            let target = if path == TRUTH_EXPORT {
                &mut result.truth_export
            } else {
                &mut result.atlas_evidence
            };
            *target = Some(EvidenceParts {
                digest: digest(&raw),
                bytes: *bytes,
                parts: raw
                    .chunks(part_bytes)
                    .map(&mut pack)
                    .collect::<Result<_, _>>()?,
            });
        } else {
            result.objects.insert(path.clone(), pack(&raw)?);
        }
    }
    Ok((result, catalog, compressed))
}
pub(crate) fn adapter_tag(path: &str) -> String {
    let prefix = "../".repeat(path.bytes().filter(|c| *c == b'/').count());
    let mut tags = format!(
        "<script src=\"{prefix}assets/public-input-fetch.js?v=public-inputs-v1\"></script>"
    );
    // Keep redirects, auth, the upload site and immutable assets free of analytics.
    let reader = matches!(
        path,
        "atlas.html"
            | "research.html"
            | "conjectures.html"
            | "conclusions.html"
            | "discover.html"
            | "evolution.html"
            | "contribute.html"
            | "library-history.html"
            | "library-version.html"
            | "millennium.html"
            | "open-math.html"
            | "ranking.html"
    ) || (path.ends_with("/index.html")
        && matches!(
            path.split('/').next(),
            Some("knowledge" | "research" | "results" | "visualize" | "oeis")
        ));
    if reader {
        tags.push_str(&format!(
            "<script type=\"module\" async src=\"{prefix}assets/analytics.mjs\"></script>"
        ));
    }
    tags
}
pub fn inject_html(raw: &[u8], path: &str) -> Result<Vec<u8>, String> {
    if let Some(key) = path
        .strip_prefix("assets/result-cards/")
        .and_then(|name| name.strip_suffix(".html"))
        && hex(key)
    {
        if digest(raw) != format!("sha256:{key}") {
            return Err("immutable result card digest mismatch".into());
        }
        return Ok(raw.to_vec());
    }
    let text = std::str::from_utf8(raw).map_err(|_| "invalid public HTML")?;
    let lower = text.to_ascii_lowercase();
    let at = ["<head", "<html", "<!doctype"].iter().find_map(|tag| {
        lower.match_indices(tag).find_map(|(start, _)| {
            let next = lower.as_bytes().get(start + tag.len()).copied()?;
            if !next.is_ascii_whitespace() && next != b'>' {
                return None;
            }
            lower[start..].find('>').map(|n| start + n + 1)
        })
    });
    let Some(at) = at else {
        return Ok(raw.to_vec());
    };
    let tag = adapter_tag(path);
    Ok(format!("{}{}{}", &text[..at], tag, &text[at..]).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "pages-input-test-{}-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn file(&self, path: &str, raw: &[u8]) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, raw).unwrap();
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn oversized_atlas_evidence_round_trips_with_bounded_parts_and_legacy_limits() {
        for path in [EVIDENCE, TRUTH_EXPORT] {
            check_multipart(path);
        }
    }
    fn check_multipart(path: &str) {
        let site = Temp::new();
        let mut raw = vec![b'x'; THRESHOLD as usize + 9];
        raw[0] = b'y';
        site.file(path, &raw);
        let inventory = [(path.into(), raw.len() as u64)];
        let (map, catalog, created) = prepare_bounded(
            &site.0,
            &inventory,
            &BTreeMap::new(),
            THRESHOLD,
            THRESHOLD as usize,
        )
        .unwrap();
        assert_eq!(created, 2);
        assert!(map.objects.is_empty());
        let mut evidence = Inputs::decode(&map.encode().unwrap())
            .unwrap()
            .multipart(path)
            .unwrap()
            .clone();
        let mut joined = Vec::new();
        for part in &evidence.parts {
            let packed = fs::read(site.0.join(&part.artifact)).unwrap();
            joined.extend(decode_payload(&packed, part).unwrap());
        }
        evidence.verify(&joined).unwrap();
        assert_eq!(joined, raw);
        evidence.parts.reverse();
        assert!(evidence.verify(&raw).is_err());
        let (_, _, reused) =
            prepare_bounded(&site.0, &inventory, &catalog, THRESHOLD, THRESHOLD as usize).unwrap();
        assert_eq!(reused, 0);
        assert!(
            prepare(
                &site.0,
                &[("data/other.json".into(), DECODED_CAP + 1)],
                &catalog
            )
            .is_err()
        );
    }
    #[test]
    fn repeated_graph_aliases_compress_once_and_later_runs_reuse_the_published_encoding() {
        let site = Temp::new();
        let raw = [
            b"{\"source\":\"".as_slice(),
            &vec![b'x'; THRESHOLD as usize],
            b"\"}\n",
        ]
        .concat();
        let paths = ["data/truth-graph.v1.json", "data/pages-atlas-view.v1.json"];
        for path in paths {
            site.file(path, &raw);
        }
        let inventory = paths.map(|path| (path.into(), raw.len() as u64));
        let (map, catalog, created) = prepare(&site.0, &inventory, &BTreeMap::new()).unwrap();
        assert_eq!(created, 1);
        assert_eq!(map.objects[paths[0]], map.objects[paths[1]]);
        let item = &map.objects[paths[0]];
        let encoded = fs::read(site.0.join(&item.artifact)).unwrap();
        assert_eq!(decode_payload(&encoded, item).unwrap(), raw);
        assert!(decode_payload(b"corrupt", item).is_err());
        let mut bad = item.clone();
        bad.digest = format!("sha256:{}", "f".repeat(64));
        assert!(decode_payload(&encoded, &bad).is_err());
        let fresh = Temp::new();
        for path in paths {
            fresh.file(path, &raw);
        }
        let (again, _, created) = prepare(&fresh.0, &inventory, &catalog).unwrap();
        assert_eq!(created, 0);
        assert_eq!(again.objects, map.objects);
        assert!(
            !fresh.0.join(&item.artifact).exists(),
            "published bytes must not be downloaded or recompressed"
        );
        assert!(candidate("data/truth-graph.v1.json", THRESHOLD));
        assert!(!candidate("api/v1/index.json", THRESHOLD));
        for path in [
            "data/library-history.v1.json",
            "data/ingestion-receipts.v1.json",
            "data/version-status.v1.json",
            "data/pages-render-inputs.v1.json",
        ] {
            assert!(
                !candidate(path, DECODED_CAP),
                "publication metadata must stay directly readable"
            );
        }
        assert!(!candidate("../data/source.json", THRESHOLD));
    }
    #[test]
    fn historical_route_omission_requires_the_existing_verified_reader_and_original_release() {
        let site = Temp::new();
        let path = format!(
            "release/{}/node/{}/index.html",
            "a".repeat(64),
            "b".repeat(64)
        );
        assert!(verify_route(&site.0, &path).is_err());
        site.file("data/library-history.v1.json",serde_json::to_vec(&serde_json::json!({
            "schema_version":"pages-library-history.v1","entries":[{"truth_release_digest":format!("sha256:{}","a".repeat(64))}]
        })).unwrap().as_slice());
        site.file(
            "404.html",
            b"<head>archivedRoute library-version.html</head>",
        );
        site.file("library-version.html", b"<head>reader</head>");
        site.file("assets/library-version.js", b"reader");
        verify_route(&site.0, &path).unwrap();
        assert!(verify_route(&site.0, &path.replace(&"a".repeat(64), &"c".repeat(64))).is_err());
        assert!(frozen("release/not-a-hash/node/example/index.html").is_none());
    }
    #[test]
    fn only_public_readers_receive_one_analytics_entry_point() {
        let staged =
            |path| String::from_utf8(inject_html(b"<head></head>", path).unwrap()).unwrap();
        for path in [
            "atlas.html",
            "research.html",
            "research/example/index.html",
            "knowledge/node/example/index.html",
            "visualize/viz/example/index.html",
            "conjectures.html",
            "results/example/index.html",
        ] {
            let html = staged(path);
            assert_eq!(html.matches("assets/analytics.mjs").count(), 1, "{path}");
            assert!(html.contains("assets/public-input-fetch.js"));
            assert_eq!(html.len(), "<head></head>".len() + adapter_tag(path).len());
        }
        for path in [
            "index.html",
            "404.html",
            "review.html",
            "spaces.html",
            "atlas-explorer.html",
            "auth/callback.html",
            "trureturing-upload/index.html",
            "trureturing-upload/privacy.html",
            "assets/fragment.html",
            "private.html",
        ] {
            assert!(!staged(path).contains("analytics"), "{path}");
        }
    }
    #[test]
    fn immutable_result_cards_and_html_fragments_retain_their_exact_published_bytes() {
        let raw = b"<details data-result-row><summary>Original result</summary></details>";
        let path = format!("assets/result-cards/{}.html", &digest(raw)[7..]);
        assert_eq!(inject_html(raw, &path).unwrap(), raw);
        assert!(inject_html(b"changed", &path).is_err());
        assert_eq!(inject_html(raw, "assets/fragment.html").unwrap(), raw);
    }
    #[test]
    fn implicit_html_heads_keep_the_doctype_and_run_transport_before_existing_scripts() {
        for raw in [b"<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><script>fetch('data/a.json')</script>".as_slice(),
            b"<!DOCTYPE HTML><meta charset=\"utf-8\"><script>fetch('data/a.json')</script>",
            b"<HTML><HEAD><script>fetch('data/a.json')</script></HEAD></HTML>"] {
            let staged=String::from_utf8(inject_html(raw,"trureturing-upload/index.html").unwrap()).unwrap();
            if raw.starts_with(b"<!") { assert!(staged.starts_with(std::str::from_utf8(&raw[..15]).unwrap())); }
            assert!(staged.find("public-input-fetch.js").unwrap()<staged.find("fetch('data/a.json')").unwrap());
            assert!(staged.contains("../assets/public-input-fetch.js"));
        }
    }
    #[test]
    fn routing_rejects_foreign_paths_and_html_transport_does_not_change_the_source() {
        let raw = b"<!doctype html><html><head><title>Original</title></head></html>";
        let staged =
            String::from_utf8(inject_html(raw, "knowledge/node/id/index.html").unwrap()).unwrap();
        assert!(staged.contains("../../../assets/public-input-fetch.js"));
        assert!(staged.ends_with("<title>Original</title></head></html>"));
        for path in [
            "https://foreign/data/a.json",
            "data/../private.json",
            "data/a.json?token=x",
            "data/a\\b.json",
        ] {
            assert!(!logical_path(path), "{path}");
        }
        assert!(Inputs::decode(br#"{"schema_version":"foreign","objects":{}}"#).is_err());
    }
}
