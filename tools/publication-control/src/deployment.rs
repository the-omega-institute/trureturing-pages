//! Publish exactly the artifact returned by upload-pages-artifact.
use serde_json::Value;

pub const REPOSITORY: &str = "the-omega-institute/trureturing-pages";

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
        || value["workflow_run"]["repository_id"].as_u64() != Some(1333823910)
        || value["workflow_run"]["head_repository_id"].as_u64() != Some(1333823910)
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
/// Use the locator returned for this creation, never an older build's SHA.
pub fn created_id(value: &Value) -> Result<String, String> {
    let id = match &value["id"] {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(
            n.as_u64()
                .filter(|n| *n > 0)
                .ok_or("invalid numeric Pages deployment ID")?
                .to_string(),
        ),
        _ => return Err("invalid Pages deployment ID type".into()),
    };
    let location = match &value["status_url"] {
        Value::Null => None,
        Value::String(s) => {
            let tail = s
                .strip_prefix(&format!(
                    "https://api.github.com/repos/{REPOSITORY}/pages/deployments/"
                ))
                .ok_or("foreign Pages status URL")?;
            Some(tail.strip_suffix("/status").unwrap_or(tail).to_owned())
        }
        _ => return Err("invalid Pages status URL type".into()),
    };
    if let (Some(id), Some(location)) = (&id, &location)
        && id != location
    {
        return Err("Pages creation ID and status URL disagree".into());
    }
    let id = id
        .or(location)
        .ok_or("Pages creation has no deployment locator")?;
    if id.is_empty()
        || id.len() > 128
        || id == "0"
        || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err("invalid Pages deployment locator".into());
    }
    Ok(id)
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
    fn creation_locator_supports_numeric_ids_and_requires_this_response_binding() {
        let url = format!("https://api.github.com/repos/{REPOSITORY}/pages/deployments/42");
        for value in [
            json!({"id":42,"status_url":url}),
            json!({"id":"42"}),
            json!({"status_url":url}),
            json!({"id":"42","status_url":format!("{url}/status")}),
        ] {
            assert_eq!(created_id(&value).unwrap(), "42");
        }
        for value in [
            json!({}),
            json!({"id":0}),
            json!({"id":"x/y"}),
            json!({"id":43,"status_url":url}),
            json!({"status_url":"https://foreign.test/42"}),
            json!({"status_url":format!("{url}?foreign=1")}),
        ] {
            assert!(created_id(&value).is_err());
        }
    }
}
