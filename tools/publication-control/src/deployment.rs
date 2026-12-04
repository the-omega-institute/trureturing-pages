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
pub fn progress(value: &Value) -> Result<Progress, String> {
    match value["status"].as_str() {
        Some("succeed") => Ok(Progress::Succeeded),
        Some(
            "deployment_failed"
            | "deployment_perms_error"
            | "deployment_content_failed"
            | "deployment_cancelled"
            | "deployment_lost",
        ) => Ok(Progress::Failed),
        Some(
            "queued"
            | "deployment_queued"
            | "deployment_pending"
            | "deployment_in_progress"
            | "syncing_files"
            | "waiting"
            | "pending"
            | "unknown_status"
            | "not_found"
            | "deployment_attempt_error",
        ) => Ok(Progress::Pending),
        _ => Err("unknown Pages deployment status".into()),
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
        assert!(progress(&json!({"status":"success"})).is_err());
        assert!(progress(&json!({})).is_err());
    }
}
