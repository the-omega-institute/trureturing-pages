//! Publish exactly the artifact returned by upload-pages-artifact.
use serde_json::Value;

pub const REPOSITORY: &str = "the-omega-institute/trureturing-pages";
const REPOSITORY_ID: u64 = 1333823910;
pub const PUBLICATION_TIMEOUT_SECONDS: u64 = 25 * 60;
pub const DEPLOY_JOB_MINUTES: i64 = 75;

/// A new upload can precede its public metadata. Never retry writes or turn
/// missing Pages deployment resources into evidence of continuing progress.
pub fn retryable_read(method: &str, path: &str, status: Option<u16>) -> bool {
    method == "GET"
        && (status.is_none()
            || matches!(status, Some(429 | 500 | 502 | 503 | 504))
            || status == Some(404) && path.starts_with("actions/artifacts/"))
}

pub fn validate_artifact(value: &Value, artifact: u64, run: u64, sha: &str) -> Result<(), String> {
    if artifact == 0
        || run == 0
        || sha.len() != 40
        || !sha
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err("invalid deployment coordinate".into());
    }
    if value["id"].as_u64() != Some(artifact)
        || value["name"] != "github-pages"
        || value["expired"] != false
        || value["size_in_bytes"].as_u64().unwrap_or(0) == 0
        || value["workflow_run"]["id"].as_u64() != Some(run)
        || value["workflow_run"]["head_sha"] != sha
        || value["workflow_run"]["head_branch"] != "dev"
        || value["workflow_run"]["repository_id"].as_u64() != Some(REPOSITORY_ID)
        || value["workflow_run"]["head_repository_id"].as_u64() != Some(REPOSITORY_ID)
    {
        return Err("uploaded Pages artifact does not match this dev workflow run".into());
    }
    Ok(())
}

