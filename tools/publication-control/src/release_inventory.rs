//! Bounded release metadata reads. Large module-cache releases share this API
//! with truth publications, so a hundred releases can exceed the byte budget.
use crate::public_inputs::digest;
use reqwest::blocking::Client;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt,
    io::Read,
    time::Duration,
};

pub const PAGE_SIZE: usize = 50;
const SMALL_PAGE_SIZE: usize = 10;
const _: () = assert!(PAGE_SIZE.is_multiple_of(SMALL_PAGE_SIZE));
pub const PAGE_BYTES: usize = 16 * 1024 * 1024;
const INVENTORY_BYTES: usize = 128 * 1024 * 1024;
const PUBLICATION_WORKERS: usize = 8;
const MAX_PAGES: usize = 1000;
const MAX_RELEASES: usize = 10_000;
const PAGINATION_RETRIES: usize = 3;
const CHANGED: &str = "release listing changed during pagination; retry the observation";
const RECORD: &str = "truth-release-publication.v1.json";
const RECORD_BYTES: usize = 16 * 1024;

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// The planner checks each missing source against the Library tip. A proven
/// path from the tip to another commit rules out exactly the reverse query.
/// These answers are scoped to this observation and never extend the cache.
pub fn tip_exclusions(tip: &str, input: impl Read) -> Result<Vec<(String, String)>, String> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    if !lower_hex(tip, 40) {
        return Err("invalid archived tip".into());
    }
    let mut raw = Vec::new();
    input
        .take(LIMIT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > LIMIT {
        return Err("ancestry facts exceed size limit".into());
    }
    let facts: Vec<(&str, &str, bool)> =
        serde_json::from_slice(&raw).map_err(|_| "invalid ancestry facts")?;
    let mut children = BTreeMap::<_, Vec<_>>::new();
    let mut incoming = BTreeMap::new();
    let mut negative = BTreeSet::new();
    for (older, newer, result) in facts {
        if !lower_hex(older, 40) || !lower_hex(newer, 40) || (older == newer && !result) {
            return Err("invalid immutable ancestry fact".into());
        }
        if !result {
            negative.insert((older, newer));
        } else if older != newer {
            children.entry(older).or_default().push(newer);
            incoming.entry(older).or_insert(0usize);
            *incoming.entry(newer).or_default() += 1;
        }
    }
    // Propagate only positive edges in topological order. A cycle, conflicting
    // pair or explicit denial of a derived tip path invalidates the observation.
    let mut ready: Vec<_> = incoming
        .iter()
        .filter_map(|(&sha, &count)| (count == 0).then_some(sha))
        .collect();
    let mut reached = BTreeSet::from([tip]);
    while let Some(older) = ready.pop() {
        incoming.remove(older);
        for newer in children.remove(older).unwrap_or_default() {
            if negative.contains(&(older, newer)) {
                return Err("conflicting immutable ancestry facts".into());
            }
            if reached.contains(older) {
                if negative.contains(&(tip, newer)) {
                    return Err("conflicting ancestry from archived tip".into());
                }
                reached.insert(newer);
            }
            let degree = incoming.get_mut(newer).ok_or("invalid ancestry graph")?;
            *degree -= 1;
            if *degree == 0 {
                ready.push(newer);
            }
        }
    }
    if !incoming.is_empty() {
        return Err("cyclic immutable ancestry facts".into());
    }
    reached.remove(tip);
    Ok(reached
        .into_iter()
        .map(|sha| (sha.to_owned(), tip.to_owned()))
        .collect())
}

