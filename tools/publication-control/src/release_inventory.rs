//! Bounded release metadata reads. Large module-cache releases share this API
//! with truth publications, so a hundred releases can exceed the byte budget.
use reqwest::blocking::Client;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{collections::HashSet, fmt, io::Read, time::Duration};

pub const PAGE_SIZE: usize = 10;
pub const PAGE_BYTES: usize = 16 * 1024 * 1024;
const INVENTORY_BYTES: usize = 128 * 1024 * 1024;
const MAX_PAGES: usize = 1000;
const PAGINATION_RETRIES: usize = 3;
const CHANGED: &str = "release listing changed during pagination; retry the observation";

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

pub fn collect(mut read: impl FnMut(usize) -> Result<Vec<u8>, String>) -> Result<Value, String> {
    let mut releases = Vec::new();
    let mut ids = HashSet::new();
    let mut total = 0;
    for page in 1..=MAX_PAGES {
        let raw = read(page)?;
        if raw.len() > PAGE_BYTES {
            return Err(format!("release page {page} exceeds 16 MiB metadata bound"));
        }
        total += raw.len();
        if total > INVENTORY_BYTES {
            return Err("release inventory exceeds 128 MiB metadata bound".into());
        }
        let Strict(value) = serde_json::from_slice(&raw)
            .map_err(|e| format!("invalid release page {page}: {e}"))?;
        let rows = value.as_array().ok_or("release listing must be an array")?;
        if rows.len() > PAGE_SIZE {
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
            releases.push(row.clone());
        }
        if rows.len() < PAGE_SIZE {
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
    observe_consistent(
        |pagination_attempt, page| {
            for attempt in 0..3 {
                let mut request = client
                    .get(format!(
                        "https://api.github.com/repos/{repository}/releases"
                    ))
                    .header("Accept", "application/vnd.github+json")
                    .header("Cache-Control", "no-cache")
                    .query(&[
                        ("per_page", PAGE_SIZE.to_string()),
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
    )
}

fn observe_consistent(
    mut read: impl FnMut(usize, usize) -> Result<Vec<u8>, String>,
    mut pause: impl FnMut(Duration),
) -> Result<Value, String> {
    for pagination_attempt in 0..PAGINATION_RETRIES {
        let result = collect(|page| read(pagination_attempt, page));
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
            |attempt, page| {
                reads.push((attempt, page));
                Ok(match (attempt, page) {
                    (0, 1) => rows(1, PAGE_SIZE),
                    (0, 2) => rows(10, 1), // New release shifted the second page.
                    (1, 1) => rows(100, PAGE_SIZE),
                    (1, 2) => rows(110, 1),
                    _ => panic!("unexpected observation read"),
                })
            },
            |wait| waits.push(wait),
        )
        .unwrap();
        assert_eq!(reads, [(0, 1), (0, 2), (1, 1), (1, 2)]);
        assert_eq!(waits, [Duration::from_secs(1)]);
        assert_eq!(result.as_array().unwrap().len(), 11);
        assert_eq!(result[0]["id"], 100);
        assert_eq!(result[10]["id"], 110);
    }

    #[test]
    fn repeatedly_moving_listing_exhausts_three_observations_without_partial_success() {
        let mut starts = Vec::new();
        let result = observe_consistent(
            |attempt, page| {
                if page == 1 {
                    starts.push(attempt);
                }
                Ok(rows(1, if page == 1 { PAGE_SIZE } else { 1 }))
            },
            |_| {},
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
            vec![b' '; PAGE_BYTES + 1],
        ] {
            let mut reads = 0;
            assert!(
                observe_consistent(
                    |_, _| {
                        reads += 1;
                        Ok(raw.clone())
                    },
                    |_| panic!("invalid data retried")
                )
                .is_err()
            );
            assert_eq!(reads, 1);
        }
        let mut reads = 0;
        assert!(
            observe_consistent(
                |_, _| {
                    reads += 1;
                    Err("offline".into())
                },
                |_| panic!("page failure restarted observation")
            )
            .is_err()
        );
        assert_eq!(reads, 1);
    }

    #[test]
    fn reads_every_page_and_preserves_publication_and_asset_metadata() {
        let mut pages = Vec::new();
        let result = collect(|page| {
            pages.push(page);
            let start = (page - 1) * PAGE_SIZE;
            Ok(serde_json::to_vec(&(start..(start + PAGE_SIZE).min(21)).map(|i|
                json!({"id":i+1,"tag_name":format!("release-{i}"),"assets":[{"size":42}],"draft":false}))
                .collect::<Vec<_>>()).unwrap())
        }).unwrap();
        assert_eq!(pages, [1, 2, 3]);
        assert_eq!(result.as_array().unwrap().len(), 21);
        assert_eq!(result[20]["assets"][0]["size"], 42);
    }

    #[test]
    fn cache_metadata_can_exceed_old_hundred_release_bound_in_total() {
        let body = "x".repeat(900_000);
        let result = collect(|page| {
            Ok(serde_json::to_vec(
                &(0..if page <= 2 { PAGE_SIZE } else { 0 })
                    .map(|i| json!({"id":page*PAGE_SIZE+i,"body":body}))
                    .collect::<Vec<_>>(),
            )
            .unwrap())
        })
        .unwrap();
        assert_eq!(result.as_array().unwrap().len(), 20);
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
            assert!(collect(|_| Ok(raw.clone())).is_err());
        }
        assert!(collect(|_| Err("offline".into())).is_err());
        assert!(
            collect(|_| Ok(serde_json::to_vec(
                &(1..=PAGE_SIZE)
                    .map(|id| json!({"id":id}))
                    .collect::<Vec<_>>()
            )
            .unwrap()))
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
