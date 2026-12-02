//! Read-only workflow evidence, separate from successful historical deployments.
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

pub const PAGES: &str = "the-omega-institute/trureturing-pages";
pub const UPSTREAM: &str = "the-omega-institute/trureturing";
pub const PATH: &str = "data/pipeline-health.v1.json";
pub const BRANCH: &str = "pages-sync-status";

pub trait Reader {
    fn get(&mut self, path: &str) -> Result<Value, String>;
}

fn workflow_id(reader: &mut impl Reader, repo: &str, file: &str) -> Result<u64, String> {
    let metadata = reader.get(&format!("repos/{repo}/actions/workflows/{file}"))?;
    if metadata["path"] != format!(".github/workflows/{file}") || metadata["state"] != "active" {
        return Err(format!(
            "workflow {file} is unavailable (state: {})",
            metadata["state"]
        ));
    }
    metadata["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or("workflow id missing".into())
}

fn date(value: &Value) -> Result<DateTime<Utc>, String> {
    DateTime::parse_from_rfc3339(value.as_str().ok_or("missing observation time")?)
        .map(|v| v.with_timezone(&Utc))
        .map_err(|_| "invalid observation time".into())
}

fn recent(value: &Value, now: DateTime<Utc>, seconds: i64) -> Result<bool, String> {
    let t = date(value)?;
    Ok(t <= now + Duration::minutes(5) && t >= now - Duration::seconds(seconds))
}

pub fn monitor_ready(reader: &mut impl Reader, now: DateTime<Utc>) -> Result<bool, String> {
    let id = workflow_id(reader, PAGES, "pipeline-health.yml")?;
    let listing = reader.get(&format!(
        "repos/{PAGES}/actions/workflows/{id}/runs?per_page=1"
    ))?;
    let run = listing["workflow_runs"]
        .as_array()
        .and_then(|rows| rows.first())
        .ok_or("health run missing")?;
    if run["head_branch"] != "dev"
        || run["path"] != ".github/workflows/pipeline-health.yml"
        || run["head_repository"]["full_name"] != PAGES
    {
        return Err("foreign health run".into());
    }
    if run["status"] == "completed" {
        return Ok(true);
    }
    let created = date(&run["created_at"])?;
    if created > now + Duration::minutes(5) {
        return Err("future health run".into());
    }
    // A normal running observation is not a fault. A job stuck beyond its
    // ten-minute timeout plus dispatch margin remains eligible for diagnosis.
    Ok(created < now - Duration::minutes(15))
}

pub fn workflow(
    reader: &mut impl Reader,
    repo: &str,
    file: &str,
    now: DateTime<Utc>,
    max_age: Option<i64>,
) -> Result<Value, String> {
    let workflow_id = workflow_id(reader, repo, file)?;
    // Bounded history lets cancelled/superseded and skipped runs coexist with a
    // real failure. A running retry cannot erase the last completed failure.
    for page in 1..=3 {
        let listing = reader.get(&format!(
            "repos/{repo}/actions/workflows/{workflow_id}/runs?per_page=100&page={page}"
        ))?;
        let runs = listing["workflow_runs"]
            .as_array()
            .ok_or("missing workflow runs")?;
        if runs.len() > 100 {
            return Err("workflow inventory exceeds bound".into());
        }
        for run in runs {
            if run["head_branch"] != "dev"
                || run["status"] != "completed"
                || run["event"] == "pull_request"
            {
                continue;
            }
            if run["path"] != format!(".github/workflows/{file}")
                || run["head_repository"]["full_name"] != repo
                || run["status"] != "completed"
                || run["event"] == "pull_request"
            {
                return Err("workflow source identity mismatch".into());
            }
            if matches!(
                run["conclusion"].as_str(),
                Some("cancelled" | "skipped" | "neutral")
            ) {
                continue;
            }
            let id = run["id"].as_u64().ok_or("missing run id")?;
            if date(&run["updated_at"])? > now + Duration::minutes(5) {
                return Err("workflow completion time is in the future".into());
            }
            let healthy = run["conclusion"] == "success"
                && max_age
                    .map(|age| recent(&run["updated_at"], now, age))
                    .transpose()?
                    .unwrap_or(true);
            let mut result = json!({"workflow":file,"repository":repo,"healthy":healthy,
                "run_id":id,"conclusion":run["conclusion"],"updated_at":run["updated_at"],
                "source_commit":run["head_sha"],"url":format!("https://github.com/{repo}/actions/runs/{id}")});
            if run["conclusion"] != "success" {
                let jobs =
                    reader.get(&format!("repos/{repo}/actions/runs/{id}/jobs?per_page=100"))?;
                result["failed_jobs"] = jobs["jobs"].as_array().ok_or("missing workflow jobs")?
                    .iter().filter(|j| j["conclusion"] != "success" && j["conclusion"] != "skipped")
                    .take(12).map(|j| json!({"name":j["name"],"conclusion":j["conclusion"],
                        "failed_steps":j["steps"].as_array().into_iter().flatten()
                            .filter(|s|s["conclusion"]=="failure").take(12)
                            .map(|s|json!({"name":s["name"],"number":s["number"]})).collect::<Vec<_>>()}))
                    .collect::<Vec<_>>().into();
            }
            return Ok(result);
        }
        if runs.len() < 100 {
            break;
        }
    }
    Err("no decisive completed run in bounded history".into())
}

pub fn deployment_progress(reader: &mut impl Reader, now: DateTime<Utc>) -> Result<Value, String> {
    let deployments = reader.get(&format!(
        "repos/{PAGES}/deployments?environment=github-pages&per_page=10"
    ))?;
    let rows = deployments
        .as_array()
        .ok_or("missing deployment inventory")?;
    if rows.len() > 10 {
        return Err("deployment history exceeds bound".into());
    }
    let mut success = None;
    for row in rows {
        if row["environment"] != "github-pages" || row["ref"] != "dev" {
            return Err("foreign deployment identity".into());
        }
        let id = row["id"].as_u64().ok_or("deployment id missing")?;
        let statuses = reader.get(&format!(
            "repos/{PAGES}/deployments/{id}/statuses?per_page=100"
        ))?;
        for state in statuses.as_array().ok_or("deployment states missing")? {
            if state["state"] == "success" {
                let time = date(&state["created_at"])?;
                if time > now + Duration::minutes(5) {
                    return Err("future deployment time".into());
                }
                success = Some((id, time));
                break;
            }
        }
        if success.is_some() {
            break;
        }
    }
    let (deployment, time) = success.ok_or("no successful deployment in bounded history")?;
    let mut failures = Vec::new();
    let mut inspected = 0;
    let pages_workflow = workflow_id(reader, PAGES, "pages.yml")?;
    for page in 1..=3 {
        let inventory = reader.get(&format!(
            "repos/{PAGES}/actions/workflows/{pages_workflow}/runs?per_page=100&page={page}"
        ))?;
        let runs = inventory["workflow_runs"]
            .as_array()
            .ok_or("failure inventory missing")?;
        if runs.len() > 100 {
            return Err("failure inventory exceeds bound".into());
        }
        for run in runs {
            if run["head_branch"] != "dev"
                || run["status"] != "completed"
                || run["event"] == "pull_request"
                || !matches!(run["conclusion"].as_str(), Some("failure" | "timed_out"))
            {
                continue;
            }
            if run["path"] != ".github/workflows/pages.yml"
                || run["head_repository"]["full_name"] != PAGES
            {
                return Err("build failure source mismatch".into());
            }
            if date(&run["updated_at"])? <= time {
                continue;
            }
            if inspected >= 12 {
                return Err("failed job inspection exceeds coverage bound".into());
            }
            inspected += 1;
            let id = run["id"].as_u64().ok_or("failed build run id missing")?;
            let jobs = reader.get(&format!(
                "repos/{PAGES}/actions/runs/{id}/jobs?per_page=100"
            ))?;
            let failed:Vec<_>=jobs["jobs"].as_array().ok_or("failed build jobs missing")?.iter()
                .filter(|job|matches!(job["name"].as_str(),Some("prepare"|"deploy"))
                    && matches!(job["conclusion"].as_str(),Some("failure"|"timed_out")))
                .map(|job|json!({"name":job["name"],"conclusion":job["conclusion"],
                    "failed_steps":job["steps"].as_array().into_iter().flatten()
                        .filter(|s|s["conclusion"]=="failure").take(12)
                        .map(|s|json!({"name":s["name"],"number":s["number"]})).collect::<Vec<_>>()})).collect();
            if !failed.is_empty() {
                failures.push(json!({"run_id":id,"source_commit":run["head_sha"],"updated_at":run["updated_at"],
                    "url":format!("https://github.com/{PAGES}/actions/runs/{id}"),"failed_jobs":failed}));
            }
            if failures.len() >= 3 {
                break;
            }
        }
        let covered = runs.len() < 100
            || runs
                .iter()
                .any(|r| date(&r["updated_at"]).is_ok_and(|t| t <= time));
        if covered || !failures.is_empty() {
            break;
        }
        if page == 3 {
            return Err("build failures exceed observation coverage".into());
        }
    }
    Ok(
        json!({"healthy":failures.is_empty(),"last_successful_deployment":deployment,
        "deployed_at":time.to_rfc3339(),"unresolved_build_failures":failures}),
    )
}

pub fn inspect(reader: &mut impl Reader, status: &Value, now: DateTime<Utc>) -> Value {
    let mut downstream = Vec::new();
    for (file, age) in [
        ("pages.yml", 10800),
        ("sync-upstream.yml", 10800),
        ("reconcile-truth-releases.yml", 10800),
        ("research-translations.yml", 10800),
        ("refresh-presentation.yml", 28800),
    ] {
        downstream.push(
            workflow(reader, PAGES, file, now, Some(age))
                .unwrap_or_else(|error| json!({"workflow":file,"healthy":false,"error":error})),
        );
    }
    let observation = (|| -> Result<Value, String> {
        if status["schema_version"] != "pages-version-status.v1"
            || status["publication"] != "observed"
        {
            return Err("invalid publication observation identity".into());
        }
        let healthy = status["observation"]["state"] == "fresh"
            && recent(&status["observed_at"], now, 10800)?
            && status["head"]["behind"] == 0
            && status["head"]["current_truth_release_digest"]
                .as_str()
                .is_some_and(|s| {
                    s.strip_prefix("sha256:").is_some_and(|hash| {
                        hash.len() == 64
                            && hash
                                .bytes()
                                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                    })
                })
            && status["head"]["current_truth_release_digest"]
                == status["head"]["upstream_latest_digest"];
        Ok(json!({"healthy":healthy,"observed_at":status["observed_at"],"head":status["head"]}))
    })()
    .unwrap_or_else(|error| json!({"healthy":false,"error":error}));
    let deployment = deployment_progress(reader, now)
        .unwrap_or_else(|error| json!({"healthy":false,"error":error}));
    let mut upstream = workflow(reader, UPSTREAM, "truth-release-publish.yml", now, None)
        .unwrap_or_else(|error| json!({"healthy":false,"error":error}));
    // Use the existing contract's seven-day inactivity signal. Source
    // movement alone does not establish a failed publication.
    let freshness = recent(&status["upstream"]["latest_published_at"], now, 604800);
    let failure_source = upstream["source_commit"].as_str();
    // A late historical/backfill publication must not clear a failed newer
    // source. Only a published bundle for this exact producer source can do so.
    let source_published = failure_source.is_some_and(|source| {
        status["releases"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|release| {
                release["source_commit"] == source
                    && release["stages"]["published"] == true
                    && date(&release["published_at"]).is_ok_and(|published| {
                        date(&upstream["updated_at"]).is_ok_and(|completed| published > completed)
                    })
            })
    });
    if source_published
        && let Ok(published) = date(&status["upstream"]["latest_published_at"])
        && let Ok(completed) = date(&upstream["updated_at"])
        && published > completed
    {
        upstream["superseded_by_publication"] = true.into();
        upstream["healthy"] = true.into();
    }
    upstream["publication_recent"] = freshness.unwrap_or(false).into();
    let downstream_ok = observation["healthy"] == true
        && deployment["healthy"] == true
        && downstream.iter().all(|v| v["healthy"] == true);
    let upstream_ok = upstream["healthy"] == true && upstream["publication_recent"] == true;
    json!({"schema_version":"pages-pipeline-health.v1","observed_at":now.to_rfc3339(),
        "downstream_ok":downstream_ok,"upstream_ok":upstream_ok,"healthy":downstream_ok&&upstream_ok,
        "downstream":downstream,"publication_observation":observation,"deployment":deployment,"upstream":upstream})
}

#[cfg(test)]
mod tests {
    use super::*;
    const FILES: [&str; 7] = [
        "pages.yml",
        "sync-upstream.yml",
        "reconcile-truth-releases.yml",
        "research-translations.yml",
        "refresh-presentation.yml",
        "truth-release-publish.yml",
        "pipeline-health.yml",
    ];
    struct Fake {
        runs: Vec<Value>,
        reads: usize,
    }
    impl Reader for Fake {
        fn get(&mut self, path: &str) -> Result<Value, String> {
            self.reads += 1;
            if path.contains("/deployments?") {
                return Ok(json!([{"id":1,"environment":"github-pages","ref":"dev"}]));
            }
            if path.contains("/deployments/1/statuses?") {
                return Ok(json!([{"state":"success","created_at":"2026-12-02T14:45:00Z"}]));
            }
            if path.contains("/jobs?") {
                return Ok(
                    json!({"jobs":[{"name":"prepare","conclusion":"failure","steps":[{"name":"PDF title validation","conclusion":"failure","number":4}]}]}),
                );
            }
            let repo = if path.contains(&format!("repos/{UPSTREAM}/")) {
                UPSTREAM
            } else {
                PAGES
            };
            let coordinate = path
                .split("/workflows/")
                .nth(1)
                .unwrap()
                .split('/')
                .next()
                .unwrap();
            if !path.contains("/runs?") {
                let id = FILES.iter().position(|name| *name == coordinate).unwrap() + 1;
                return Ok(
                    json!({"id":id,"path":format!(".github/workflows/{coordinate}"),"state":"active"}),
                );
            }
            let id = coordinate
                .parse::<usize>()
                .map_err(|_| "run listing must use numeric workflow identity")?;
            let file = FILES[id - 1];
            let rows = self
                .runs
                .iter()
                .map(|r| {
                    let mut r = r.clone();
                    r["path"] = format!(".github/workflows/{file}").into();
                    r["head_repository"] = json!({"full_name":repo});
                    r
                })
                .collect::<Vec<_>>();
            Ok(json!({"workflow_runs":rows}))
        }
    }
    fn now() -> DateTime<Utc> {
        "2026-12-02T15:00:00Z".parse().unwrap()
    }
    fn run(id: u64, conclusion: &str) -> Value {
        json!({"id":id,"head_sha":"a".repeat(40),"head_branch":"dev","event":"workflow_dispatch","status":"completed","conclusion":conclusion,"updated_at":"2026-12-02T14:30:00Z"})
    }
    fn status() -> Value {
        let digest = format!("sha256:{}", "a".repeat(64));
        json!({"schema_version":"pages-version-status.v1","publication":"observed","observation":{"state":"fresh"},"observed_at":"2026-12-02T14:50:00Z","head":{"behind":0,"current_truth_release_digest":digest,"upstream_latest_digest":digest},"upstream":{"latest_published_at":"2026-11-29T11:20:00Z"}})
    }
    #[test]
    fn cancelled_retry_does_not_hide_failed_build_behind_live_old_site() {
        let mut reader = Fake {
            runs: vec![run(3, "cancelled"), run(2, "failure"), run(1, "success")],
            reads: 0,
        };
        let report = inspect(&mut reader, &status(), now());
        assert_eq!(report["downstream_ok"], false);
        assert_eq!(report["downstream"][0]["run_id"], 2);
        assert_eq!(
            report["downstream"][0]["failed_jobs"][0]["failed_steps"][0]["name"],
            "PDF title validation"
        );
    }
    #[test]
    fn successful_recovery_clears_old_failure() {
        let mut reader = Fake {
            runs: vec![run(2, "success"), run(1, "failure")],
            reads: 0,
        };
        assert_eq!(inspect(&mut reader, &status(), now())["healthy"], true);
    }
    #[test]
    fn old_publication_and_old_observation_are_separate_failures() {
        let mut reader = Fake {
            runs: vec![run(1, "success")],
            reads: 0,
        };
        let mut status = status();
        status["upstream"]["latest_published_at"] = "2026-11-01T00:00:00Z".into();
        let report = inspect(&mut reader, &status, now());
        assert_eq!(report["downstream_ok"], true);
        assert_eq!(report["upstream_ok"], false);
        status["observed_at"] = "2026-12-02T10:00:00Z".into();
        assert_eq!(inspect(&mut reader, &status, now())["downstream_ok"], false);
    }
    #[test]
    fn unknown_history_is_bounded_and_never_healthy() {
        let mut reader = Fake {
            runs: vec![run(1, "skipped"); 100],
            reads: 0,
        };
        assert!(workflow(&mut reader, PAGES, "pages.yml", now(), None).is_err());
        assert_eq!(reader.reads, 4);
    }
    #[test]
    fn unserved_status_and_unknown_lag_do_not_claim_current() {
        for (path, value) in [
            ("publication", json!("on-deploy")),
            ("head", json!({"behind":null})),
        ] {
            let mut reader = Fake {
                runs: vec![run(1, "success")],
                reads: 0,
            };
            let mut status = status();
            status[path] = value;
            assert_eq!(inspect(&mut reader, &status, now())["downstream_ok"], false);
        }
    }
    #[test]
    fn missing_history_and_stale_success_do_not_pass() {
        let mut reader = Fake {
            runs: vec![],
            reads: 0,
        };
        assert_eq!(
            inspect(&mut reader, &status(), now())["downstream_ok"],
            false
        );
        reader.runs = vec![run(1, "success")];
        reader.runs[0]["updated_at"] = "2026-12-01T00:00:00Z".into();
        assert_eq!(
            inspect(&mut reader, &status(), now())["downstream_ok"],
            false
        );
    }

    #[test]
    fn upstream_failure_is_visible_without_requesting_downstream_repair() {
        struct UpstreamFailed;
        impl Reader for UpstreamFailed {
            fn get(&mut self, path: &str) -> Result<Value, String> {
                let conclusion = if path.contains(&format!("repos/{UPSTREAM}/")) {
                    "failure"
                } else {
                    "success"
                };
                Fake {
                    runs: vec![run(2, conclusion)],
                    reads: 0,
                }
                .get(path)
            }
        }
        let report = inspect(&mut UpstreamFailed, &status(), now());
        assert_eq!(report["downstream_ok"], true);
        assert_eq!(report["upstream_ok"], false);
        assert_eq!(report["upstream"]["failed_jobs"][0]["name"], "prepare");
    }
    #[test]
    fn a_new_actual_publication_supersedes_an_older_failed_producer() {
        let mut reader = Fake {
            runs: vec![run(2, "failure")],
            reads: 0,
        };
        let mut status = status();
        status["upstream"]["latest_published_at"] = "2026-12-02T14:45:00Z".into();
        assert_eq!(inspect(&mut reader, &status, now())["upstream_ok"], false);
        status["releases"] = json!([{"source_commit":"b".repeat(40),"stages":{"published":true},"published_at":"2026-12-02T14:45:00Z"}]);
        assert_eq!(inspect(&mut reader, &status, now())["upstream_ok"], false);
        status["releases"][0]["source_commit"] = "a".repeat(40).into();
        assert_eq!(inspect(&mut reader, &status, now())["upstream_ok"], true);
    }
    #[test]
    fn successful_no_op_cannot_clear_a_failed_build_but_a_real_deployment_can() {
        struct Progress {
            built_at: &'static str,
        }
        impl Reader for Progress {
            fn get(&mut self, path: &str) -> Result<Value, String> {
                if path.contains("/deployments/1/statuses?") {
                    return Ok(json!([{"state":"success","created_at":self.built_at}]));
                }
                Fake {
                    runs: vec![run(3, "success"), run(2, "failure")],
                    reads: 0,
                }
                .get(path)
            }
        }
        let mut reader = Progress {
            built_at: "2026-12-02T14:00:00Z",
        };
        let report = inspect(&mut reader, &status(), now());
        assert_eq!(report["downstream"][0]["healthy"], true);
        assert_eq!(report["downstream_ok"], false);
        assert_eq!(
            report["deployment"]["unresolved_build_failures"][0]["run_id"],
            2
        );
        reader.built_at = "2026-12-02T14:45:00Z";
        assert_eq!(
            inspect(&mut reader, &status(), now())["downstream_ok"],
            true
        );
    }

    #[test]
    fn retired_or_reassigned_workflows_cannot_borrow_old_green_runs() {
        struct Metadata(Value);
        impl Reader for Metadata {
            fn get(&mut self, _: &str) -> Result<Value, String> {
                Ok(self.0.clone())
            }
        }
        for metadata in [
            json!({"id":1,"state":"disabled_manually","path":".github/workflows/pages.yml"}),
            json!({"id":1,"state":"active","path":".github/workflows/old-pages.yml"}),
            json!({"state":"active","path":".github/workflows/pages.yml"}),
        ] {
            assert!(workflow(&mut Metadata(metadata), PAGES, "pages.yml", now(), None).is_err());
        }
    }

    #[test]
    fn running_observation_defers_models_but_stuck_jobs_remain_visible() {
        let mut running = run(1, "success");
        running["status"] = "in_progress".into();
        running["created_at"] = "2026-12-02T14:55:00Z".into();
        let mut reader = Fake {
            runs: vec![running],
            reads: 0,
        };
        assert!(!monitor_ready(&mut reader, now()).unwrap());
        reader.runs[0]["created_at"] = "2026-12-02T14:00:00Z".into();
        assert!(monitor_ready(&mut reader, now()).unwrap());
        reader.runs[0]["status"] = "completed".into();
        reader.runs[0]["conclusion"] = "failure".into();
        assert!(monitor_ready(&mut reader, now()).unwrap());
    }
}
