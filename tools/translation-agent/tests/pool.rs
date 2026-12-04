use chrono::{Duration, TimeZone, Utc};
use pages_translation_agent::*;
use serde_json::{Value, json};

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap()
}
fn source(n: usize) -> Value {
    let rows:Vec<_>=(0..n).map(|i|json!({"id":format!("result-{i}"),"kind":"proved","source_digest":format!("sha256:{i:064x}"),
        "source_binding":"binding","fields":{"finding":format!("Bound {i}")}})).collect();
    json!({"results":rows,"source_set_digest":format!("sha256:{:064x}",99),"source_commit":"a".repeat(40),"truth_release_digest":format!("sha256:{:064x}",100)})
}
fn planned(s: &Value, state: &State, run: &str, t: chrono::DateTime<Utc>) -> (Value, State) {
    plan(s.clone(), json!({"entries":{}}), &[], state, run, "1", t).unwrap()
}

#[test]
fn canonical_content_identity_matches_python_legacy_history() {
    let row = json!({"kind":"proved","fields":{"finding":"一个界","formal_title":"Bound"}});
    assert_eq!(
        content_key(&row).unwrap(),
        "sha256:7b7c455e115f7654a8bf1c88a1620169d4838a5bed3411daa3e90494f28a7907"
    );
}

