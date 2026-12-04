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

/// Completion jobs explicitly dispatch their fixed downstream workflows.
/// Failed and empty publications notify observers but never extend the queue.
pub fn completion(
    reader: &mut impl Reader,
    run_id: u64,
    attempt: u64,
) -> Result<Vec<Value>, String> {
    if run_id == 0 || attempt == 0 {
        return Err("missing completion run identity".into());
    }
    let run = reader.get(&format!("repos/{PAGES}/actions/runs/{run_id}"))?;
    if run["id"] != run_id
        || run["head_branch"] != "dev"
        || run["head_repository"]["full_name"] != PAGES
        || run["run_attempt"] != attempt
        || run["status"] != "in_progress"
    {
        return Err("foreign publication continuation".into());
    }
    let (required, current_job, target, input) = match run["path"].as_str() {
        Some(".github/workflows/pages.yml")
            if matches!(
                run["event"].as_str(),
                Some("workflow_dispatch" | "repository_dispatch")
            ) =>
        {
            (
                &[
                    "admission",
                    "prepare",
                    "deploy",
                    "publish-observation",
                    "request-translations",
                ][..],
                "complete-publication",
                "pipeline-health.yml",
                "publication_run_id",
            )
        }
        Some(".github/workflows/pipeline-health.yml")
            if matches!(
                run["event"].as_str(),
                Some("workflow_dispatch" | "schedule")
            ) =>
        {
            (
                &["observe"][..],
                "request-display",
                "display-monitor.yml",
                "health_run_id",
            )
        }
        _ => return Err("foreign completion workflow or event".into()),
    };
    let jobs = reader.get(&format!(
        "repos/{PAGES}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"
    ))?;
    let rows = jobs["jobs"].as_array().ok_or("missing publication jobs")?;
    if rows.len() > 100 || jobs["total_count"].as_u64() != Some(rows.len() as u64) {
        return Err("incomplete publication jobs".into());
    }
    let current: Vec<_> = rows.iter().filter(|j| j["name"] == current_job).collect();
    if current.len() != 1 || current[0]["status"] != "in_progress" {
        return Err("completion job is not active".into());
    }
    // Failed-job reruns can inherit completed prerequisites from an earlier
    // attempt of this immutable run. The completion job itself is always bound
    // to the current attempt; inherited jobs can never come from a future one.
    let inherited = if attempt > 1
        && required
            .iter()
            .any(|name| !rows.iter().any(|j| j["name"] == *name))
    {
        let value = reader.get(&format!(
            "repos/{PAGES}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"
        ))?;
        let entries = value["jobs"]
            .as_array()
            .ok_or("inherited prerequisites missing")?;
        if entries.len() > 100 || value["total_count"].as_u64() != Some(entries.len() as u64) {
            return Err("incomplete inherited prerequisite inventory".into());
        }
        value
    } else {
        json!({"jobs":[]})
    };
    let mut successful = true;
    for name in required {
        let mut jobs: Vec<_> = rows.iter().filter(|j| j["name"] == *name).collect();
        if jobs.is_empty() {
            jobs = inherited["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|j| j["name"] == *name)
                .collect();
            if jobs.iter().any(|j| {
                j["run_attempt"]
                    .as_u64()
                    .is_none_or(|n| n == 0 || n >= attempt)
            }) {
                return Err("invalid inherited prerequisite attempt".into());
            }
        }
        if jobs.len() != 1 || jobs[0]["status"] != "completed" {
            return Err("completion prerequisite is missing, duplicated or still running".into());
        }
        successful &= jobs[0]["conclusion"] == "success";
    }
    let mut inputs = serde_json::Map::new();
    inputs.insert(input.into(), run_id.to_string().into());
    let mut dispatches = vec![json!({"workflow":target,"inputs":inputs})];
    if target == "pipeline-health.yml" && successful {
        dispatches.push(json!({"workflow":"pages.yml","inputs":{"reconcile":"true"}}));
    }
    Ok(dispatches)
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
            "head_repository":{"full_name":PAGES},"event":"workflow_dispatch","status":"in_progress"})
    }
    fn jobs(conclusion: &str) -> Value {
        let mut rows:Vec<_>=["admission","prepare","deploy","publish-observation","request-translations"].iter()
            .map(|name|json!({"name":name,"status":"completed","conclusion":if *name=="deploy"{conclusion}else{"success"}})).collect();
        rows.push(json!({"name":"complete-publication","status":"in_progress"}));
        json!({"total_count":rows.len(),"jobs":rows})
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
    fn all_publications_notify_health_but_only_successful_ingestion_continues() {
        for (conclusion, expected) in [
            ("success", true),
            ("skipped", false),
            ("failure", false),
            ("cancelled", false),
        ] {
            let plan =
                completion(&mut Fake(VecDeque::from([run(), jobs(conclusion)])), 100, 2).unwrap();
            assert_eq!(
                plan[0],
                json!({"workflow":"pipeline-health.yml","inputs":{"publication_run_id":"100"}})
            );
            assert_eq!(plan.len(), if expected { 2 } else { 1 });
        }
    }
    #[test]
    fn failed_observation_still_requests_public_display_without_looping() {
        let mut run = run();
        run["path"] = json!(".github/workflows/pipeline-health.yml");
        let jobs = json!({"total_count":2,"jobs":[{"name":"observe","status":"completed","conclusion":"failure"},
            {"name":"request-display","status":"in_progress"}]});
        assert_eq!(
            completion(&mut Fake(VecDeque::from([run, jobs])), 100, 2).unwrap(),
            vec![json!({"workflow":"display-monitor.yml","inputs":{"health_run_id":"100"}})]
        );
    }
    #[test]
    fn failed_job_rerun_can_inherit_only_older_completed_prerequisites() {
        let current = json!({"total_count":1,"jobs":[{"name":"complete-publication","status":"in_progress"}]});
        let mut inherited = jobs("success");
        for job in inherited["jobs"].as_array_mut().unwrap() {
            job["run_attempt"] = json!(1);
        }
        assert_eq!(
            completion(
                &mut Fake(VecDeque::from([run(), current.clone(), inherited.clone()])),
                100,
                2
            )
            .unwrap()
            .len(),
            2
        );
        inherited["jobs"][2]["run_attempt"] = json!(3);
        assert!(
            completion(
                &mut Fake(VecDeque::from([run(), current, inherited])),
                100,
                2
            )
            .is_err()
        );
    }
    #[test]
    fn foreign_runs_and_incomplete_job_inventories_fail_closed() {
        for (key, value) in [
            ("head_branch", json!("feature")),
            ("path", json!(".github/workflows/ci.yml")),
            ("event", json!("pull_request")),
            ("head_repository", json!({"full_name":"foreign/repo"})),
            ("id", json!(101)),
            ("run_attempt", json!(1)),
            ("status", json!("completed")),
        ] {
            let mut foreign = run();
            foreign[key] = value;
            assert!(completion(&mut Fake(VecDeque::from([foreign])), 100, 2).is_err());
        }
        let mut incomplete = jobs("success");
        incomplete["total_count"] = json!(101);
        assert!(completion(&mut Fake(VecDeque::from([run(), incomplete])), 100, 2).is_err());
        let mut unfinished = jobs("success");
        unfinished["jobs"][2]["status"] = json!("in_progress");
        assert!(completion(&mut Fake(VecDeque::from([run(), unfinished])), 100, 2).is_err());
    }
}
