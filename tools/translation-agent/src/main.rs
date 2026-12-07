use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use clap::Parser;
use pages_translation_agent::*;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Parser)]
struct Args {
    #[arg(value_parser=["inspect","prepare","work","finish","takeover","publish-takeover"])]
    action: String,
    #[arg(long)]
    directory: PathBuf,
    #[arg(long)]
    task: Option<PathBuf>,
    #[arg(long)]
    github_output: Option<PathBuf>,
    #[arg(long)]
    expected_release_digest: Option<String>,
    /// Explicit local operator identity. Not accepted by scheduled actions.
    #[arg(long)]
    operation: Option<String>,
    /// Optional corrected fields keyed by source result ID; review only.
    #[arg(long)]
    candidates: Option<PathBuf>,
}

fn execute(input: Value) -> Result<Value> {
    provider::execute(input)
}
fn api(path: &str, input: Option<&Value>) -> Result<Value> {
    provider::github(path, input, false)
}
fn load_state() -> Result<(State, String)> {
    let record = api(&format!("contents/{STATE_PATH}?ref={BRANCH}"), None)?;
    let raw = STANDARD.decode(
        record["content"]
            .as_str()
            .context("Missing history content")?
            .split_whitespace()
            .collect::<String>(),
    )?;
    let state: State = serde_json::from_slice(&raw)?;
    state.validate()?;
    Ok((
        state,
        record["sha"]
            .as_str()
            .context("Missing history SHA")?
            .into(),
    ))
}
fn save_state(state: &State, sha: &str) -> Result<()> {
    state.validate()?;
    api(
        &format!("contents/{STATE_PATH}"),
        Some(&json!({"branch":BRANCH,"sha":sha,
        "message":"Reserve and checkpoint bounded Chinese translation pool",
        "content":STANDARD.encode(serde_json::to_vec(state)?)})),
    )?;
    Ok(())
}
fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn write(path: &Path, value: &Value) -> Result<()> {
    fs::create_dir_all(path.parent().context("Missing parent directory")?)?;
    let staging = path.with_extension("json.tmp");
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    fs::write(&staging, bytes)?;
    fs::rename(staging, path)?;
    Ok(())
}
fn outputs(path: Option<&PathBuf>, pairs: &[(&str, String)]) -> Result<()> {
    if let Some(path) = path {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        for (key, value) in pairs {
            ensure!(!value.contains('\n'), "Unsafe output");
            writeln!(file, "{key}={value}")?;
        }
    }
    Ok(())
}
fn report(value: &Value) -> Result<()> {
    println!("{value}");
    if let Ok(path) = env::var("GITHUB_STEP_SUMMARY") {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        writeln!(
            file,
            "Rust Chinese translation pool\n\n```json\n{}\n```",
            serde_json::to_string_pretty(value)?
        )?;
    }
    Ok(())
}
fn inputs(expected: Option<&str>) -> Result<Value> {
    execute(
        json!({"action":"inputs","repository":REPOSITORY,"expected_release_digest":expected.filter(|s|!s.is_empty())}),
    )
}
fn admitted(source: &Value, cache: &Value) -> Result<Value> {
    execute(json!({"action":"admit","source":source,"cache":cache}))
}
fn row<'a>(task: &'a Value, key: &Value) -> Result<&'a Value> {
    task["source"]["results"]
        .as_array()
        .context("Missing frozen source")?
        .iter()
        .find(|r| r["source_digest"] == *key)
        .context("Foreign task key")
}

