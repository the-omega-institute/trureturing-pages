//! Bounded public history reads for the existing architecture renderer.
use crate::observation_read::{ReadError, attempts};
use reqwest::{Url, blocking::Client};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};
const CAP: u64 = 16 * 1024 * 1024;

fn target(base: &str, path: &str) -> Result<Url, String> {
    let base = Url::parse(base).map_err(|_| "invalid history base URL")?;
    if (base.as_str() != "https://www.trureturing.org/"
        && !(base.scheme() == "http" && matches!(base.host_str(), Some("localhost" | "127.0.0.1"))))
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err("foreign public history origin".into());
    }
    if path != "data/architecture-history.v1.json" {
        let digest = path
            .strip_prefix("data/architecture/")
            .and_then(|s| s.strip_suffix(".json"))
            .ok_or("foreign public history path")?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("invalid public history snapshot path".into());
        }
    }
    base.join(path).map_err(|_| "invalid history path".into())
}
fn response(status: u16, bytes: &[u8]) -> Result<Value, ReadError> {
    if matches!(status, 429 | 500 | 502 | 503 | 504) {
        return Err(ReadError::Transient(format!("history HTTP {status}")));
    }
    if status == 404 {
        return Ok(json!({"status":404}));
    }
    if status != 200 {
        return Err(ReadError::Permanent(format!("history HTTP {status}")));
    }
    if bytes.len() as u64 > CAP {
        return Err(ReadError::Permanent("history exceeds byte bound".into()));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| ReadError::Permanent("invalid history UTF-8".into()))?;
    // The renderer still validates exact SHA-256, schema and release bindings.
    Ok(json!({"status":200,"body":text}))
}
pub fn fetch(base: &str, path: &str) -> Result<Value, String> {
    let url = target(base, path)?;
    if path != "data/architecture-history.v1.json"
        && let Some(root) = std::env::var_os("PAGES_ARCHIVE_CACHE")
        && let Some(raw) = crate::archive_cache::read(std::path::Path::new(&root), path)?
    {
        return response(200, &raw).map_err(|_| "cached architecture body is invalid".into());
    }
    if base == "https://www.trureturing.org/" && path != "data/architecture-history.v1.json" {
        let raw = crate::archive_store::fetch_public(base, path)?;
        return response(200, &raw).map_err(|_| "archive architecture body is invalid".into());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("pages-native-history-read")
        .build()
        .map_err(|_| "could not initialize history reader")?;
    attempts(
        || {
            let result = client
                .get(url.clone())
                .header("Cache-Control", "no-cache")
                .send()
                .map_err(|_| ReadError::Transient("history request failed".into()))?;
            let status = result.status().as_u16();
            if status != 200 {
                return response(status, &[]);
            }
            let mut bytes = Vec::new();
            result
                .take(CAP + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| ReadError::Transient("history body read interrupted".into()))?;
            response(status, &bytes)
        },
        std::thread::sleep,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_snapshot_retries_then_returns_exact_original_bytes() {
        let mut calls = 0;
        let mut waits = vec![];
        let value = attempts(
            || {
                calls += 1;
                response(if calls < 3 { 503 } else { 200 }, b"{\"schema\":1}\n")
            },
            |d| waits.push(d),
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(value["body"], "{\"schema\":1}\n");
        assert_eq!(waits.len(), 2);
    }
    #[test]
    fn exhausted_or_permanent_snapshot_errors_never_become_empty_history() {
        for code in [503, 403, 404, 302] {
            let mut calls = 0;
            let result = attempts(
                || {
                    calls += 1;
                    response(code, &[])
                },
                |_| {},
            );
            assert_eq!(calls, if code == 503 { 3 } else { 1 });
            if code == 404 {
                assert_eq!(result.unwrap()["status"], 404)
            } else {
                assert!(result.is_err())
            }
        }
        assert!(response(200, &vec![b' '; CAP as usize + 1]).is_err());
        assert!(response(200, &[255]).is_err());
    }
    #[test]
    fn only_the_canonical_site_and_bound_history_paths_are_allowed() {
        assert!(
            target(
                "https://www.trureturing.org/",
                "data/architecture-history.v1.json"
            )
            .is_ok()
        );
        assert!(
            target(
                "http://127.0.0.1:1234/",
                "data/architecture-history.v1.json"
            )
            .is_ok()
        );
        for base in [
            "https://evil.test/",
            "http://www.trureturing.org/",
            "https://secret@www.trureturing.org/",
            "https://www.trureturing.org/?x",
        ] {
            assert!(target(base, "data/architecture-history.v1.json").is_err());
        }
        for path in [
            "../secret",
            "https://evil.test/",
            "data/architecture/../../secret.json",
            "data/architecture/foo.json",
        ] {
            assert!(target("https://www.trureturing.org/", path).is_err());
        }
    }
}
