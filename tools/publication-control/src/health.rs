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

pub fn completed_run(reader: &mut impl Reader, file: &str, id: u64) -> Result<bool, String> {
    if id == 0 || !matches!(file, "pages.yml" | "pipeline-health.yml") {
        return Err("foreign observation parent".into());
    }
    let run = reader.get(&format!("repos/{PAGES}/actions/runs/{id}"))?;
    if run["id"] != id
        || run["head_branch"] != "dev"
        || run["path"] != format!(".github/workflows/{file}")
        || run["head_repository"]["full_name"] != PAGES
        || !matches!(
            run["event"].as_str(),
            Some("workflow_dispatch" | "repository_dispatch" | "schedule" | "workflow_run")
        )
    {
        return Err("observation parent identity mismatch".into());
    }
    match run["status"].as_str() {
        Some("completed") => Ok(true),
        Some("queued" | "in_progress" | "pending" | "waiting" | "requested") => Ok(false),
        _ => Err("unknown observation parent status".into()),
    }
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

/// Preserve the two GitHub identity/freshness probes using the existing
/// repository-scoped authenticated reader, before admitting public inspection.
pub fn display_evidence(reader: &mut impl Reader, now: DateTime<Utc>) -> Result<Value, String> {
    let commits = reader.get(&format!(
        "repos/{PAGES}/commits?sha={BRANCH}&path=data/version-status.v1.json&per_page=1"
    ))?;
    let commits = commits
        .as_array()
        .ok_or("invalid publication observer inventory")?;
    if commits.len() != 1
        || commits[0]["commit"]["message"]
            != "Observe served Pages release and upstream publication progress"
        || !recent(&commits[0]["commit"]["committer"]["date"], now, 10800)?
    {
        return Err("publication-observer: missing, foreign or stale observation commit".into());
    }
    let id = workflow_id(reader, PAGES, "pipeline-health.yml")?;
    let listing = reader.get(&format!(
        "repos/{PAGES}/actions/workflows/{id}/runs?per_page=1&status=completed&branch=dev"
    ))?;
    let rows = listing["workflow_runs"]
        .as_array()
        .ok_or("invalid completed health inventory")?;
    if rows.len() != 1 {
        return Err("pipeline-health: latest completed dev run missing".into());
    }
    let run = &rows[0];
    if run["path"] != ".github/workflows/pipeline-health.yml"
        || run["head_branch"] != "dev"
        || run["head_repository"]["full_name"] != PAGES
        || run["status"] != "completed"
        || run["conclusion"] != "success"
        || !recent(&run["updated_at"], now, 10800)?
    {
        return Err("pipeline-health: latest completed dev run failed, is foreign or stale".into());
    }
    Ok(json!([
        {"id":"publication-observer","state":"healthy",
         "observed_at":commits[0]["commit"]["committer"]["date"]},
        {"id":"pipeline-health","state":"healthy","run_id":run["id"],
         "observed_at":run["updated_at"]}
    ]))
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
                // A verified duplicate can finish the environment job without
                // running publication. Only the publisher supplies this URL.
                match state["environment_url"].as_str() {
                    None | Some("") => continue,
                    Some(
                        "https://www.trureturing.org/"
                        | "http://www.trureturing.org/"
                        | "https://www.trureturing.org"
                        | "http://www.trureturing.org",
                    ) => {}
                    _ => return Err("foreign successful deployment URL".into()),
                }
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

fn digest(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.strip_prefix("sha256:").is_some_and(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
    })
}

/// A release gap remains unhealthy data. It is an expected transition only
/// while exact production jobs make bounded progress, or during CDN propagation.
/// Real deployments or the first outstanding release start the progress clock;
/// later releases cannot extend a succession of stuck retries.
fn cached_index_transition(
    status: &Value,
    deployment: &Value,
    now: DateTime<Utc>,
) -> Result<Option<Value>, String> {
    if status["schema_version"] != "pages-version-status.v1"
        || status["publication"] != "observed"
        || status["observation"]["state"] != "last-good"
        || status["observation"]["reason"] != "status-refresh-failed"
        || status["observation"]["halt_stage"] != "received"
        || status["head"]["behind"] != 0
        || !digest(&status["head"]["current_truth_release_digest"])
        || status["head"]["current_truth_release_digest"]
            != status["head"]["upstream_latest_digest"]
        || deployment["healthy"] != true
        || !recent(
            &deployment["deployed_at"],
            now,
            crate::PAGES_INDEX_CACHE_SECONDS.into(),
        )?
        || !recent(&status["observed_at"], now, 10800)?
    {
        return Ok(None);
    }
    let deployed = date(&deployment["deployed_at"])?;
    // Only a fallback predating this real publication can be its CDN transition.
    // Later no-ops and observations cannot renew this publication's clock.
    if date(&status["observed_at"])? > deployed
        || date(&status["observation"]["checked_at"])? < deployed
        || date(&status["observation"]["checked_at"])? > now + Duration::minutes(5)
    {
        return Ok(None);
    }
    Ok(Some(
        json!({"recovering":true,"reason":"awaiting-consistent-served-indexes-after-deployment",
        "expires_at":(deployed+Duration::seconds(crate::PAGES_INDEX_CACHE_SECONDS.into())).to_rfc3339()}),
    ))
}

pub fn publication_transition(
    reader: &mut impl Reader,
    status: &Value,
    deployment: &Value,
    now: DateTime<Utc>,
) -> Result<Value, String> {
    let stopped = || json!({"recovering":false});
    if let Some(transition) = cached_index_transition(status, deployment, now)? {
        let id = workflow_id(reader, PAGES, "pages.yml")?;
        let listing = reader.get(&format!(
            "repos/{PAGES}/actions/workflows/{id}/runs?branch=dev&status=in_progress&per_page=10"
        ))?;
        let runs = listing["workflow_runs"]
            .as_array()
            .ok_or("active publication runs missing")?;
        if runs.len() > 10 || listing["total_count"].as_u64().is_some_and(|n| n > 10) {
            return Err("active publication inventory exceeds bound".into());
        }
        for run in runs.iter().filter(|run| run["status"] == "in_progress") {
            if run["head_branch"] != "dev"
                || run["path"] != ".github/workflows/pages.yml"
                || run["head_repository"]["full_name"] != PAGES
                || !matches!(
                    run["event"].as_str(),
                    Some("workflow_dispatch" | "repository_dispatch")
                )
            {
                return Err("foreign active publication run".into());
            }
            let run_id = run["id"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or("active run identity missing")?;
            let attempt = run["run_attempt"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or("active attempt missing")?;
            let jobs = reader.get(&format!(
                "repos/{PAGES}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"
            ))?;
            let rows = jobs["jobs"].as_array().ok_or("active jobs missing")?;
            if rows.len() > 100 || jobs["total_count"].as_u64() != Some(rows.len() as u64) {
                return Err("incomplete active job inventory".into());
            }
            if rows.iter().any(|job| {
                matches!(
                    job["conclusion"].as_str(),
                    Some("failure" | "timed_out" | "cancelled")
                ) || job["steps"].as_array().into_iter().flatten().any(|step| {
                    matches!(
                        step["conclusion"].as_str(),
                        Some("failure" | "timed_out" | "cancelled")
                    )
                })
            }) {
                return Ok(stopped());
            }
        }
        return Ok(transition);
    }
    if status["schema_version"] != "pages-version-status.v1"
        || status["publication"] != "observed"
        || status["observation"]["state"] != "fresh"
        || !recent(&status["observed_at"], now, 10800)?
        || status["head"]["behind"].as_u64().is_none_or(|n| n == 0)
        || !digest(&status["head"]["current_truth_release_digest"])
        || !digest(&status["head"]["upstream_latest_digest"])
        || status["head"]["current_truth_release_digest"]
            == status["head"]["upstream_latest_digest"]
        || deployment["healthy"] != true
    {
        return Ok(stopped());
    }
    let releases = status["releases"]
        .as_array()
        .ok_or("release progress inventory missing")?;
    let current = releases
        .iter()
        .position(|r| r["digest"] == status["head"]["current_truth_release_digest"])
        .ok_or("served release missing from progress inventory")?;
    let successors = &releases[current + 1..];
    if successors.len() as u64 != status["head"]["behind"].as_u64().unwrap()
        || successors.last().map(|r| &r["digest"])
            != Some(&status["head"]["upstream_latest_digest"])
    {
        return Err("incomplete successor progress inventory".into());
    }
    if successors.iter().any(|release| {
        !digest(&release["digest"])
            || release["stages"]["published"] != true
            || release["stages"]["deployed"] != false
            || release["bundle_asset"] != "present"
            || release["halt"]["reason"] != "awaiting-ingestion"
    }) {
        return Ok(stopped());
    }
    let pending = successors
        .iter()
        .map(|release| date(&release["published_at"]))
        .collect::<Result<Vec<_>, _>>()?;
    let oldest = *pending
        .iter()
        .min()
        .ok_or("no eligible pending release for observed gap")?;
    let progress_start = date(&deployment["deployed_at"])?.max(oldest);
    let active_minutes = crate::deployment::DEPLOY_JOB_MINUTES + 30;
    let progress_minutes = active_minutes + 15;
    if !recent(
        &json!(progress_start.to_rfc3339()),
        now,
        progress_minutes * 60,
    )? {
        return Ok(stopped());
    }
    let id = workflow_id(reader, PAGES, "pages.yml")?;
    let listing = reader.get(&format!(
        "repos/{PAGES}/actions/workflows/{id}/runs?branch=dev&status=in_progress&per_page=10"
    ))?;
    let runs = listing["workflow_runs"]
        .as_array()
        .ok_or("active publication runs missing")?;
    if runs.len() > 10 || listing["total_count"].as_u64().is_some_and(|n| n > 10) {
        return Err("active publication inventory exceeds bound".into());
    }
    for run in runs {
        if run["status"] != "in_progress" {
            continue;
        }
        if run["head_branch"] != "dev"
            || run["path"] != ".github/workflows/pages.yml"
            || run["head_repository"]["full_name"] != PAGES
            || !matches!(
                run["event"].as_str(),
                Some("workflow_dispatch" | "repository_dispatch")
            )
        {
            return Err("foreign active publication run".into());
        }
        let run_id = run["id"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("active run identity missing")?;
        let attempt = run["run_attempt"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("active attempt missing")?;
        let jobs = reader.get(&format!(
            "repos/{PAGES}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"
        ))?;
        let rows = jobs["jobs"].as_array().ok_or("active jobs missing")?;
        if rows.len() > 100 || jobs["total_count"].as_u64() != Some(rows.len() as u64) {
            return Err("incomplete active job inventory".into());
        }
        let admissions: Vec<_> = rows.iter().filter(|j| j["name"] == "admission").collect();
        if admissions.len() != 1 {
            return Err("active admission identity missing".into());
        }
        let active_start = &admissions[0]["started_at"];
        if !recent(active_start, now, active_minutes * 60)? {
            return Ok(stopped());
        }
        if rows.iter().any(|j| {
            matches!(
                j["conclusion"].as_str(),
                Some("failure" | "timed_out" | "cancelled")
            )
        }) {
            return Ok(stopped());
        }
        for (stage, minutes, dependencies) in [
            ("admission", 10, &[][..]),
            ("prepare", 10, &["admission"][..]),
            (
                "deploy",
                crate::deployment::DEPLOY_JOB_MINUTES,
                &["admission", "prepare"][..],
            ),
        ] {
            let selected: Vec<_> = rows.iter().filter(|j| j["name"] == stage).collect();
            if selected.len() != 1 {
                return Err("canonical publication stage missing or duplicated".into());
            }
            let job = selected[0];
            if job["status"] != "in_progress" {
                continue;
            }
            if !recent(&job["started_at"], now, minutes * 60)? {
                return Ok(stopped());
            }
            let failed = job["steps"]
                .as_array()
                .ok_or("active stage steps missing")?
                .iter()
                .any(|s| {
                    matches!(
                        s["conclusion"].as_str(),
                        Some("failure" | "timed_out" | "cancelled")
                    )
                });
            if failed {
                return Ok(stopped());
            }
            if !dependencies.iter().all(|name| {
                rows.iter()
                    .filter(|j| {
                        j["name"] == *name
                            && j["status"] == "completed"
                            && j["conclusion"] == "success"
                    })
                    .count()
                    == 1
            }) {
                return Ok(stopped());
            }
            let deadline = date(&job["started_at"])? + Duration::minutes(minutes);
            let progress_deadline = progress_start + Duration::minutes(progress_minutes);
            return Ok(
                json!({"recovering":true,"reason":"verified-publication-in-progress","run_id":run_id,
                "run_attempt":attempt,"stage":stage,"started_at":job["started_at"],
                "expires_at":deadline.min(progress_deadline).min(date(active_start)?+Duration::minutes(active_minutes)).to_rfc3339(),
                "url":format!("https://github.com/{PAGES}/actions/runs/{run_id}")}),
            );
        }
    }
    if recent(
        &deployment["deployed_at"],
        now,
        crate::PAGES_INDEX_CACHE_SECONDS.into(),
    )? {
        return Ok(
            json!({"recovering":true,"reason":"awaiting-served-observation-after-deployment",
            "expires_at":(date(&deployment["deployed_at"])?+Duration::seconds(crate::PAGES_INDEX_CACHE_SECONDS.into())).to_rfc3339()}),
        );
    }
    Ok(stopped())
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
            && digest(&status["head"]["current_truth_release_digest"])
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
    let transition = if !downstream_ok && downstream.iter().all(|v| v["healthy"] == true) {
        publication_transition(reader, status, &deployment, now)
            .unwrap_or_else(|error| json!({"recovering":false,"error":error}))
    } else {
        json!({"recovering":false})
    };
    let upstream_ok = upstream["healthy"] == true && upstream["publication_recent"] == true;
    json!({"schema_version":"pages-pipeline-health.v1","observed_at":now.to_rfc3339(),
        "downstream_ok":downstream_ok,"upstream_ok":upstream_ok,"healthy":downstream_ok&&upstream_ok,
        "recovering":transition["recovering"],"publication_transition":transition,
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
                return Ok(
                    json!([{"state":"success","created_at":"2026-12-02T14:45:00Z",
                    "environment_url":"https://www.trureturing.org/"}]),
                );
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
    #[test]
    fn parent_handoff_waits_for_terminal_state_and_preserves_failed_results() {
        struct Parent(Value);
        impl Reader for Parent {
            fn get(&mut self, path: &str) -> Result<Value, String> {
                assert!(path.ends_with("/actions/runs/100"));
                Ok(self.0.clone())
            }
        }
        let mut run = json!({"id":100,"head_branch":"dev","path":".github/workflows/pages.yml",
            "head_repository":{"full_name":PAGES},"event":"workflow_dispatch","status":"in_progress"});
        assert!(!completed_run(&mut Parent(run.clone()), "pages.yml", 100).unwrap());
        run["status"] = json!("completed");
        run["conclusion"] = json!("failure");
        assert!(completed_run(&mut Parent(run.clone()), "pages.yml", 100).unwrap());
        run["head_repository"]["full_name"] = json!("foreign/repo");
        assert!(completed_run(&mut Parent(run), "pages.yml", 100).is_err());
    }
    fn run(id: u64, conclusion: &str) -> Value {
        json!({"id":id,"head_sha":"a".repeat(40),"head_branch":"dev","event":"workflow_dispatch","status":"completed","conclusion":conclusion,"updated_at":"2026-12-02T14:30:00Z"})
    }
    fn status() -> Value {
        let digest = format!("sha256:{}", "a".repeat(64));
        json!({"schema_version":"pages-version-status.v1","publication":"observed","observation":{"state":"fresh"},"observed_at":"2026-12-02T14:50:00Z","head":{"behind":0,"current_truth_release_digest":digest,"upstream_latest_digest":digest},"upstream":{"latest_published_at":"2026-11-29T11:20:00Z"}})
    }

    struct Active {
        baseline: Fake,
        active: Value,
        jobs: Value,
    }
    impl Reader for Active {
        fn get(&mut self, path: &str) -> Result<Value, String> {
            if path.contains("status=in_progress") {
                return Ok(
                    json!({"total_count":self.active.as_array().unwrap().len(),"workflow_runs":self.active}),
                );
            }
            if path.contains("/attempts/2/jobs?") {
                assert!(path.contains("/runs/99/"));
                return Ok(self.jobs.clone());
            }
            self.baseline.get(path)
        }
    }
    fn active() -> Active {
        Active {
            baseline: Fake {
                runs: vec![run(1, "success")],
                reads: 0,
            },
            active: json!([{"id":99,"run_attempt":2,"status":"in_progress","head_branch":"dev",
                "path":".github/workflows/pages.yml","event":"workflow_dispatch","head_repository":{"full_name":PAGES},
                "run_started_at":"2026-12-02T14:30:00Z"}]),
            jobs: json!({"total_count":3,"jobs":[
                {"name":"admission","status":"completed","conclusion":"success","started_at":"2026-12-02T14:30:00Z"},
                {"name":"prepare","status":"completed","conclusion":"success"},
                {"name":"deploy","status":"in_progress","conclusion":null,"started_at":"2026-12-02T14:40:00Z",
                "steps":[{"name":"Topology","status":"in_progress","conclusion":null}]}]}),
        }
    }
    fn gap() -> Value {
        let mut s = status();
        s["head"]["behind"] = json!(4);
        s["head"]["upstream_latest_digest"] = json!(format!("sha256:{}", "f".repeat(64)));
        let mut releases = vec![json!({"digest":s["head"]["current_truth_release_digest"]})];
        for c in ['b', 'c', 'd', 'f'] {
            releases.push(json!({"digest":format!("sha256:{}",c.to_string().repeat(64)),
                "published_at":"2026-12-02T14:35:00Z","bundle_asset":"present",
                "stages":{"published":true,"deployed":false},"halt":{"reason":"awaiting-ingestion"}}));
        }
        s["releases"] = json!(releases);
        s
    }
    fn deployed() -> Value {
        json!({"healthy":true,"deployed_at":"2026-12-02T14:45:00Z"})
    }
    #[test]
    fn active_publication_reports_recovery_without_claiming_zero_lag_or_healthy_data() {
        let report = inspect(&mut active(), &gap(), now());
        assert_eq!(report["recovering"], true);
        assert_eq!(report["healthy"], false);
        assert_eq!(report["downstream_ok"], false);
        assert_eq!(report["publication_observation"]["head"]["behind"], 4);
        assert_eq!(report["publication_transition"]["run_attempt"], 2);
        assert_eq!(
            report["publication_transition"]["expires_at"],
            "2026-12-02T15:55:00+00:00"
        );
    }
    #[test]
    fn measured_long_publications_keep_the_workflow_deadline_and_still_expire() {
        let within: DateTime<Utc> = "2026-12-02T15:35:00Z".parse().unwrap();
        assert_eq!(
            publication_transition(&mut active(), &gap(), &deployed(), within).unwrap()["recovering"],
            true
        );
        let expired: DateTime<Utc> = "2026-12-02T15:56:00Z".parse().unwrap();
        assert_eq!(
            publication_transition(&mut active(), &gap(), &deployed(), expired).unwrap()["recovering"],
            false
        );
    }
    #[test]
    fn queued_only_failed_or_expired_jobs_do_not_turn_a_gap_into_expected_work() {
        for kind in [
            "queued",
            "failed-step",
            "failed-job",
            "overdue-stage",
            "overdue-run",
            "missing-prerequisite",
            "incomplete-jobs",
        ] {
            let mut reader = active();
            match kind {
                "queued" => reader.active[0]["status"] = json!("queued"),
                "failed-step" => {
                    reader.jobs["jobs"][2]["steps"][0]["conclusion"] = json!("failure")
                }
                "failed-job" => reader.jobs["jobs"][2]["conclusion"] = json!("failure"),
                "overdue-stage" => {
                    reader.jobs["jobs"][2]["started_at"] = json!(
                        (now() - Duration::minutes(crate::deployment::DEPLOY_JOB_MINUTES + 1))
                            .to_rfc3339()
                    )
                }
                "overdue-run" => {
                    reader.jobs["jobs"][0]["started_at"] = json!("2026-12-02T13:00:00Z")
                }
                "missing-prerequisite" => reader.jobs["jobs"][1]["conclusion"] = json!("skipped"),
                "incomplete-jobs" => reader.jobs["total_count"] = json!(101),
                _ => unreachable!(),
            }
            let report = inspect(&mut reader, &gap(), now());
            assert_eq!(report["recovering"], false, "{kind}");
            assert_eq!(report["downstream_ok"], false, "{kind}");
        }
    }
    #[test]
    fn old_deployments_stale_or_invalid_observations_and_foreign_jobs_never_defer_alerts() {
        let mut old = deployed();
        let stale_start = now() - Duration::minutes(crate::deployment::DEPLOY_JOB_MINUTES + 46);
        old["deployed_at"] = json!((stale_start - Duration::minutes(1)).to_rfc3339());
        let mut stale_gap = gap();
        stale_gap["releases"][1]["published_at"] = json!(stale_start.to_rfc3339());
        assert_eq!(
            publication_transition(&mut active(), &stale_gap, &old, now()).unwrap()["recovering"],
            false
        );
        // A fresh release after a quiet period gets its own bounded window.
        assert_eq!(
            publication_transition(&mut active(), &gap(), &old, now()).unwrap()["recovering"],
            true
        );
        // Newer publications cannot keep extending an older stalled gap.
        stale_gap["releases"]
            .as_array_mut()
            .unwrap()
            .push(json!({"digest":format!("sha256:{}","9".repeat(64)),"published_at":"2026-12-02T14:59:00Z","bundle_asset":"present",
            "stages":{"published":true,"deployed":false},"halt":{"reason":"awaiting-ingestion"}}));
        stale_gap["head"]["upstream_latest_digest"] = json!(format!("sha256:{}", "9".repeat(64)));
        stale_gap["head"]["behind"] = json!(5);
        assert_eq!(
            publication_transition(&mut active(), &stale_gap, &old, now()).unwrap()["recovering"],
            false
        );
        for (key, value) in [
            ("observed_at", json!("2026-12-02T10:00:00Z")),
            ("publication", json!("on-deploy")),
            (
                "head",
                json!({"behind":4,"current_truth_release_digest":"invalid"}),
            ),
        ] {
            let mut s = gap();
            s[key] = value;
            assert_eq!(
                publication_transition(&mut active(), &s, &deployed(), now()).unwrap()["recovering"],
                false
            );
        }
        let mut foreign = active();
        foreign.active[0]["head_repository"]["full_name"] = json!("foreign/repo");
        assert!(publication_transition(&mut foreign, &gap(), &deployed(), now()).is_err());
    }
    #[test]
    fn cdn_propagation_uses_the_pages_cache_lifetime_and_cannot_hide_a_failed_active_job() {
        let mut reader = active();
        reader.active = json!([]);
        let mut deployment = deployed();
        deployment["deployed_at"] = json!("2026-12-02T14:58:00Z");
        let report = publication_transition(&mut reader, &gap(), &deployment, now()).unwrap();
        assert_eq!(report["recovering"], true);
        assert_eq!(report["expires_at"], "2026-12-02T15:08:00+00:00");
        assert_eq!(
            publication_transition(
                &mut reader,
                &gap(),
                &deployment,
                now() + Duration::minutes(9)
            )
            .unwrap()["recovering"],
            false
        );
        let mut failed = active();
        failed.jobs["jobs"][2]["conclusion"] = json!("failure");
        assert_eq!(
            publication_transition(&mut failed, &gap(), &deployment, now()).unwrap()["recovering"],
            false
        );
    }
    #[test]
    fn mixed_cached_indexes_have_one_bounded_publication_window() {
        let mut observation = status();
        observation["observation"] = json!({"state":"last-good","reason":"status-refresh-failed",
            "halt_stage":"received","checked_at":"2026-12-02T14:59:00Z"});
        let mut deployment = deployed();
        deployment["deployed_at"] = json!("2026-12-02T14:58:00Z");
        let report =
            publication_transition(&mut active(), &observation, &deployment, now()).unwrap();
        assert_eq!(report["recovering"], true);
        assert_eq!(report["expires_at"], "2026-12-02T15:08:00+00:00");
        assert_eq!(observation["observation"]["state"], "last-good");
        assert_eq!(
            publication_transition(
                &mut active(),
                &observation,
                &deployment,
                now() + Duration::minutes(9)
            )
            .unwrap()["recovering"],
            false
        );
        for (key, value) in [
            ("reason", json!("generation-failed")),
            ("halt_stage", json!("generated")),
            ("checked_at", json!("2026-12-02T14:55:00Z")),
            ("checked_at", json!("2026-12-03T14:55:00Z")),
        ] {
            let mut bad = observation.clone();
            bad["observation"][key] = value;
            assert_eq!(
                publication_transition(&mut active(), &bad, &deployment, now()).unwrap()["recovering"],
                false
            );
        }
        let mut bad = observation.clone();
        bad["observed_at"] = json!("2026-12-02T14:59:00Z");
        assert_eq!(
            publication_transition(&mut active(), &bad, &deployment, now()).unwrap()["recovering"],
            false
        );
        deployment["healthy"] = json!(false);
        assert_eq!(
            publication_transition(&mut active(), &observation, &deployment, now()).unwrap()["recovering"],
            false
        );
        deployment["healthy"] = json!(true);
        let mut failed = active();
        failed.jobs["jobs"][2]["steps"][0]["conclusion"] = json!("failure");
        assert_eq!(
            publication_transition(&mut failed, &observation, &deployment, now()).unwrap()["recovering"],
            false
        );
    }
    #[test]
    fn another_failed_workflow_blocks_expected_transition() {
        let mut reader = active();
        reader.baseline.runs = vec![run(2, "failure")];
        assert_eq!(inspect(&mut reader, &gap(), now())["recovering"], false);
    }
    #[test]
    fn queue_wait_does_not_spend_the_active_execution_window() {
        let mut reader = active();
        reader.active[0]["run_started_at"] = json!("2026-12-02T12:00:00Z");
        assert_eq!(inspect(&mut reader, &gap(), now())["recovering"], true);
    }
    #[test]
    fn missing_bundle_and_incomplete_release_coverage_remain_actionable() {
        let mut incomplete = gap();
        incomplete["releases"].as_array_mut().unwrap().pop();
        assert!(publication_transition(&mut active(), &incomplete, &deployed(), now()).is_err());
        let mut missing = gap();
        missing["releases"][1]["bundle_asset"] = json!("missing");
        assert_eq!(
            publication_transition(&mut active(), &missing, &deployed(), now()).unwrap()["recovering"],
            false
        );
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
                    return Ok(json!([{"state":"success","created_at":self.built_at,
                        "environment_url":"https://www.trureturing.org/"}]));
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
    fn duplicate_environment_success_is_not_a_new_publication() {
        struct Duplicate(Fake);
        impl Reader for Duplicate {
            fn get(&mut self, path: &str) -> Result<Value, String> {
                if path.contains("/deployments?") {
                    return Ok(json!([
                        {"id":2,"environment":"github-pages","ref":"dev"},
                        {"id":1,"environment":"github-pages","ref":"dev"}]));
                }
                if path.contains("/deployments/2/statuses?") {
                    return Ok(
                        json!([{"state":"success","created_at":"2026-12-02T14:55:00Z",
                        "environment_url":""}]),
                    );
                }
                self.0.get(path)
            }
        }
        let mut failure = run(2, "failure");
        failure["updated_at"] = json!("2026-12-02T14:50:00Z");
        let mut reader = Duplicate(Fake {
            runs: vec![run(3, "success"), failure],
            reads: 0,
        });
        let report = deployment_progress(&mut reader, now()).unwrap();
        assert_eq!(report["last_successful_deployment"], 1);
        assert_eq!(report["healthy"], false);
        assert_eq!(report["unresolved_build_failures"][0]["run_id"], 2);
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

    struct DisplayEvidence(Value);
    impl Reader for DisplayEvidence {
        fn get(&mut self, path: &str) -> Result<Value, String> {
            if self.0["unavailable"] == true {
                return Err("authenticated API unavailable".into());
            }
            match path {
                p if p
                    == format!(
                        "repos/{PAGES}/commits?sha={BRANCH}&path=data/version-status.v1.json&per_page=1"
                    ) =>
                {
                    Ok(self.0["commits"].clone())
                }
                p if p == format!("repos/{PAGES}/actions/workflows/pipeline-health.yml") => {
                    Ok(self.0["workflow"].clone())
                }
                p if p
                    == format!(
                        "repos/{PAGES}/actions/workflows/7/runs?per_page=1&status=completed&branch=dev"
                    ) =>
                {
                    Ok(self.0["runs"].clone())
                }
                _ => Err(format!("unexpected display evidence target: {path}")),
            }
        }
    }
    fn display_fixture() -> Value {
        json!({
            "workflow":{"id":7,"path":".github/workflows/pipeline-health.yml","state":"active"},
            "commits":[{"commit":{"message":"Observe served Pages release and upstream publication progress",
                "committer":{"date":"2026-12-02T14:50:00Z"}}}],
            "runs":{"workflow_runs":[{"id":42,"path":".github/workflows/pipeline-health.yml",
                "head_branch":"dev","head_repository":{"full_name":PAGES},"status":"completed",
                "conclusion":"success","updated_at":"2026-12-02T14:55:00Z"}]}
        })
    }
    #[test]
    fn authenticated_display_checks_keep_both_original_identity_and_freshness_gates() {
        let checks = display_evidence(&mut DisplayEvidence(display_fixture()), now()).unwrap();
        assert_eq!(checks[0]["id"], "publication-observer");
        assert_eq!(checks[1]["id"], "pipeline-health");
        assert_eq!(checks[1]["run_id"], 42);
        for (pointer, value) in [
            ("/commits/0/commit/message", json!("unrelated commit")),
            (
                "/commits/0/commit/committer/date",
                json!("2026-12-02T11:59:59Z"),
            ),
            (
                "/commits/0/commit/committer/date",
                json!("2026-12-02T15:05:01Z"),
            ),
            ("/runs/workflow_runs/0/conclusion", json!("failure")),
            ("/runs/workflow_runs/0/status", json!("in_progress")),
            (
                "/runs/workflow_runs/0/path",
                json!(".github/workflows/other.yml"),
            ),
            ("/runs/workflow_runs/0/head_branch", json!("other")),
            (
                "/runs/workflow_runs/0/head_repository/full_name",
                json!("foreign/repo"),
            ),
            (
                "/runs/workflow_runs/0/updated_at",
                json!("2026-12-02T11:59:59Z"),
            ),
            (
                "/runs/workflow_runs/0/updated_at",
                json!("2026-12-02T15:05:01Z"),
            ),
            ("/workflow/state", json!("disabled_manually")),
            ("/commits", json!([])),
            ("/runs/workflow_runs", json!([])),
        ] {
            let mut fixture = display_fixture();
            *fixture.pointer_mut(pointer).unwrap() = value;
            assert!(
                display_evidence(&mut DisplayEvidence(fixture), now()).is_err(),
                "{pointer}"
            );
        }
        let mut fixture = display_fixture();
        fixture["unavailable"] = true.into();
        assert!(display_evidence(&mut DisplayEvidence(fixture), now()).is_err());
    }
}