fn worker(
    task: &Value,
    directory: &Path,
    operator: bool,
    candidates: &Value,
    run_item: fn(Value) -> Result<Value>,
) -> Result<Value> {
    let mut result = json!({"schema_version":SCHEMA,"run_id":task["run_id"],"attempt":task["attempt"],"entries":{},"failed":[],"requests":0,"started":[]});
    let path = directory.join("result.json");
    ensure!(
        !path.exists(),
        "Result already exists; do not replay model work"
    );
    write(&path, &result)?;
    for batch in task["selected"]
        .as_array()
        .context("Missing selection")?
        .chunks(2)
    {
        for key in batch {
            result["started"].as_array_mut().unwrap().push(key.clone());
        }
        // Persist intent before transport. A crashed item cannot silently replay.
        write(&path, &result)?;
        let responses = std::thread::scope(|scope| -> Result<Vec<(Value, Value)>> {
            let mut handles = vec![];
            for key in batch {
                let item = row(task, key)?.clone();
                let content = content_key(&item)?;
                let candidate = candidates.get(item["id"].as_str().unwrap()).cloned();
                let request = json!({"action":"item","source":task["source"],"item":item,"operator":operator,
                    "candidate":candidate,"feedback":task["feedback"][&content]});
                handles.push((key.clone(), scope.spawn(move || run_item(request))));
            }
            handles.into_iter().map(|(key,handle)| {
                let response=handle.join().map_err(|_|anyhow::anyhow!("Worker panicked"))?
                    .unwrap_or_else(|error|json!({"entries":{},"requests":2,"failed":[{"id":row(task,&key).unwrap()["id"],"error":error.to_string()}]}));
                Ok((key,response))
            }).collect()
        })?;
        for (key, response) in responses {
            ensure!(
                response["requests"].as_u64().is_some_and(|n| n <= 2),
                "Worker exceeded per-item limit"
            );
            for (digest, entry) in response["entries"]
                .as_object()
                .context("Missing worker entries")?
            {
                ensure!(*digest == key.as_str().unwrap(), "Foreign worker output");
                result["entries"][digest] = entry.clone();
            }
            let total =
                result["requests"].as_u64().unwrap() + response["requests"].as_u64().unwrap();
            result["requests"] = json!(total);
            for failure in response["failed"]
                .as_array()
                .context("Missing failure results")?
            {
                result["failed"]
                    .as_array_mut()
                    .unwrap()
                    .push(failure.clone());
            }
            eprintln!(
                "Translation checkpoint: {} accepted, {} deferred",
                result["entries"].as_object().unwrap().len(),
                result["failed"].as_array().unwrap().len()
            );
            write(&path, &result)?;
        }
    }
    Ok(result)
}

