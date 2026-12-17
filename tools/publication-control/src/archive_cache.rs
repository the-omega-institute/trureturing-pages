//! Reuse only immutable, digest-addressed bytes across generated-site versions.
use flate2::read::MultiGzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const CAP: u64 = 512 * 1024 * 1024;

// Incremental timelines only diff the tip. Parse every earlier snapshot to
// completion, but do not allocate its nodes, edges or problem descriptions.
#[derive(Deserialize)]
struct LibrarySnapshot {
    schema_version: String,
    truth_release_digest: String,
    atlas_graph_digest: String,
    graph: LibraryGraph,
}
#[derive(Deserialize)]
struct LibraryGraph {
    source_snapshot: LibrarySource,
}
#[derive(Deserialize)]
struct LibrarySource {
    truth_release_digest: String,
}

pub fn verify_snapshot(
    input: impl Read,
    path: &str,
    release: &str,
    graph: &str,
) -> Result<(), String> {
    let mut decoded = Vec::new();
    if path.ends_with(".gz") {
        MultiGzDecoder::new(input)
            .take(CAP + 1)
            .read_to_end(&mut decoded)
    } else {
        input.take(CAP + 1).read_to_end(&mut decoded)
    }
    .map_err(|e| e.to_string())?;
    if decoded.len() as u64 > CAP {
        return Err("expanded Library snapshot exceeds bound".into());
    }
    let text = std::str::from_utf8(&decoded).map_err(|e| e.to_string())?;
    let snapshot: LibrarySnapshot = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if snapshot.schema_version != "pages-library-snapshot.v1"
        || snapshot.truth_release_digest != release
        || snapshot.atlas_graph_digest != graph
        || snapshot.graph.source_snapshot.truth_release_digest != release
    {
        return Err("invalid Library snapshot identity".into());
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct SnapshotEntry {
    path: String,
    digest: String,
    truth_release_digest: String,
    atlas_graph_digest: String,
}

/// Return only verified cache hits. The caller rechecks the exact staged
/// bytes against the same digest, including after a cache eviction.
pub fn verify_cached_snapshots(
    cache: &Path,
    entries: &[SnapshotEntry],
) -> Result<Vec<usize>, String> {
    // Each worker holds one compressed object and one bounded expansion.
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(3)
        .min(entries.len());
    std::thread::scope(|scope| {
        let mut checks = Vec::new();
        for offset in 0..workers {
            checks.push(scope.spawn(move || -> Result<Vec<usize>, String> {
                let mut hits = Vec::new();
                for index in (offset..entries.len()).step_by(workers) {
                    let entry = &entries[index];
                    if !entry.path.starts_with("data/library/")
                        || entry.digest.strip_prefix("sha256:") != Some(coordinate(&entry.path)?)
                    {
                        return Err("invalid Library snapshot coordinate".into());
                    }
                    if let Some(raw) = read(cache, &entry.path)? {
                        verify_snapshot(
                            &raw[..],
                            &entry.path,
                            &entry.truth_release_digest,
                            &entry.atlas_graph_digest,
                        )
                        .map_err(|e| format!("{}: {e}", entry.path))?;
                        hits.push(index);
                    }
                }
                Ok(hits)
            }));
        }
        let mut hits = Vec::new();
        for check in checks {
            hits.extend(check.join().map_err(|_| "snapshot verifier panicked")??);
        }
        Ok(hits)
    })
}

pub const DIRECTORIES: [&str; 5] = [
    "architecture",
    "library",
    "atlas-startup",
    "spaces",
    "public-inputs",
];
pub fn coordinate(path: &str) -> Result<&str, String> {
    let tail = path
        .strip_prefix("data/architecture/")
        .or_else(|| path.strip_prefix("data/library/"))
        .or_else(|| path.strip_prefix("data/atlas-startup/"))
        .or_else(|| path.strip_prefix("data/spaces/"))
        .or_else(|| path.strip_prefix("data/public-inputs/"))
        .ok_or("not an immutable archive path")?;
    let key = tail
        .strip_suffix(".json.gz")
        .or_else(|| tail.strip_suffix(".json"))
        .ok_or("invalid immutable archive extension")?;
    if key.len() != 64
        || !key
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err("invalid immutable archive digest".into());
    }
    Ok(key)
}
fn safe_file(root: &Path, path: &str) -> Result<PathBuf, String> {
    coordinate(path)?;
    if fs::symlink_metadata(root).is_ok_and(|info| info.file_type().is_symlink()) {
        return Err("archive cache root cannot be a symlink".into());
    }
    let mut current = root.to_path_buf();
    for part in path.split('/') {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(info) if info.file_type().is_symlink() => {
                return Err("archive cache cannot follow symlinks".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(current)
}
pub fn read(root: &Path, path: &str) -> Result<Option<Vec<u8>>, String> {
    let file = safe_file(root, path)?;
    let file = match fs::File::open(file) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut raw = vec![];
    file.take(CAP + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > CAP || format!("{:x}", Sha256::digest(&raw)) != coordinate(path)? {
        return Err("cached immutable archive failed verification".into());
    }
    Ok(Some(raw))
}

/// Preview consumers may reuse a mutable filename only when its bytes match
/// the digest in the freshly fetched public manifest. An older version misses.
pub fn read_bound(root: &Path, path: &str, expected: &str) -> Result<Option<Vec<u8>>, String> {
    let key = expected
        .strip_prefix("sha256:")
        .ok_or("missing preview digest")?;
    coordinate(&format!("data/library/{key}.json"))?;
    if !path.starts_with("data/")
        || path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        || path.contains(['\\', ':'])
    {
        return Err("foreign preview cache path".into());
    }
    let mut file = root.to_path_buf();
    for part in std::iter::once("").chain(path.split('/')) {
        file.push(part);
        if fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("preview cache cannot follow symlinks".into());
        }
    }
    let source = match fs::File::open(file) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut raw = vec![];
    source
        .take(CAP + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > CAP {
        return Err("preview cache object exceeds bound".into());
    }
    if format!("{:x}", Sha256::digest(&raw)) != key {
        return Ok(None);
    }
    Ok(Some(raw))
}
/// Move archive directories out before the old generated tree is discarded.
/// Dynamic indexes, receipts, pages, layouts and build manifests are never reused.
pub fn retain(site: &Path, cache: &Path) -> Result<(usize, u64), String> {
    let mut count = 0;
    let mut bytes = 0;
    for dir in ["data/architecture", "data/library"] {
        let source = site.join(dir);
        if !source.exists() {
            continue;
        }
        if fs::symlink_metadata(&source)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("archive directory is a symlink".into());
        }
        for item in fs::read_dir(&source).map_err(|e| e.to_string())? {
            let item = item.map_err(|e| e.to_string())?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| "invalid archive filename")?;
            let path = format!("{dir}/{name}");
            // Ignore unrelated files; only content-addressed objects can cross versions.
            if coordinate(&path).is_err() {
                continue;
            }
            let raw = read(site, &path)?.ok_or("archive disappeared")?;
            let target = safe_file(cache, &path)?;
            fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
            if let Some(existing) = read(cache, &path)? {
                if existing != raw {
                    return Err("conflicting immutable archive".into());
                }
                fs::remove_file(item.path()).map_err(|e| e.to_string())?;
            } else {
                fs::rename(item.path(), target).map_err(|e| e.to_string())?;
            }
            count += 1;
            bytes += raw.len() as u64;
        }
    }
    Ok((count, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_snapshot_checks_all_identities_and_the_entire_document() {
        let original = serde_json::json!({
            "schema_version": "pages-library-snapshot.v1",
            "truth_release_digest": "release",
            "atlas_graph_digest": "graph",
            "graph": {"source_snapshot": {"truth_release_digest": "release"}, "nodes": []}
        });
        let verify = |bytes: &[u8]| verify_snapshot(bytes, "old.json", "release", "graph");
        let raw = serde_json::to_vec(&original).unwrap();
        verify(&raw).unwrap();
        for field in [
            "/schema_version",
            "/truth_release_digest",
            "/atlas_graph_digest",
            "/graph/source_snapshot/truth_release_digest",
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(field).unwrap() = "foreign".into();
            assert!(
                verify(&serde_json::to_vec(&changed).unwrap()).is_err(),
                "{field}"
            );
        }
        for suffix in [
            b"garbage".as_slice(),
            br#","ignored":[1,]}"#,
            br#","schema_version":"other"}"#,
        ] {
            let mut broken = raw[..raw.len() - 1].to_vec();
            broken.extend_from_slice(suffix);
            assert!(verify(&broken).is_err());
        }
        assert!(verify(&[raw.as_slice(), b"{}"].concat()).is_err());
    }

    #[test]
    fn preview_reuses_only_the_exact_fresh_manifest_digest_and_never_follows_links() {
        let root = std::env::temp_dir().join(format!(
            "pages-bound-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(root.join("data")).unwrap();
        let raw = b"published graph bytes";
        fs::write(root.join("data/graph.json"), raw).unwrap();
        let expected = format!("sha256:{:x}", Sha256::digest(raw));
        assert_eq!(
            read_bound(&root, "data/graph.json", &expected)
                .unwrap()
                .unwrap(),
            raw
        );
        assert!(
            read_bound(
                &root,
                "data/graph.json",
                &format!("sha256:{}", "f".repeat(64))
            )
            .unwrap()
            .is_none()
        );
        assert!(
            read_bound(&root, "data/missing.json", &expected)
                .unwrap()
                .is_none()
        );
        for path in [
            "data/../secret",
            "/data/graph.json",
            "data//graph.json",
            "data/a\\b",
        ] {
            assert!(read_bound(&root, path, &expected).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("data/graph.json"), root.join("data/link.json"))
                .unwrap();
            assert!(read_bound(&root, "data/link.json", &expected).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn mutable_indexes_and_escaped_or_foreign_paths_cannot_be_cached() {
        for path in [
            "data/library-history.v1.json",
            "data/ingestion-receipts.v1.json",
            "data/architecture-history.v1.json",
            "../secret",
            "data/library/../secret.json",
            "https://foreign.test/data.json",
        ] {
            assert!(coordinate(path).is_err(), "{path}");
        }
        assert!(coordinate(&format!("data/library/{}.json.gz", "a".repeat(64))).is_ok());
    }
}