// The release target and even the tag commit can identify the publisher's
// checkout. Only the tag-bound publication record identifies the frozen source.
fn bind_publications(
    rows: &mut [Value],
    mut download: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    for row in rows {
        let tag = row["tag_name"].as_str().unwrap_or_default();
        let Some(hash) = tag.strip_prefix("truth-release-") else {
            continue;
        };
        if row["draft"] == true || row["prerelease"] == true || row["target_commitish"] != "dev" {
            continue;
        }
        if !lower_hex(hash, 64) {
            return Err("invalid truth release tag".into());
        }
        let mut records = row["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|asset| asset["name"] == RECORD);
        let asset = records
            .next()
            .ok_or_else(|| format!("{tag}: missing publication record"))?;
        if records.next().is_some()
            || asset["state"] != "uploaded"
            || !matches!(asset["size"].as_u64(), Some(n) if n > 0 && n <= RECORD_BYTES as u64)
        {
            return Err(format!("{tag}: ambiguous or invalid publication asset"));
        }
        let raw = download(tag)?;
        if asset["size"].as_u64() != Some(raw.len() as u64) || asset["digest"] != digest(&raw) {
            return Err(format!("{tag}: publication asset size or digest mismatch"));
        }
        let record = parse_json(&raw).map_err(|error| format!("{tag}: {error}"))?;
        let expected = format!("sha256:{hash}");
        if record["schema"] != "truth-release-publication.v1"
            || record["release_digest"] != expected
            || record["bundle_ref"] != expected
            || ["source_commit", "source_tree", "producer_commit"]
                .iter()
                .any(|field| !record[*field].as_str().is_some_and(|v| lower_hex(v, 40)))
        {
            return Err(format!("{tag}: invalid publication identity"));
        }
        row["target_commitish"] = record["source_commit"].clone();
    }
    Ok(())
}

fn read_publication(client: &Client, repository: &str, tag: &str) -> Result<Vec<u8>, String> {
    let url = format!("https://github.com/{repository}/releases/download/{tag}/{RECORD}");
    for attempt in 0..3 {
        let result = client
            .get(&url)
            .send()
            .and_then(|response| response.error_for_status());
        match result {
            Ok(response) => {
                let mut raw = Vec::new();
                if response
                    .take(RECORD_BYTES as u64 + 1)
                    .read_to_end(&mut raw)
                    .is_ok()
                {
                    return Ok(raw);
                }
            }
            Err(error) => {
                if let Some(status) = error.status()
                    && !matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504)
                {
                    return Err(format!("{tag}: publication asset HTTP {status}"));
                }
            }
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_secs(attempt + 1));
        }
    }
    Err(format!("{tag}: publication asset download failed"))
}

// Keep the existing consumer's rejection of duplicate JSON keys. Ordinary
// serde_json::Value deserialization would silently keep the last occurrence.
struct Strict(Value);
pub(crate) fn parse_json(raw: &[u8]) -> Result<Value, serde_json::Error> {
    serde_json::from_slice::<Strict>(raw).map(|value| value.0)
}
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Strict;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON without duplicate object keys")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
                let mut rows = Vec::new();
                while let Some(Strict(row)) = seq.next_element()? {
                    rows.push(row);
                }
                Ok(Strict(rows.into()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
                let mut object = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if object.contains_key(&key) {
                        return Err(de::Error::custom("duplicate JSON key"));
                    }
                    let Strict(value) = map.next_value()?;
                    object.insert(key, value);
                }
                Ok(Strict(object.into()))
            }
        }
        deserializer.deserialize_any(JsonVisitor)
    }
}

fn needed_by_pages(repository: &str, row: &Value) -> bool {
    const UPSTREAM_TAGS: [&str; 4] = [
        "truth-release-",
        "lean-cache-v2-",
        "lean-cache-verify-v1-",
        "scribe-resources-",
    ];
    let tag = row["tag_name"].as_str().unwrap_or_default();
    match repository {
        "the-omega-institute/trureturing" => {
            UPSTREAM_TAGS.iter().any(|prefix| tag.starts_with(prefix))
        }
        _ => true,
    }
}

