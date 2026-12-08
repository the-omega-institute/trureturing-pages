//! Reuse only immutable, digest-addressed bytes across generated-site versions.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const CAP: u64 = 512 * 1024 * 1024;
pub fn coordinate(path: &str) -> Result<&str, String> {
    let tail = path
        .strip_prefix("data/architecture/")
        .or_else(|| path.strip_prefix("data/library/"))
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
