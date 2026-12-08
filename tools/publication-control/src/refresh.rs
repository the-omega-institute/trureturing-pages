//! Compare rendering inputs before restoring or uploading a complete site.
use crate::observation_read::{ReadError, attempts};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{io::Read, time::Duration};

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
fn validate_inputs(value: &Value) -> Result<(), String> {
    if !hex(&value["build_key"], "", 64) {
        return Err("invalid generation fingerprint".into());
    }
    let files = value["source_files"]
        .as_object()
        .filter(|v| !v.is_empty())
        .ok_or("missing presentation input fingerprints")?;
    for (path, key) in files {
        if path.starts_with('/')
            || path.contains(['\\', ':'])
            || path
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == "..")
            || !hex(key, "", 64)
        {
            return Err("invalid presentation fingerprint coordinate".into());
        }
    }
    Ok(())
}
pub fn proof(input: &Value, manifest: &Value) -> Result<Value, String> {
    validate_inputs(input)?;
    if manifest["schema"] != "pages-deployment-manifest.v1"
        || !hex(&manifest["release_digest"], "sha256:", 64)
        || !hex(&manifest["source_commit"], "", 40)
        || !hex(&manifest["pages_commit"], "", 40)
    {
        return Err("invalid refresh manifest".into());
    }
    Ok(
        json!({"schema_version":"pages-render-inputs.v1","release_digest":manifest["release_digest"],
        "source_commit":manifest["source_commit"],"pages_commit":manifest["pages_commit"],
        "build_key":input["build_key"],"source_files":input["source_files"]}),
    )
}
pub fn decide(input: &Value, manifest: &Value, published: Option<&Value>) -> Result<Value, String> {
    let expected = proof(input, manifest)?;
    let Some(published) = published else {
        return Ok(json!({"refresh_needed":true,"reason":"render-input-proof-missing"}));
    };
    if published["schema_version"] != "pages-render-inputs.v1" {
        return Err("invalid published render-input proof".into());
    }
    validate_inputs(published)?;
    if !hex(&published["release_digest"], "sha256:", 64)
        || !hex(&published["source_commit"], "", 40)
        || !hex(&published["pages_commit"], "", 40)
    {
        return Err("invalid published refresh identity".into());
    }
    let bound = ["release_digest", "source_commit", "pages_commit"]
        .iter()
        .all(|k| published[*k] == expected[*k]);
    let same = bound
        && published["build_key"] == input["build_key"]
        && published["source_files"] == input["source_files"];
    Ok(
        json!({"refresh_needed":!same,"reason":if same{"unchanged-render-inputs"}else{"render-inputs-or-publication-changed"},
        "release_digest":manifest["release_digest"],"source_commit":manifest["source_commit"]}),
    )
}
pub fn observe(input: &Value) -> Result<Value, String> {
    validate_inputs(input)?;
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("pages-incremental-refresh")
        .build()
        .map_err(|e| e.to_string())?;
    let read = |path: &str, optional: bool| {
        attempts(
            || {
                let response = client
                    .get(format!("https://www.trureturing.org/{path}"))
                    .query(&[("refresh", chrono::Utc::now().timestamp_nanos_opt())])
                    .header("Cache-Control", "no-cache")
                    .send()
                    .map_err(|_| ReadError::Transient("refresh proof request failed".into()))?;
                let status = response.status().as_u16();
                if optional && status == 404 {
                    return Ok(None);
                }
                if matches!(status, 429 | 500 | 502 | 503 | 504) {
                    return Err(ReadError::Transient(format!("refresh proof HTTP {status}")));
                }
                if status != 200 {
                    return Err(ReadError::Permanent(format!("refresh proof HTTP {status}")));
                }
                let mut raw = vec![];
                response
                    .take(4 * 1024 * 1024 + 1)
                    .read_to_end(&mut raw)
                    .map_err(|_| ReadError::Transient("interrupted refresh proof".into()))?;
                if raw.len() > 4 * 1024 * 1024 {
                    return Err(ReadError::Permanent("refresh proof exceeds bound".into()));
                }
                serde_json::from_slice(&raw)
                    .map(Some)
                    .map_err(|_| ReadError::Permanent("invalid refresh proof JSON".into()))
            },
            std::thread::sleep,
        )
    };
    let manifest = read("deployment-manifest.v1.json", false)?.ok_or("missing public manifest")?;
    let published = read("data/pages-render-inputs.v1.json", true)?;
    decide(input, &manifest, published.as_ref())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_identical_bound_inputs_can_skip_a_refresh() {
        let input = json!({"build_key":"a".repeat(64),"source_files":{"assets/translations.json":"b".repeat(64)}});
        let manifest = json!({"schema":"pages-deployment-manifest.v1","release_digest":format!("sha256:{}","c".repeat(64)),"source_commit":"d".repeat(40),"pages_commit":"e".repeat(40)});
        let published = proof(&input, &manifest).unwrap();
        assert_eq!(
            decide(&input, &manifest, Some(&published)).unwrap()["refresh_needed"],
            false
        );
        assert_eq!(
            decide(&input, &manifest, None).unwrap()["refresh_needed"],
            true
        );
        for field in [
            "build_key",
            "source_commit",
            "pages_commit",
            "release_digest",
        ] {
            let mut changed = published.clone();
            changed[field] = json!(match field {
                "build_key" => "f".repeat(64),
                "release_digest" => format!("sha256:{}", "f".repeat(64)),
                _ => "f".repeat(40),
            });
            assert_eq!(
                decide(&input, &manifest, Some(&changed)).unwrap()["refresh_needed"],
                true
            );
        }
        let mut changed = input.clone();
        changed["source_files"]["assets/translations.json"] = json!("f".repeat(64));
        assert_eq!(
            decide(&changed, &manifest, Some(&published)).unwrap()["refresh_needed"],
            true
        );
        assert!(decide(&input, &manifest, Some(&json!({}))).is_err());
    }
}