fn collect(
    mut read: impl FnMut(usize, usize) -> Result<Vec<u8>, String>,
    keep: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let mut releases = Vec::new();
    let mut ids = HashSet::new();
    let mut total = 0;
    let mut page_size = PAGE_SIZE;
    for _ in 0..MAX_PAGES {
        // Every complete page, including discarded cache rows, contributes to
        // the offset. A 50-row page 2 resumes at 10-row page 6, never page 2.
        let page = ids.len() / page_size + 1;
        let raw = read(page, page_size)?;
        if raw.len() > PAGE_BYTES {
            if page_size > SMALL_PAGE_SIZE {
                page_size = SMALL_PAGE_SIZE;
                continue;
            }
            return Err(format!("release page {page} exceeds 16 MiB metadata bound"));
        }
        let Strict(Value::Array(rows)) = serde_json::from_slice(&raw)
            .map_err(|e| format!("invalid release page {page}: {e}"))?
        else {
            return Err("release listing must be an array".into());
        };
        let last_page = rows.len() < page_size;
        if rows.len() > page_size {
            return Err("release page exceeds requested item bound".into());
        }
        for row in rows {
            let id = row["id"]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or("release id missing")?;
            if !ids.insert(id) {
                return Err(CHANGED.into());
            }
            // The API includes full asset lists for unrelated cache releases.
            // They count toward each response limit and pagination checks, but
            // never occupy the retained publication inventory.
            if keep(&row) {
                total += serde_json::to_vec(&row).map_err(|e| e.to_string())?.len() + 1;
                if total > INVENTORY_BYTES {
                    return Err("retained release metadata exceeds 128 MiB bound".into());
                }
                releases.push(row);
            }
        }
        // The original 1,000 ten-row pages had to end in a short page.
        if ids.len() >= MAX_RELEASES {
            break;
        }
        if last_page {
            return Ok(releases.into());
        }
    }
    Err("release inventory exceeds pagination bound".into())
}

pub fn fetch(repository: &str, token: &str) -> Result<Value, String> {
    let parts: Vec<_> = repository.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || matches!(*part, "." | "..")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    {
        return Err("invalid GitHub release repository".into());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("pages-native-release-inventory")
        .build()
        .map_err(|e| e.to_string())?;
    // A fresh nonce and a new collection discard all rows from a moving
    // listing. Retrying one page cannot repair offsets shifted by a new release.
    let observations: Vec<_> = (0..PAGINATION_RETRIES)
        .map(|attempt| {
            format!(
                "{}-{attempt}",
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            )
        })
        .collect();
    let mut inventory = observe_consistent(
        |pagination_attempt, page, page_size| {
            for attempt in 0..3 {
                let mut request = client
                    .get(format!(
                        "https://api.github.com/repos/{repository}/releases"
                    ))
                    .header("Accept", "application/vnd.github+json")
                    .header("Cache-Control", "no-cache")
                    .query(&[
                        ("per_page", page_size.to_string()),
                        ("page", page.to_string()),
                        (
                            "pages_observation",
                            observations[pagination_attempt].clone(),
                        ),
                    ]);
                if !token.is_empty() {
                    request = request.bearer_auth(token);
                }
                let result = (|| {
                    let response = request
                        .send()
                        .map_err(|_| (true, "release metadata request failed".to_owned()))?;
                    let status = response.status();
                    if !status.is_success() {
                        return Err((
                            matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504),
                            format!("release metadata HTTP {}", status.as_u16()),
                        ));
                    }
                    let mut raw = Vec::new();
                    response
                        .take(PAGE_BYTES as u64 + 1)
                        .read_to_end(&mut raw)
                        .map_err(|_| (true, "release metadata body read failed".to_owned()))?;
                    Ok(raw)
                })();
                match result {
                    Ok(raw) => return Ok(raw),
                    Err((true, _)) if attempt < 2 => {
                        std::thread::sleep(Duration::from_secs(attempt + 1))
                    }
                    Err((_, error)) => return Err(format!("{repository} page {page}: {error}")),
                }
            }
            Err("release metadata attempts exhausted".into())
        },
        std::thread::sleep,
        |row| needed_by_pages(repository, row),
    )?;
    if repository == "the-omega-institute/trureturing" {
        // Public downloads redirect to GitHub's CDN. Never send the API token.
        let public = Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::limited(3))
            .user_agent("pages-native-release-inventory")
            .build()
            .map_err(|e| e.to_string())?;
        let rows = inventory.as_array_mut().ok_or("missing release list")?;
        let batch_size = rows.len().div_ceil(PUBLICATION_WORKERS).max(1);
        std::thread::scope(|scope| {
            let client = &public;
            let workers: Vec<_> = rows
                .chunks_mut(batch_size)
                .map(|batch| {
                    scope.spawn(move || {
                        bind_publications(batch, |tag| read_publication(client, repository, tag))
                    })
                })
                .collect();
            for worker in workers {
                worker
                    .join()
                    .map_err(|_| "publication read worker failed")??;
            }
            Ok::<_, String>(())
        })?;
    }
    Ok(inventory)
}

