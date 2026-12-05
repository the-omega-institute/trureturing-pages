//! Recognize a redundant request only from mutually bound public evidence.
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn hex(value: &Value, prefix: &str, len: usize) -> bool {
    value
        .as_str()
        .and_then(|s| s.strip_prefix(prefix))
        .is_some_and(|s| {
            s.len() == len
                && s.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
}

pub fn verify_published(
    history: &Value,
    receipts: &Value,
    manifest: &Value,
    digest: &str,
    source: &str,
) -> Result<(), String> {
    if !hex(&digest.into(), "sha256:", 64) || !hex(&source.into(), "", 40) {
        return Err("invalid acquisition coordinate".into());
    }
    if history["schema_version"] != "pages-library-history.v1"
        || receipts["schema_version"] != "pages-ingestion-receipts.v1"
        || manifest["schema"] != "pages-deployment-manifest.v1"
        || !hex(&manifest["pages_commit"], "", 40)
    {
        return Err("invalid public publication evidence".into());
    }
    let entries = history["entries"]
        .as_array()
        .ok_or("public history missing")?;
    let tip = entries.last().ok_or("public history is empty")?;
    if history["current_truth_release_digest"] != tip["truth_release_digest"]
        || manifest["release_digest"] != tip["truth_release_digest"]
        || manifest["source_commit"] != tip["source_commit"]
    {
        return Err("public manifest and history disagree".into());
    }
    let mut known = HashMap::new();
    let mut snapshots = HashSet::new();
    for entry in entries {
        if !hex(&entry["truth_release_digest"], "sha256:", 64)
            || !hex(&entry["digest"], "sha256:", 64)
            || !hex(&entry["source_commit"], "", 40)
        {
            return Err("invalid public history coordinate".into());
        }
        let release = entry["truth_release_digest"].as_str().unwrap();
        let snapshot = entry["digest"].as_str().unwrap();
        let path = format!("data/library/{}.json", &snapshot[7..]);
        if !matches!(entry["path"].as_str(), Some(p) if p == path || p == format!("{path}.gz"))
            || known.insert(release, entry).is_some()
            || !snapshots.insert(snapshot)
        {
            return Err("ambiguous public history coordinate".into());
        }
    }
    let selected = known
        .get(digest)
        .ok_or("requested release is absent from public history")?;
    if selected["source_commit"] != source {
        return Err("published release has a different source commit".into());
    }
    let mut seen = HashSet::new();
    let mut confirmed = false;
    for receipt in receipts["entries"]
        .as_array()
        .ok_or("public receipts missing")?
    {
        let release = receipt["release_digest"]
            .as_str()
            .ok_or("invalid receipt release")?;
        let entry = known
            .get(release)
            .ok_or("public receipt has no history entry")?;
        if receipt["library_entry_digest"] != entry["digest"]
            || !receipt["deployed"].is_boolean()
            || !seen.insert(release)
        {
            return Err("invalid or ambiguous public receipt binding".into());
        }
        for key in ["recorded_at", "ingested_at"] {
            if key == "ingested_at" && receipt[key].is_null() {
                continue;
            }
            let time = receipt[key].as_str().ok_or("receipt timestamp missing")?;
            if !time.ends_with('Z') || chrono::DateTime::parse_from_rfc3339(time).is_err() {
                return Err("invalid public receipt timestamp".into());
            }
        }
        confirmed |= release == digest && receipt["deployed"] == true;
    }
    if !confirmed {
        return Err("requested release has no deployed receipt".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn evidence() -> (Value, Value, Value, String, String) {
        let digest = format!("sha256:{}", "a".repeat(64));
        let snapshot = format!("sha256:{}", "b".repeat(64));
        let source = "c".repeat(40);
        (
            json!({"schema_version":"pages-library-history.v1","current_truth_release_digest":digest,
            "entries":[{"truth_release_digest":digest,"digest":snapshot,"source_commit":source,
                "path":format!("data/library/{}.json.gz", "b".repeat(64))}]}),
            json!({"schema_version":"pages-ingestion-receipts.v1","entries":[{"release_digest":digest,
            "library_entry_digest":snapshot,"deployed":true,"recorded_at":"2026-12-05T02:10:00Z","ingested_at":null}]}),
            json!({"schema":"pages-deployment-manifest.v1","release_digest":digest,
            "source_commit":source,"pages_commit":"d".repeat(40)}),
            digest,
            source,
        )
    }

    #[test]
    fn exact_publication_can_complete_a_redundant_request() {
        let (h, r, m, d, s) = evidence();
        verify_published(&h, &r, &m, &d, &s).unwrap();
    }

    #[test]
    fn stale_or_conflicting_public_coordinates_cannot_skip_a_build() {
        let (h, r, m, d, s) = evidence();
        for key in ["release_digest", "source_commit", "pages_commit", "schema"] {
            let mut bad = m.clone();
            bad[key] = json!("wrong");
            assert!(verify_published(&h, &r, &bad, &d, &s).is_err(), "{key}");
        }
        assert!(verify_published(&h, &r, &m, &d, &"e".repeat(40)).is_err());
        assert!(verify_published(&h, &r, &m, &format!("sha256:{}", "e".repeat(64)), &s).is_err());
        let mut bad = h.clone();
        bad["current_truth_release_digest"] = json!("wrong");
        assert!(verify_published(&bad, &r, &m, &d, &s).is_err());
    }

    #[test]
    fn missing_or_ambiguous_receipts_remain_failures() {
        let (h, r, m, d, s) = evidence();
        for (key, value) in [
            ("deployed", json!(false)),
            ("deployed", json!("true")),
            (
                "library_entry_digest",
                json!(format!("sha256:{}", "e".repeat(64))),
            ),
            ("recorded_at", json!("invalid")),
        ] {
            let mut bad = r.clone();
            bad["entries"][0][key] = value;
            assert!(verify_published(&h, &bad, &m, &d, &s).is_err(), "{key}");
        }
        let mut bad = r.clone();
        bad["entries"] = json!([]);
        assert!(verify_published(&h, &bad, &m, &d, &s).is_err());
        let mut bad = r.clone();
        bad["entries"]
            .as_array_mut()
            .unwrap()
            .push(r["entries"][0].clone());
        assert!(verify_published(&h, &bad, &m, &d, &s).is_err());
    }

    #[test]
    fn corrupt_or_ambiguous_history_remains_a_failure() {
        let (h, r, m, d, s) = evidence();
        let mut bad = h.clone();
        bad["entries"]
            .as_array_mut()
            .unwrap()
            .push(h["entries"][0].clone());
        assert!(verify_published(&bad, &r, &m, &d, &s).is_err());
        let mut bad = h.clone();
        bad["entries"][0]["path"] = json!("../different.json");
        assert!(verify_published(&bad, &r, &m, &d, &s).is_err());
    }
}