pub enum Progress {
    Pending,
    Succeeded,
    Failed,
}
fn checked_id(id: String) -> Result<String, String> {
    if id.is_empty()
        || id.len() > 128
        || id == "0"
        || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err("invalid Pages deployment locator".into());
    }
    Ok(id)
}
/// The response ID is authoritative, as in the official Pages client. Status
/// URL formats need not agree with that ID and are never followed when it exists.
/// Without an ID, accept only a locator bound to this exact repository.
pub fn created_id(value: &Value) -> Result<String, String> {
    match &value["id"] {
        Value::String(s) if !s.is_empty() => return checked_id(s.clone()),
        Value::Number(n) => {
            return checked_id(
                n.as_u64()
                    .filter(|n| *n > 0)
                    .ok_or("invalid numeric Pages deployment ID")?
                    .to_string(),
            );
        }
        Value::Null | Value::String(_) => {}
        _ => return Err("invalid Pages deployment ID type".into()),
    }
    let location = value["status_url"]
        .as_str()
        .ok_or("Pages creation has no deployment locator")?;
    let base = reqwest::Url::parse("https://api.github.com/").unwrap();
    let url = base
        .join(location)
        .map_err(|_| "invalid Pages status URL")?;
    if url.scheme() != "https"
        || url.host_str() != Some("api.github.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("foreign Pages status URL".into());
    }
    let named = format!("/repos/{REPOSITORY}/pages/deployments/");
    let numeric = format!("/repositories/{REPOSITORY_ID}/pages/deployments/");
    let tail = url
        .path()
        .strip_prefix(&named)
        .or_else(|| url.path().strip_prefix(&numeric))
        .ok_or("foreign Pages status URL")?
        .trim_end_matches('/');
    checked_id(tail.strip_suffix("/status").unwrap_or(tail).to_owned())
}
pub fn progress(value: &Value) -> Result<Progress, String> {
    if !value.is_object() {
        return Err("invalid Pages status response".into());
    }
    match value["status"].as_str() {
        Some("succeed") => Ok(Progress::Succeeded),
        Some(
            "deployment_failed"
            | "deployment_perms_error"
            | "deployment_content_failed"
            | "deployment_cancelled"
            | "deployment_lost",
        ) => Ok(Progress::Failed),
        // GitHub can add intermediate states, and its just-created resource
        // can briefly have no status. Neither is publication evidence. Keep
        // observing within the existing deadline rather than cancelling it.
        Some(status) if status.len() <= 128 && !status.chars().any(char::is_control) => {
            Ok(Progress::Pending)
        }
        None if value["status"].is_null() => Ok(Progress::Pending),
        _ => Err("malformed Pages deployment status".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn delayed_upload_metadata_can_retry_without_replaying_publication_writes() {
        assert!(retryable_read("GET", "actions/artifacts/42", Some(404)));
        assert!(retryable_read("GET", "pages/deployments/a", Some(503)));
        assert!(retryable_read("GET", "actions/artifacts/42", None));
        for (method, path, status) in [
            ("POST", "pages/deployments", None),
            ("POST", "pages/deployments", Some(503)),
            ("POST", "pages/deployments", Some(404)),
            ("GET", "pages/deployments/a", Some(404)),
            ("GET", "actions/artifacts/42", Some(403)),
        ] {
            assert!(!retryable_read(method, path, status));
        }
    }
    fn artifact() -> Value {
        json!({"id":42,"name":"github-pages","expired":false,"size_in_bytes":123,
            "workflow_run":{"id":7,"head_sha":"a".repeat(40),"head_branch":"dev",
                "repository_id":1333823910_u64,"head_repository_id":1333823910_u64}})
    }
    #[test]
    fn accepts_only_the_uploaded_artifact_bound_to_this_run_and_revision() {
        let source = artifact();
        assert!(validate_artifact(&source, 42, 7, &"a".repeat(40)).is_ok());
        for (key, value) in [
            ("id", json!(43)),
            ("name", json!("other")),
            ("expired", json!(true)),
            ("size_in_bytes", json!(0)),
        ] {
            let mut wrong = source.clone();
            wrong[key] = value;
            assert!(validate_artifact(&wrong, 42, 7, &"a".repeat(40)).is_err());
        }
        for (key, value) in [
            ("id", json!(8)),
            ("head_sha", json!("b".repeat(40))),
            ("head_branch", json!("untrusted")),
            ("repository_id", json!(99)),
            ("head_repository_id", json!(99)),
        ] {
            let mut wrong = source.clone();
            wrong["workflow_run"][key] = value;
            assert!(validate_artifact(&wrong, 42, 7, &"a".repeat(40)).is_err());
        }
        assert!(validate_artifact(&source, 42, 7, "dev").is_err());
        assert!(validate_artifact(&json!({}), 42, 7, &"a".repeat(40)).is_err());
    }
    #[test]
    fn only_explicit_service_success_confirms_deployment() {
        assert!(matches!(
            progress(&json!({"status":"succeed"})).unwrap(),
            Progress::Succeeded
        ));
        assert!(matches!(
            progress(&json!({"status":"syncing_files"})).unwrap(),
            Progress::Pending
        ));
        assert!(matches!(
            progress(&json!({"status":"deployment_content_failed"})).unwrap(),
            Progress::Failed
        ));
        for value in [
            json!({"status":"success"}),
            json!({"status":"new_service_transition"}),
            json!({"status":""}),
            json!({}),
            json!({"status":null}),
        ] {
            assert!(matches!(progress(&value).unwrap(), Progress::Pending));
        }
        assert!(progress(&json!({"status":42})).is_err());
        assert!(progress(&json!([])).is_err());
    }
    #[test]
    fn creation_locator_prefers_ids_and_accepts_scoped_url_fallback() {
        let url = format!("https://api.github.com/repos/{REPOSITORY}/pages/deployments/42");
        for value in [
            json!({"id":42,"status_url":url}),
            json!({"id":"42"}),
            json!({"status_url":url}),
            json!({"id":"42","status_url":format!("{url}/status")}),
            json!({"status_url":format!("https://api.github.com/repositories/{REPOSITORY_ID}/pages/deployments/42/status")}),
            json!({"status_url":format!("/repos/{REPOSITORY}/pages/deployments/42")}),
        ] {
            assert_eq!(created_id(&value).unwrap(), "42");
        }
        for value in [
            json!({}),
            json!({"id":0}),
            json!({"id":"x/y"}),
            json!({"status_url":"https://foreign.test/42"}),
            json!({"status_url":format!("{url}?foreign=1")}),
            json!({"status_url":"https://api.github.com/repositories/99/pages/deployments/42"}),
        ] {
            assert!(created_id(&value).is_err());
        }
    }
    #[test]
    fn unused_status_url_metadata_cannot_block_or_redirect_a_valid_id() {
        for status_url in [
            json!("https://api.github.com/repositories/1333823910/pages/deployments/42/status"),
            json!("https://foreign.test/unused"),
            json!(null),
            json!({"unexpected":"metadata"}),
        ] {
            assert_eq!(
                created_id(&json!({"id":"43","status_url":status_url})).unwrap(),
                "43"
            );
        }
    }
}
