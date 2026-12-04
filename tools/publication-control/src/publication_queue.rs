//! Fair wake-ups for the existing serialized, one-release publication pipeline.
use crate::health::{PAGES, Reader};
use serde_json::{Value, json};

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

/// A presentation refresh consumes the oldest eligible release first. The
/// existing rebuild-current path is used only after a valid empty plan.
pub fn select(plan: &Value) -> Result<Value, String> {
    if plan["schema_version"] != "pages-release-reconciliation.v1" || plan["limit"] != 1 {
        return Err("expected a bounded release reconciliation plan".into());
    }
    let selected = plan["selected"].as_array().ok_or("selection missing")?;
    if selected.len() > 1 {
        return Err("publication selection exceeds one release".into());
    }
    if let Some(first) = selected.first() {
        if !hex(&first["digest"], "sha256:", 64) || !hex(&first["source_commit"], "", 40) {
            return Err("invalid selected release identity".into());
        }
        Ok(
            json!({"refresh_current":false,"should_build":true,"release_digest":first["digest"],
            "source_commit":first["source_commit"],"rebuild":false}),
        )
    } else {
        Ok(json!({"refresh_current":true}))
    }
}

/// Only a completed successful deployment earns a continuation. A no-op,
/// admission deferral, failed build, or cancelled run cannot form a busy loop.
pub fn deployed(reader: &mut impl Reader, run_id: u64) -> Result<bool, String> {
    if run_id == 0 {
        return Err("missing publication run identity".into());
    }
    let run = reader.get(&format!("repos/{PAGES}/actions/runs/{run_id}"))?;
    if run["id"] != run_id
        || run["head_branch"] != "dev"
        || run["path"] != ".github/workflows/pages.yml"
        || run["head_repository"]["full_name"] != PAGES
        || !matches!(
            run["event"].as_str(),
            Some("workflow_dispatch" | "repository_dispatch")
        )
    {
        return Err("foreign publication continuation".into());
    }
    if run["status"] != "completed" || run["conclusion"] != "success" {
        return Ok(false);
    }
    let attempt = run["run_attempt"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("missing run attempt")?;
    let jobs = reader.get(&format!(
        "repos/{PAGES}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"
    ))?;
    let rows = jobs["jobs"].as_array().ok_or("missing publication jobs")?;
    if rows.len() > 100 || jobs["total_count"].as_u64() != Some(rows.len() as u64) {
        return Err("incomplete publication jobs".into());
    }
    let deploys: Vec<_> = rows.iter().filter(|j| j["name"] == "deploy").collect();
    if deploys.len() != 1 {
        return Err("expected one canonical deploy job".into());
    }
    Ok(deploys[0]["status"] == "completed" && deploys[0]["conclusion"] == "success")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Fake(VecDeque<Value>);
    impl Reader for Fake {
        fn get(&mut self, _: &str) -> Result<Value, String> {
            self.0.pop_front().ok_or("unexpected API request".into())
        }
    }
    fn run() -> Value {
        json!({"id":100,"run_attempt":2,"head_branch":"dev","path":".github/workflows/pages.yml",
            "head_repository":{"full_name":PAGES},"event":"workflow_dispatch","status":"completed","conclusion":"success"})
    }
    fn jobs(conclusion: &str) -> Value {
        json!({"total_count":1,"jobs":[{"name":"deploy","status":"completed","conclusion":conclusion}]})
    }
    #[test]
    fn refresh_advances_oldest_selection_and_rebuilds_only_when_empty() {
        let mut plan = json!({"schema_version":"pages-release-reconciliation.v1","limit":1,
            "selected":[{"digest":format!("sha256:{}", "b".repeat(64)),"source_commit":"a".repeat(40)}]});
        assert_eq!(select(&plan).unwrap()["refresh_current"], false);
        plan["selected"] = json!([]);
        // Legacy entries blocked before the archived tip are not eligible.
        plan["blocked"] = json!([{"reason":"source_at_or_before_archived_tip"}]);
        assert_eq!(select(&plan).unwrap()["refresh_current"], true);
        plan["limit"] = json!(2);
        assert!(select(&plan).is_err());
        assert!(select(&json!({})).is_err());
    }
    #[test]
    fn malformed_or_multiple_selections_cannot_fall_back_to_old_release() {
        for selected in [json!([{}]), json!([{}, {}]), json!(null)] {
            assert!(select(&json!({"schema_version":"pages-release-reconciliation.v1","limit":1,"selected":selected})).is_err());
        }
    }
    #[test]
    fn successful_publish_continues_but_skipped_or_failed_deploy_stops() {
        for (conclusion, expected) in [
            ("success", true),
            ("skipped", false),
            ("failure", false),
            ("cancelled", false),
        ] {
            assert_eq!(
                deployed(&mut Fake(VecDeque::from([run(), jobs(conclusion)])), 100).unwrap(),
                expected
            );
        }
        let mut failed = run();
        failed["conclusion"] = json!("failure");
        assert!(!deployed(&mut Fake(VecDeque::from([failed])), 100).unwrap());
    }
    #[test]
    fn foreign_runs_and_incomplete_job_inventories_fail_closed() {
        for (key, value) in [
            ("head_branch", json!("feature")),
            ("path", json!(".github/workflows/ci.yml")),
            ("event", json!("pull_request")),
            ("head_repository", json!({"full_name":"foreign/repo"})),
            ("id", json!(101)),
        ] {
            let mut foreign = run();
            foreign[key] = value;
            assert!(deployed(&mut Fake(VecDeque::from([foreign])), 100).is_err());
        }
        let mut incomplete = jobs("success");
        incomplete["total_count"] = json!(101);
        assert!(deployed(&mut Fake(VecDeque::from([run(), incomplete])), 100).is_err());
    }
}