#[test]
fn duplicate_wakeup_and_rerun_cannot_spend_again() {
    let s = source(2);
    let (task, state) = planned(&s, &State::empty(), "100", now());
    assert_eq!(task["selected"].as_array().unwrap().len(), 2);
    assert!(
        planned(&s, &state, "100", now() + Duration::days(1)).0["selected"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        plan(
            s.clone(),
            json!({}),
            &[],
            &State::empty(),
            "101",
            "2",
            now()
        )
        .unwrap()
        .0["selected"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(validate_task(&task, "100", "2").is_err());
    assert!(validate_task(&task, "101", "1").is_err());
    let keys = s["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["source_digest"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let (again, saved) = plan(s, json!({}), &keys, &state, "102", "1", now()).unwrap();
    assert_eq!(again["summary"]["pending"], 0);
    assert_eq!(saved, state);
}

#[test]
fn batch_and_daily_caps_survive_independent_runs() {
    let s = source(80);
    let mut state = State::empty();
    for i in 100..104 {
        let (task, next) = planned(&s, &state, &i.to_string(), now());
        state = next;
        assert_eq!(task["selected"].as_array().unwrap().len(), 16);
    }
    let (task, state) = planned(&s, &state, "105", now());
    assert_eq!(state.daily_requests["2026-11-30"], 128);
    assert!(task["selected"].as_array().unwrap().is_empty());
    assert_eq!(task["summary"]["status"], "deferred");
    assert_eq!(task["summary"]["action_required"], false);
    assert_eq!(task["summary"]["resume_after"], "2026-12-01T00:00:00+00:00");
    assert!(
        task["summary"]["deferred"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["reason"] == "daily request allowance exhausted")
    );
}

#[test]
fn unchanged_text_retains_six_hour_and_three_attempt_limits_across_source_pins() {
    let mut s = source(1);
    let (_, mut state) = planned(&s, &State::empty(), "100", now());
    s["results"][0]["source_digest"] = json!(format!("sha256:{:064x}", 123));
    assert!(
        planned(&s, &state, "101", now() + Duration::hours(1)).0["selected"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let waiting = planned(&s, &state, "101", now() + Duration::hours(1)).0;
    assert_eq!(waiting["summary"]["status"], "deferred");
    assert_eq!(waiting["summary"]["action_required"], false);
    for (i, h) in [(102, 7), (103, 14)] {
        state = planned(&s, &state, &i.to_string(), now() + Duration::hours(h)).1;
    }
    assert!(
        planned(&s, &state, "104", now() + Duration::days(30)).0["selected"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let exhausted = planned(&s, &state, "105", now() + Duration::days(30)).0;
    assert_eq!(exhausted["summary"]["status"], "action_required");
    assert_eq!(exhausted["summary"]["exhausted"], json!(["result-0"]));
}

#[test]
fn daily_wait_cannot_mask_permanent_failure_but_accepted_text_clears_it() {
    let s = source(2);
    let mut state = State::empty();
    for (run, hours) in [(100, 0), (101, 7), (102, 14)] {
        state = planned(&s, &state, &run.to_string(), now() + Duration::hours(hours)).1;
    }
    state
        .daily_requests
        .insert("2026-12-01".into(), DAILY_REQUESTS);
    let (task, _) = planned(&s, &state, "103", now() + Duration::days(1));
    assert_eq!(task["summary"]["status"], "action_required");
    assert_eq!(task["summary"]["exhausted"].as_array().unwrap().len(), 2);
    let accepted = s["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["source_digest"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let (task, _) = plan(
        s,
        json!({}),
        &accepted,
        &state,
        "104",
        "1",
        now() + Duration::days(1),
    )
    .unwrap();
    assert_eq!(task["summary"]["status"], "complete");
    assert_eq!(task["summary"]["action_required"], false);
    assert_eq!(task["summary"]["pending"], 0);
}

#[test]
fn legacy_ledger_is_read_without_reset_and_corruption_closes_admission() {
    let old = json!({"schema_version":SCHEMA,"repository":REPOSITORY,"tasks":{},"daily_requests":{"2026-11-29":128}});
    let state: State = serde_json::from_value(old).unwrap();
    state.validate().unwrap();
    assert_eq!(state.daily_requests["2026-11-29"], 128);
    for bad in [
        json!({"schema_version":SCHEMA,"repository":"foreign/repo","tasks":{},"daily_requests":{}}),
        json!({"schema_version":SCHEMA,"repository":REPOSITORY,"tasks":{},"daily_requests":{"2026-11-30":129}}),
    ] {
        assert!(
            serde_json::from_value::<State>(bad)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}

#[test]
fn explicit_operator_run_is_bounded_persistent_and_shared_with_automatic_pool() {
    let s = source(3);
    let selected = s["results"].as_array().unwrap();
    let mut state =
        reserve_operator(&State::empty(), &s, selected, "operator-20261130", now()).unwrap();
    assert!(state.daily_requests.is_empty());
    assert_eq!(
        state.operator_runs["operator-20261130"].reserved_requests,
        6
    );
    assert!(
        planned(&s, &state, "100", now()).0["selected"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(reserve_operator(&state, &s, selected, "operator-20261130", now()).is_err());
    assert!(reserve_operator(&state, &s, selected, "another", now()).is_err());
    state
        .operator_runs
        .get_mut("operator-20261130")
        .unwrap()
        .completed = true;
    for name in [
        "correction-1",
        "correction-2",
        "correction-3",
        "correction-4",
        "correction-5",
    ] {
        state = reserve_operator(&state, &s, selected, name, now()).unwrap();
        state.operator_runs.get_mut(name).unwrap().completed = true;
    }
    assert!(reserve_operator(&state, &s, selected, "correction-6", now()).is_err());
    assert!(
        reserve_operator(
            &State::empty(),
            &source(65),
            source(65)["results"].as_array().unwrap(),
            "oversized",
            now()
        )
        .is_err()
    );
}

#[test]
fn result_cannot_publish_foreign_source_model_or_missing_reservation() {
    let s = source(1);
    let (task, state) = planned(&s, &State::empty(), "100", now());
    let key = s["results"][0]["source_digest"].as_str().unwrap();
    let entry = json!({"id":"result-0","source_binding":"binding","source_commit":s["source_commit"],"truth_release_digest":s["truth_release_digest"],"review":{"model":MODEL},"generation":{"model":MODEL}});
    let result = json!({"schema_version":SCHEMA,"run_id":"100","attempt":"1","entries":{key:entry},"requests":2});
    validate_result(&task, &result, &state, false).unwrap();
    assert!(validate_result(&task, &result, &State::empty(), false).is_err());
    for field in [
        "source_commit",
        "truth_release_digest",
        "source_binding",
        "id",
    ] {
        let mut bad = result.clone();
        bad["entries"][key][field] = json!("tampered");
        assert!(validate_result(&task, &bad, &state, false).is_err());
    }
    let mut bad = result.clone();
    bad["entries"][key]["review"]["model"] = json!("other");
    assert!(validate_result(&task, &bad, &state, false).is_err());
    let mut bad = result;
    bad["requests"] = json!(3);
    assert!(validate_result(&task, &bad, &state, false).is_err());
}

#[test]
fn local_operator_cannot_duplicate_an_active_automatic_worker() {
    let s = source(1);
    let (_, mut state) = planned(&s, &State::empty(), "200", now());
    let selected = s["results"].as_array().unwrap();
    assert!(reserve_operator(&state, &s, selected, "operator-live", now()).is_err());
    state.automatic_runs.get_mut("200").unwrap().completed = true;
    assert!(reserve_operator(&state, &s, selected, "operator-finished", now()).is_ok());
}