fn observe_consistent(
    mut read: impl FnMut(usize, usize, usize) -> Result<Vec<u8>, String>,
    mut pause: impl FnMut(Duration),
    keep: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    for pagination_attempt in 0..PAGINATION_RETRIES {
        let result = collect(
            |page, page_size| read(pagination_attempt, page, page_size),
            &keep,
        );
        match result {
            Ok(value) => return Ok(value),
            Err(error) if error == CHANGED && pagination_attempt + 1 < PAGINATION_RETRIES => {
                pause(Duration::from_secs((pagination_attempt + 1) as u64));
            }
            Err(error) => return Err(error),
        }
    }
    Err("release inventory pagination retries exhausted".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exclusions_only_reverse_strict_paths_starting_at_the_archived_tip() {
        let [a, b, c, d, e, f] = ["a", "b", "c", "d", "e", "f"].map(|s| s.repeat(40));
        // a precedes the tip b. d merges c and e, with no evidence b precedes e.
        let input = json!([
            [c, d, true],
            [e, d, true],
            [b, b, true],
            [a, b, true],
            [b, c, true],
            [e, b, false],
            [d, f, false],
            [d, b, false]
        ])
        .to_string();
        assert_eq!(
            tip_exclusions(&b, input.as_bytes()).unwrap(),
            [(c.clone(), b.clone()), (d, b.clone())]
        );
        assert!(tip_exclusions(&f, input.as_bytes()).unwrap().is_empty());
        assert!(tip_exclusions(&b, b"[]".as_slice()).unwrap().is_empty());
    }

    #[test]
    fn ancestry_conflicts_or_cycles_produce_no_exclusions() {
        let [a, b, c] = ["a", "b", "c"].map(|s| s.repeat(40));
        for invalid in [
            json!([[a, a, false]]),
            json!([[a, b, true], [a, b, false]]),
            json!([[a, b, true], [b, c, true], [a, c, false]]),
            json!([[a, b, true], [b, c, true], [c, a, true]]),
            json!([[a, b, true], [b, c, true], [c, b, true]]),
        ] {
            assert!(tip_exclusions(&a, invalid.to_string().as_bytes()).is_err());
        }
    }

    #[test]
    fn ancestry_input_requires_bounded_boolean_facts_on_full_commit_ids() {
        let tip = "a".repeat(40);
        assert!(tip_exclusions("dev", b"[]".as_slice()).is_err());
        assert!(tip_exclusions(&tip, [0xff].as_slice()).is_err());
        for invalid in [
            json!([[tip, "dev", true]]),
            json!([["B".repeat(40), tip, false]]),
            json!([[tip, tip, 1]]),
            json!([[tip, tip, true, null]]),
        ] {
            assert!(tip_exclusions(&tip, invalid.to_string().as_bytes()).is_err());
        }
        let oversized = std::io::repeat(b' ');
        assert!(
            tip_exclusions(&tip, oversized)
                .unwrap_err()
                .contains("size limit")
        );
    }

    fn publication() -> Value {
        json!({"schema":"truth-release-publication.v1","source_commit":"b".repeat(40),
            "source_tree":"c".repeat(40),"producer_commit":"d".repeat(40),
            "release_digest":format!("sha256:{}", "a".repeat(64)),
            "bundle_ref":format!("sha256:{}", "a".repeat(64))})
    }

    fn release(record: &[u8]) -> Value {
        json!({"tag_name":format!("truth-release-{}", "a".repeat(64)),
            "target_commitish":"dev","draft":false,"prerelease":false,
            "assets":[{"name":RECORD,"state":"uploaded","size":record.len(),"digest":digest(record)}]})
    }

    #[test]
    fn dev_publications_resolve_only_from_the_bound_asset() {
        let raw = serde_json::to_vec(&publication()).unwrap();
        let mut rows = vec![release(&raw); 5];
        rows[1]["draft"] = true.into();
        rows[2]["prerelease"] = true.into();
        rows[3]["tag_name"] = "module-cache".into();
        rows[4]["target_commitish"] = "f".repeat(40).into();
        let before = rows.clone();
        let mut calls = 0;
        bind_publications(&mut rows, |tag| {
            calls += 1;
            assert_eq!(tag, before[0]["tag_name"]);
            Ok(raw.clone())
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(rows[0]["target_commitish"], "b".repeat(40));
        assert_eq!(rows[1..], before[1..]);
    }

    #[test]
    fn invalid_record_or_untrusted_asset_never_supplies_a_commit() {
        for field in [
            "schema",
            "source_commit",
            "producer_commit",
            "source_tree",
            "bundle_ref",
            "release_digest",
        ] {
            let mut record = publication();
            record[field] = "dev".into();
            let raw = serde_json::to_vec(&record).unwrap();
            assert!(bind_publications(&mut [release(&raw)], |_| Ok(raw.clone())).is_err());
        }
        let raw = serde_json::to_vec(&publication()).unwrap();
        let mut row = release(&raw);
        assert!(
            bind_publications(std::slice::from_mut(&mut row), |_| Ok(vec![0; raw.len()])).is_err()
        );
        let asset = row["assets"][0].clone();
        for assets in [json!([]), json!([asset, asset])] {
            row["assets"] = assets;
            assert!(bind_publications(std::slice::from_mut(&mut row), |_| panic!()).is_err());
        }
    }

    fn rows(start: usize, count: usize) -> Vec<u8> {
        serde_json::to_vec(
            &(start..start + count)
                .map(|id| json!({"id":id}))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn moving_listing_restarts_from_page_one_and_discards_partial_rows() {
        let mut reads = Vec::new();
        let mut waits = Vec::new();
        let result = observe_consistent(
            |attempt, page, size| {
                reads.push((attempt, page));
                assert_eq!(size, PAGE_SIZE);
                Ok(match (attempt, page) {
                    (0, 1) => rows(1, PAGE_SIZE),
                    (0, 2) => rows(PAGE_SIZE, 1), // New release shifted the second page.
                    (1, 1) => rows(100, PAGE_SIZE),
                    (1, 2) => rows(100 + PAGE_SIZE, 1),
                    _ => panic!("unexpected observation read"),
                })
            },
            |wait| waits.push(wait),
            |_| true,
        )
        .unwrap();
        assert_eq!(reads, [(0, 1), (0, 2), (1, 1), (1, 2)]);
        assert_eq!(waits, [Duration::from_secs(1)]);
        assert_eq!(result.as_array().unwrap().len(), PAGE_SIZE + 1);
        assert_eq!(result[0]["id"], 100);
        assert_eq!(result[PAGE_SIZE]["id"], 100 + PAGE_SIZE);
    }

    #[test]
    fn repeatedly_moving_listing_exhausts_three_observations_without_partial_success() {
        let mut starts = Vec::new();
        let result = observe_consistent(
            |attempt, page, _| {
                if page == 1 {
                    starts.push(attempt);
                }
                Ok(rows(1, if page == 1 { PAGE_SIZE } else { 1 }))
            },
            |_| {},
            |_| true,
        );
        assert_eq!(result.unwrap_err(), CHANGED);
        assert_eq!(starts, [0, 1, 2]);
    }

    #[test]
    fn schema_bounds_and_unavailable_pages_do_not_restart_whole_observations() {
        for raw in [
            b"{}".to_vec(),
            b"[{\"id\":1,\"id\":2}]".to_vec(),
            rows(1, PAGE_SIZE + 1),
        ] {
            let mut reads = 0;
            assert!(
                observe_consistent(
                    |_, _, _| {
                        reads += 1;
                        Ok(raw.clone())
                    },
                    |_| panic!("invalid data retried"),
                    |_| true,
                )
                .is_err()
            );
            assert_eq!(reads, 1);
        }
        let mut reads = 0;
        assert!(
            observe_consistent(
                |_, _, _| {
                    reads += 1;
                    Err("offline".into())
                },
                |_| panic!("page failure restarted observation"),
                |_| true,
            )
            .is_err()
        );
        assert_eq!(reads, 1);
    }

    #[test]
    fn oversized_page_resumes_at_the_raw_offset_and_stays_small() {
        let mut reads = Vec::new();
        let result = collect(
            |page, size| {
                reads.push((page, size));
                Ok(match (page, size) {
                    (1, 50) => rows(1, 50),
                    (2, 50) => vec![0; PAGE_BYTES + 1],
                    (6, 10) => rows(51, 10),
                    (7, 10) => rows(61, 2),
                    _ => panic!("skipped or repeated rows"),
                })
            },
            |row| row["id"].as_u64().unwrap() % 2 == 1,
        )
        .unwrap();
        assert_eq!(reads, [(1, 50), (2, 50), (6, 10), (7, 10)]);
        let expected: Vec<_> = (1..=62).step_by(2).map(|id| json!({"id":id})).collect();
        assert_eq!(result, Value::Array(expected));
    }

    #[test]
    fn duplicate_filtered_id_after_a_size_change_restarts_the_entire_observation() {
        let mut reads = Vec::new();
        let result = observe_consistent(
            |attempt, page, size| {
                reads.push((attempt, page, size));
                Ok(match (attempt, page, size) {
                    (0, 1, 50) => rows(1, 50),
                    (0, 2, 50) => vec![0; PAGE_BYTES + 1],
                    (0, 6, 10) => rows(50, 2),
                    (1, 1, 50) => rows(100, 1),
                    _ => panic!("unexpected read"),
                })
            },
            |wait| assert_eq!(wait, Duration::from_secs(1)),
            |row| row["id"] != 50,
        )
        .unwrap();
        assert_eq!(reads, [(0, 1, 50), (0, 2, 50), (0, 6, 10), (1, 1, 50)]);
        assert_eq!(result, json!([{"id":100}]));
    }

    #[test]
    fn a_small_page_still_enforces_byte_and_item_limits_without_restarting() {
        for (raw, message) in [
            (vec![0; PAGE_BYTES + 1], "exceeds 16 MiB"),
            (rows(1, SMALL_PAGE_SIZE + 1), "exceeds requested item bound"),
        ] {
            let mut reads = Vec::new();
            let result = observe_consistent(
                |attempt, page, size| {
                    reads.push((attempt, page, size));
                    Ok(if size == PAGE_SIZE {
                        vec![0; PAGE_BYTES + 1]
                    } else {
                        raw.clone()
                    })
                },
                |_| panic!("retried a malformed observation"),
                |_| true,
            );
            assert!(result.unwrap_err().contains(message));
            assert_eq!(reads, [(0, 1, 50), (0, 1, 10)]);
        }
    }

    #[test]
    fn wider_pages_do_not_raise_the_original_raw_inventory_bound() {
        for count in [9_999usize, 10_000] {
            let mut reads = 0;
            let result = collect(
                |page, size| {
                    reads += 1;
                    let offset = (page - 1) * size;
                    Ok(rows(offset + 1, (count - offset).min(size)))
                },
                |_| false,
            );
            assert_eq!(reads, 200);
            if count == 9_999 {
                assert_eq!(result.unwrap(), json!([]));
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    "release inventory exceeds pagination bound"
                );
            }
        }
    }

    #[test]
    fn the_oversized_read_counts_toward_the_page_budget() {
        let mut reads = 0;
        let result = collect(
            |page, size| {
                reads += 1;
                if reads == 1 {
                    return Ok(vec![0; PAGE_BYTES + 1]);
                }
                assert_eq!(size, SMALL_PAGE_SIZE);
                Ok(rows((page - 1) * size + 1, size))
            },
            |_| false,
        );
        assert_eq!(reads, MAX_PAGES);
        assert_eq!(
            result.unwrap_err(),
            "release inventory exceeds pagination bound"
        );
    }

    #[test]
    fn reads_every_page_and_preserves_publication_and_asset_metadata() {
        let mut pages = Vec::new();
        let count = 2 * PAGE_SIZE + 1;
        let result = collect(|page, size| {
            pages.push(page);
            let start = (page - 1) * size;
            Ok(serde_json::to_vec(&(start..(start + size).min(count)).map(|i|
                json!({"id":i+1,"tag_name":format!("release-{i}"),"assets":[{"size":42}],"draft":false}))
                .collect::<Vec<_>>()).unwrap())
        }, |_| true).unwrap();
        assert_eq!(pages, [1, 2, 3]);
        assert_eq!(result.as_array().unwrap().len(), count);
        assert_eq!(result[count - 1]["assets"][0]["size"], 42);
    }

    #[test]
    fn unrelated_cache_metadata_does_not_exhaust_publication_inventory() {
        let body = "x".repeat(15_000_000 / PAGE_SIZE);
        let cache = format!(r#","tag_name":"lean-modules-cache","body":"{body}""#);
        let pages = INVENTORY_BYTES / (PAGE_SIZE * body.len()) + 1;
        let final_page = pages + 1;
        let result = collect(
            |page, size| {
                assert_eq!(size, PAGE_SIZE);
                if page == final_page {
                    return Ok(serde_json::to_vec(&[
                        json!({"id":page * PAGE_SIZE,"tag_name":"truth-release-final","assets":[{"size":42}]}),
                        json!({"id":page * PAGE_SIZE + 1,"tag_name":"lean-cache-v2-report","assets":[{"size":43}]}),
                    ])
                    .unwrap());
                }
                let mut raw = String::with_capacity(PAGE_SIZE * (cache.len() + 24));
                raw.push('[');
                for n in 0..PAGE_SIZE {
                    if n > 0 {
                        raw.push(',');
                    }
                    use std::fmt::Write;
                    write!(raw, r#"{{"id":{}{cache}}}"#, page * PAGE_SIZE + n).unwrap();
                }
                raw.push(']');
                Ok(raw.into_bytes())
            },
            |row| needed_by_pages("the-omega-institute/trureturing", row),
        )
        .unwrap();
        assert_eq!(result.as_array().unwrap().len(), 2);
        assert_eq!(result[0]["assets"][0]["size"], 42);
        assert_eq!(result[1]["assets"][0]["size"], 43);
    }

    #[test]
    fn invalid_or_incomplete_inventory_is_never_returned_as_empty_or_partial() {
        for raw in [
            b"{}".to_vec(),
            b"[{\"id\":1,\"id\":2}]".to_vec(),
            b"[{\"id\":1,\"assets\":[{\"name\":\"a\",\"name\":\"b\"}]}]".to_vec(),
            b"[{}]".to_vec(),
            vec![b' '; PAGE_BYTES + 1],
            serde_json::to_vec(&vec![json!({"id":1}); PAGE_SIZE + 1]).unwrap(),
        ] {
            assert!(collect(|_, _| Ok(raw.clone()), |_| true).is_err());
        }
        assert!(collect(|_, _| Err("offline".into()), |_| true).is_err());
        assert!(
            collect(
                |_, _| Ok(serde_json::to_vec(
                    &(1..=PAGE_SIZE)
                        .map(|id| json!({"id":id}))
                        .collect::<Vec<_>>()
                )
                .unwrap()),
                |_| true
            )
            .is_err()
        );
    }

    #[test]
    fn repository_cannot_redirect_credentials() {
        for repo in [
            "owner/repo/other",
            "../repo",
            "owner/..",
            "https://evil.test/repo",
            "owner/repo?x",
        ] {
            assert!(fetch(repo, "secret").is_err());
        }
    }
}