fn finish(task: &Value, result: &Value, operator: bool) -> Result<Value> {
    let (mut state, sha) = load_state()?;
    validate_result(task, result, &state, operator)?;
    let accepted = admitted(
        &task["source"],
        &json!({"schema_version":"research-translations.v1","policy":POLICY,"locale":"zh-CN","entries":result["entries"]}),
    )?;
    ensure!(
        accepted["entries"] == result["entries"],
        "Output failed full-source/notation admission"
    );
    for failure in result["failed"].as_array().context("Invalid failures")? {
        if failure["feedback"].is_object() {
            let item = task["source"]["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == failure["id"])
                .context("Foreign failure")?;
            ensure!(
                task["selected"]
                    .as_array()
                    .unwrap()
                    .contains(&item["source_digest"]),
                "Unselected failure"
            );
            state
                .feedback
                .insert(content_key(item)?, failure["feedback"].clone());
        }
    }
    for key in result["entries"].as_object().unwrap().keys() {
        state
            .feedback
            .remove(&content_key(row(task, &json!(key))?)?);
    }
    if operator {
        let run = state
            .operator_runs
            .get_mut(task["run_id"].as_str().unwrap())
            .context("Missing operator reservation")?;
        run.actual_requests = Some(result["requests"].as_u64().context("Missing usage")? as u32);
    } else if let Some(run) = state
        .automatic_runs
        .get_mut(task["run_id"].as_str().unwrap())
    {
        run.actual_requests = Some(result["requests"].as_u64().context("Missing usage")? as u32);
    }
    // Retain failure feedback even if publication later fails. The next run can
    // correct the actual rejected draft rather than generating it from scratch.
    save_state(&state, &sha)?;
    let latest = inputs(None)?;
    let previous = &latest["previous"];
    let mut cache = previous.clone();
    for (key, entry) in result["entries"].as_object().unwrap() {
        cache["entries"][key] = entry.clone();
    }
    let changed = cache != *previous;
    let current = admitted(&latest["source"], &cache)?;
    let pending = latest["source"]["results"].as_array().unwrap().len()
        - current["entries"].as_object().unwrap().len();
    if changed {
        let revision = env::var("GITHUB_SHA").unwrap_or_else(|_| {
            String::from_utf8(
                Command::new("git")
                    .args(["rev-parse", "HEAD"])
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .trim()
            .into()
        });
        execute(
            json!({"action":"publish","source":task["source"],"cache":cache,"previous":previous,"repository":REPOSITORY,"revision":revision}),
        )?;
    }
    // Release the shared claim only after the reviewed cache is durable. A
    // failed cache write retains the claim and can resume without model work.
    let (mut latest_state, latest_sha) = load_state()?;
    let run = if operator {
        latest_state
            .operator_runs
            .get_mut(task["run_id"].as_str().unwrap())
    } else {
        latest_state
            .automatic_runs
            .get_mut(task["run_id"].as_str().unwrap())
    };
    if let Some(run) = run {
        run.completed = true;
        save_state(&latest_state, &latest_sha)?;
    }
    let keys: Vec<String> = current["entries"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let exhausted = exhausted_tasks(&latest["source"], &keys, &latest_state)?;
    let incomplete =
        result["entries"].as_object().unwrap().len() != task["selected"].as_array().unwrap().len();
    Ok(
        json!({"accepted_now":result["entries"].as_object().unwrap().len(),"pending":pending,
        "requests":result["requests"],"changed":changed,"failed":result["failed"],
        "has_failures":incomplete || !result["failed"].as_array().unwrap().is_empty(),
        "action_required":!exhausted.is_empty(),"exhausted":exhausted}),
    )
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        env::var("GITHUB_REPOSITORY").unwrap_or_else(|_| REPOSITORY.into()) == REPOSITORY,
        "Foreign caller"
    );
    fs::create_dir_all(&args.directory)?;
    if args.action == "inspect" {
        let input = inputs(args.expected_release_digest.as_deref())?;
        let admitted = input["admitted"]
            .as_array()
            .context("Missing admitted entries")?;
        let pending: Vec<_> = input["source"]["results"]
            .as_array()
            .context("Missing source rows")?
            .iter()
            .filter(|row| !admitted.contains(&row["source_digest"]))
            .cloned()
            .collect();
        if let Some(path) = args.candidates.as_ref() {
            execute(
                json!({"action":"check-candidates","source":input["source"],"candidates":read(path)?}),
            )?;
        }
        write(&args.directory.join("inputs.json"), &input)?;
        write(&args.directory.join("pending.json"), &json!(pending))?;
        let (state, _) = load_state()?;
        report(
            &json!({"total":input["source"]["results"].as_array().unwrap().len(),
            "accepted":admitted.len(),"pending":pending.len(),"requests":0,
            "source_commit":input["source"]["source_commit"],"release":input["source"]["truth_release_digest"],
            "daily_reserved_requests":state.daily_requests,"operator_operations":state.operator_runs.len()}),
        )?;
        return Ok(());
    }
    if args.action == "publish-takeover" {
        ensure!(
            env::var("GITHUB_ACTIONS").unwrap_or_default() != "true",
            "Operator publication is local and explicit"
        );
        let task = read(&args.directory.join("task.json"))?;
        let result = read(&args.directory.join("result.json"))?;
        report(&finish(&task, &result, true)?)?;
        return Ok(());
    }
    if args.action == "takeover" {
        ensure!(
            env::var("GITHUB_ACTIONS").unwrap_or_default() != "true",
            "Operator takeover is local and explicit, never a scheduled budget override"
        );
        let operation = args.operation.context("Explicit --operation is required")?;
        let candidate = match args.candidates {
            Some(ref path) => read(path)?,
            None => json!({}),
        };
        ensure!(candidate.is_object(), "Invalid candidate inventory");
        let input = inputs(args.expected_release_digest.as_deref())?;
        execute(
            json!({"action":"check-candidates","source":input["source"],"candidates":candidate}),
        )?;
        let admitted = input["admitted"].as_array().unwrap();
        let selected: Vec<Value> = input["source"]["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                !admitted.contains(&row["source_digest"])
                    && (candidate.as_object().unwrap().is_empty()
                        || candidate.get(row["id"].as_str().unwrap()).is_some())
            })
            .take(64)
            .cloned()
            .collect();
        if selected.is_empty() {
            report(&json!({"pending":0,"selected":0,"requests":0}))?;
            return Ok(());
        }
        if !candidate.as_object().unwrap().is_empty() {
            ensure!(
                candidate.as_object().unwrap().len() == selected.len(),
                "Candidate ID is missing or already translated; refresh the task pool"
            );
        }
        let (state, sha) = load_state()?;
        let state = reserve_operator(&state, &input["source"], &selected, &operation, Utc::now())?;
        let task = json!({"schema_version":SCHEMA,"repository":REPOSITORY,"run_id":operation,"attempt":"1",
            "source":input["source"],"previous":input["previous"],"selected":selected.iter().map(|r|r["source_digest"].clone()).collect::<Vec<_>>(),"feedback":state.feedback});
        ensure!(
            !args.directory.join("task.json").exists(),
            "Operator directory already contains a task"
        );
        save_state(&state, &sha)?;
        write(&args.directory.join("task.json"), &task)?;
        report(
            &json!({"operator_tasks":selected.len(),"reserved_requests":2*selected.len(),"operation":task["run_id"]}),
        )?;
        let result = worker(&task, &args.directory, true, &candidate, provider::execute)?;
        let stats = finish(&task, &result, true)?;
        report(&stats)?;
        return Ok(());
    }
    let run = env::var("GITHUB_RUN_ID").context("GitHub run identity required")?;
    let attempt = env::var("GITHUB_RUN_ATTEMPT").context("GitHub attempt required")?;
    match args.action.as_str() {
        "prepare" => {
            ensure!(
                env::var("GITHUB_REF")? == "refs/heads/dev",
                "Expected dev workflow"
            );
            let input = match inputs(args.expected_release_digest.as_deref()) {
                Ok(input) => input,
                Err(error) if error.downcast_ref::<provider::SourcePending>().is_some() => {
                    let pending = error.downcast_ref::<provider::SourcePending>().unwrap();
                    outputs(
                        args.github_output.as_ref(),
                        &[
                            ("has_work", "false".into()),
                            ("pending", "unknown".into()),
                            ("action_required", "false".into()),
                        ],
                    )?;
                    report(
                        &json!({"status":"deferred","reason":"awaiting-served-release",
                        "expected_release_digest":pending.expected,"pending":null,"requests":0,
                        "action_required":false,"resume":"next hourly source check"}),
                    )?;
                    eprintln!(
                        "::notice::{error}; deferred until the next source check without a reservation."
                    );
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let (state, sha) = load_state()?;
            let admitted: Vec<String> = serde_json::from_value(input["admitted"].clone())?;
            let (task, next) = plan(
                input["source"].clone(),
                input["previous"].clone(),
                &admitted,
                &state,
                &run,
                &attempt,
                Utc::now(),
            )?;
            if next != state {
                save_state(&next, &sha)?;
            }
            write(&args.directory.join("task.json"), &task)?;
            outputs(
                args.github_output.as_ref(),
                &[
                    (
                        "has_work",
                        (!task["selected"].as_array().unwrap().is_empty()).to_string(),
                    ),
                    ("pending", task["summary"]["pending"].to_string()),
                    (
                        "action_required",
                        task["summary"]["action_required"].to_string(),
                    ),
                ],
            )?;
            report(&task["summary"])?;
        }
        "work" => {
            let task = read(&args.task.context("--task required")?)?;
            validate_task(&task, &run, &attempt)?;
            admitted(&task["source"], &task["previous"])?;
            let result = worker(&task, &args.directory, false, &json!({}), provider::execute)?;
            report(
                &json!({"accepted":result["entries"].as_object().unwrap().len(),"requests":result["requests"],"failed":result["failed"]}),
            )?;
        }
        "finish" => {
            let task = read(&args.task.context("--task required")?)?;
            validate_task(&task, &run, &attempt)?;
            let result = read(&args.directory.join("result.json"))?;
            let stats = finish(&task, &result, false)?;
            outputs(
                args.github_output.as_ref(),
                &[
                    ("changed", stats["changed"].to_string()),
                    ("pending", stats["pending"].to_string()),
                    ("has_failures", stats["has_failures"].to_string()),
                    ("action_required", stats["action_required"].to_string()),
                ],
            )?;
            report(&stats)?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_siblings_are_checkpointed_and_work_cannot_replay() {
        let dir = tempfile::tempdir().unwrap();
        let task = json!({"run_id":"100","attempt":"1","selected":["a","b"],"feedback":{},
            "source":{"results":[{"id":"first","source_digest":"a","kind":"proved","fields":{}},
                                   {"id":"second","source_digest":"b","kind":"proved","fields":{}}]}});
        fn transport(value: Value) -> Result<Value> {
            if value["item"]["id"] == "second" {
                bail_local()
            } else {
                Ok(json!({"entries":{"a":{"id":"first"}},"requests":2,"failed":[]}))
            }
        }
        fn bail_local() -> Result<Value> {
            Err(anyhow::anyhow!("Interrupted provider"))
        }
        let result = worker(&task, dir.path(), false, &json!({}), transport).unwrap();
        assert_eq!(result["entries"].as_object().unwrap().len(), 1);
        assert_eq!(result["failed"].as_array().unwrap().len(), 1);
        assert_eq!(result["requests"], 4);
        assert_eq!(read(&dir.path().join("result.json")).unwrap(), result);
        assert!(worker(&task, dir.path(), false, &json!({}), transport).is_err());
    }
}
