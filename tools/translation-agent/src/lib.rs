use anyhow::{Result, bail, ensure};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub mod contract;
pub mod provider;

pub const SCHEMA: &str = "research-translation-agent.v1";
pub const POLICY: &str = "research-translation.v1";
pub const MAX_TASKS: usize = 16;
pub const DAILY_REQUESTS: u32 = 128;
pub const MAX_ATTEMPTS: usize = 3;
pub const MODEL: &str = "gpt-6.2-sol";
pub const REPOSITORY: &str = "the-omega-institute/trureturing-pages";
pub const STATE_PATH: &str = "data/research-translation-agent.v1.json";
pub const BRANCH: &str = "pages-translations";

pub fn hash(value: &Value) -> Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(value)?)
    ))
}
pub fn content_key(item: &Value) -> Result<String> {
    hash(&json!({"policy":POLICY,"kind":item["kind"],"fields":item["fields"]}))
}
fn is_hash(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}
pub fn numeric(value: &str) -> bool {
    !value.starts_with('0') && !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    pub run_id: String,
    pub source_digest: String,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OperatorRun {
    pub source_set_digest: String,
    pub selected: Vec<String>,
    pub at: DateTime<Utc>,
    pub reserved_requests: u32,
    #[serde(default)]
    pub completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_requests: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub schema_version: String,
    pub repository: String,
    pub tasks: BTreeMap<String, Vec<Reservation>>,
    pub daily_requests: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub feedback: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub operator_runs: BTreeMap<String, OperatorRun>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub automatic_runs: BTreeMap<String, OperatorRun>,
}
impl State {
    pub fn empty() -> Self {
        Self {
            schema_version: SCHEMA.into(),
            repository: REPOSITORY.into(),
            tasks: BTreeMap::new(),
            daily_requests: BTreeMap::new(),
            feedback: BTreeMap::new(),
            operator_runs: BTreeMap::new(),
            automatic_runs: BTreeMap::new(),
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == SCHEMA && self.repository == REPOSITORY,
            "Foreign translation history"
        );
        ensure!(
            self.tasks.len() <= 50000
                && self.feedback.len() <= 50000
                && self.operator_runs.len() <= 1000,
            "History limit"
        );
        for (key, rows) in &self.tasks {
            ensure!(
                is_hash(key) && !rows.is_empty() && rows.len() <= MAX_ATTEMPTS,
                "Invalid reservations"
            );
            for row in rows {
                ensure!(
                    numeric(&row.run_id) && is_hash(&row.source_digest),
                    "Invalid reservation identity"
                );
            }
        }
        for (day, n) in &self.daily_requests {
            ensure!(
                chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")?.to_string() == *day
                    && *n <= DAILY_REQUESTS,
                "Invalid daily allowance"
            );
        }
        for (key, feedback) in &self.feedback {
            ensure!(is_hash(key) && feedback.is_object(), "Invalid feedback");
        }
        for (name, run) in &self.operator_runs {
            ensure!(
                !name.is_empty()
                    && name.len() <= 80
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                "Invalid operator identity"
            );
            ensure!(
                is_hash(&run.source_set_digest)
                    && !run.selected.is_empty()
                    && run.selected.len() <= 64
                    && run.reserved_requests == 2 * run.selected.len() as u32,
                "Unbounded operator work"
            );
            let ids: BTreeSet<_> = run.selected.iter().collect();
            ensure!(
                ids.len() == run.selected.len() && ids.iter().all(|s| is_hash(s)),
                "Invalid operator selection"
            );
            ensure!(
                run.actual_requests
                    .is_none_or(|n| n <= run.reserved_requests),
                "Invalid actual usage"
            );
        }
        for (name, run) in &self.automatic_runs {
            ensure!(
                numeric(name)
                    && is_hash(&run.source_set_digest)
                    && !run.selected.is_empty()
                    && run.selected.len() <= MAX_TASKS
                    && run.reserved_requests == 2 * run.selected.len() as u32
                    && run
                        .actual_requests
                        .is_none_or(|n| n <= run.reserved_requests)
                    && run.selected.iter().all(|s| is_hash(s)),
                "Invalid automatic operation"
            );
        }
        Ok(())
    }
}

/// Permanent failures need intervention even when the daily allowance also runs out.
/// Inspect only current, unaccepted text; old source pins must not keep health red.
pub fn exhausted_tasks(source: &Value, admitted: &[String], state: &State) -> Result<Vec<Value>> {
    state.validate()?;
    source["results"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing source rows"))?
        .iter()
        .filter(|row| !admitted.iter().any(|key| row["source_digest"] == *key))
        .filter_map(|row| match content_key(row) {
            Ok(key)
                if state
                    .tasks
                    .get(&key)
                    .is_some_and(|tries| tries.len() >= MAX_ATTEMPTS) =>
            {
                Some(Ok(row["id"].clone()))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

pub fn plan(
    source: Value,
    previous: Value,
    admitted: &[String],
    state: &State,
    run: &str,
    attempt: &str,
    now: DateTime<Utc>,
) -> Result<(Value, State)> {
    state.validate()?;
    ensure!(numeric(run), "Exact run identity required");
    let rows = source["results"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing source rows"))?;
    let exhausted = exhausted_tasks(&source, admitted, state)?;
    let admitted: BTreeSet<_> = admitted.iter().collect();
    let pending: Vec<_> = rows
        .iter()
        .filter(|r| !admitted.contains(&r["source_digest"].as_str().unwrap_or_default().to_owned()))
        .collect();
    let mut next = state.clone();
    let mut selected = Vec::new();
    let mut deferred = Vec::new();
    let mut seen = BTreeSet::new();
    let day = now.date_naive().to_string();
    let duplicate = state.tasks.values().flatten().any(|r| r.run_id == run);
    for row in &pending {
        let key = content_key(row)?;
        let tries = state.tasks.get(&key).map(Vec::as_slice).unwrap_or_default();
        let operator_pending = state
            .operator_runs
            .values()
            .any(|r| !r.completed && r.selected.contains(&key) && r.at > now - Duration::hours(6));
        let reason = if attempt != "1" {
            Some("workflow reruns cannot repeat paid work")
        } else if duplicate {
            Some("this original run already reserved its work")
        } else if !seen.insert(key.clone()) {
            Some("identical text already reserved in this batch")
        } else if operator_pending {
            Some("operator takeover is reserved")
        } else if tries.len() >= MAX_ATTEMPTS {
            Some("three attempts exhausted for unchanged text")
        } else if tries
            .last()
            .is_some_and(|r| r.at > now - Duration::hours(6))
        {
            Some("unchanged text is in the six-hour retry cooldown")
        } else if selected.len() >= MAX_TASKS {
            Some("next bounded batch")
        } else if next.daily_requests.get(&day).copied().unwrap_or_default() + 2 > DAILY_REQUESTS {
            Some("daily request allowance exhausted")
        } else {
            None
        };
        if let Some(reason) = reason {
            deferred.push(json!({"id":row["id"],"reason":reason}));
            continue;
        }
        next.tasks.entry(key).or_default().push(Reservation {
            run_id: run.into(),
            source_digest: row["source_digest"].as_str().unwrap_or_default().into(),
            at: now,
        });
        *next.daily_requests.entry(day.clone()).or_default() += 2;
        selected.push(row["source_digest"].clone());
    }
    let oldest = (now - Duration::days(7)).date_naive().to_string();
    next.daily_requests.retain(|day, _| day >= &oldest);
    // Permanent task reservations still prevent replays after completed active
    // claims are compacted. Claims prevent a local takeover duplicating live CI.
    next.automatic_runs
        .retain(|_, r| r.at >= now - Duration::days(7));
    if !selected.is_empty() {
        next.automatic_runs.insert(
            run.into(),
            OperatorRun {
                source_set_digest: source["source_set_digest"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                selected: pending
                    .iter()
                    .filter(|r| selected.contains(&r["source_digest"]))
                    .map(|r| content_key(r))
                    .collect::<Result<_>>()?,
                at: now,
                reserved_requests: 2 * selected.len() as u32,
                completed: false,
                actual_requests: None,
            },
        );
    }
    next.validate()?;
    let status = if !exhausted.is_empty() {
        "action_required"
    } else if !selected.is_empty() {
        "ready"
    } else if pending.is_empty() {
        "complete"
    } else {
        "deferred"
    };
    let resume_after =
        (next.daily_requests.get(&day).copied().unwrap_or_default() >= DAILY_REQUESTS).then(|| {
            (now.date_naive() + Duration::days(1))
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .to_rfc3339()
        });
    let task = json!({"schema_version":SCHEMA,"repository":REPOSITORY,"run_id":run,"attempt":attempt,
        "selected":selected,"summary":{"status":status,"action_required":!exhausted.is_empty(),"exhausted":exhausted,"resume_after":resume_after,
        "total":rows.len(),"already_translated":admitted.len(),"pending":pending.len(),"selected":selected.len(),"deferred":deferred},
        "source":source,"previous":previous,"feedback":next.feedback});
    Ok((task, next))
}

pub fn validate_task(task: &Value, run: &str, attempt: &str) -> Result<()> {
    ensure!(
        task["schema_version"] == SCHEMA
            && task["repository"] == REPOSITORY
            && task["run_id"] == run
            && task["attempt"] == attempt
            && attempt == "1",
        "Foreign run attempt"
    );
    let selected = task["selected"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing selection"))?;
    ensure!(selected.len() <= MAX_TASKS, "Task limit");
    let mut seen = BTreeSet::new();
    for key in selected {
        let key = key
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid selection"))?;
        ensure!(
            seen.insert(key)
                && task["source"]["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["source_digest"] == key),
            "Foreign/duplicate selection"
        );
    }
    Ok(())
}

pub fn validate_result(task: &Value, result: &Value, state: &State, operator: bool) -> Result<()> {
    state.validate()?;
    ensure!(
        result["schema_version"] == SCHEMA
            && result["run_id"] == task["run_id"]
            && result["attempt"] == task["attempt"],
        "Foreign result"
    );
    let entries = result["entries"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Missing entries"))?;
    for (key, entry) in entries {
        ensure!(
            task["selected"].as_array().unwrap().contains(&json!(key)),
            "Unselected entry"
        );
        let row = task["source"]["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["source_digest"] == *key)
            .ok_or_else(|| anyhow::anyhow!("Foreign item"))?;
        let content = content_key(row)?;
        if operator {
            let op = task["run_id"].as_str().unwrap();
            let reservation = state
                .operator_runs
                .get(op)
                .ok_or_else(|| anyhow::anyhow!("Missing operator reservation"))?;
            ensure!(
                reservation.selected.contains(&content)
                    && task["source"]["source_set_digest"] == reservation.source_set_digest,
                "Foreign operator source"
            );
        } else {
            ensure!(
                state.tasks.get(&content).is_some_and(|rows| rows
                    .iter()
                    .any(|r| task["run_id"] == r.run_id && r.source_digest == *key)),
                "Missing reservation"
            );
        }
        ensure!(
            entry["id"] == row["id"]
                && entry["source_binding"] == row["source_binding"]
                && entry["source_commit"] == task["source"]["source_commit"]
                && entry["truth_release_digest"] == task["source"]["truth_release_digest"]
                && entry["review"]["model"] == MODEL
                && (operator || entry["generation"]["model"] == MODEL),
            "Result differs from reserved source/model"
        );
    }
    let calls = result["requests"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("Missing request count"))?;
    ensure!(
        calls <= 2 * task["selected"].as_array().unwrap().len() as u64,
        "Request limit exceeded"
    );
    Ok(())
}

pub fn reserve_operator(
    state: &State,
    source: &Value,
    selected: &[Value],
    name: &str,
    now: DateTime<Utc>,
) -> Result<State> {
    state.validate()?;
    ensure!(
        !state.operator_runs.contains_key(name),
        "Operator operation already reserved; never replay paid work"
    );
    let keys: Vec<_> = selected.iter().map(content_key).collect::<Result<_>>()?;
    ensure!(
        !keys.is_empty() && keys.len() <= 64,
        "Operator task limit is 64"
    );
    for key in &keys {
        ensure!(
            !state.automatic_runs.values().any(|r| !r.completed
                && r.at > now - Duration::hours(6)
                && r.selected.contains(key)),
            "An automatic worker holds this task; reuse its checkpoint after completion"
        );
        let prior: Vec<_> = state
            .operator_runs
            .values()
            .filter(|r| r.selected.contains(key))
            .collect();
        ensure!(
            prior.len() < 6,
            "Operator attempts exhausted for unchanged text"
        );
        if prior
            .iter()
            .any(|r| !r.completed && r.at > now - Duration::hours(6))
        {
            bail!("Another operator holds this task");
        }
    }
    let mut next = state.clone();
    next.operator_runs.insert(
        name.into(),
        OperatorRun {
            source_set_digest: source["source_set_digest"]
                .as_str()
                .unwrap_or_default()
                .into(),
            reserved_requests: 2 * keys.len() as u32,
            selected: keys,
            at: now,
            completed: false,
            actual_requests: None,
        },
    );
    next.validate()?;
    Ok(next)
}
