//! Bounded reads of the diagnostic branch and the public Library indexes.
use reqwest::blocking::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};

pub(crate) const CAP: u64 = 4 * 1024 * 1024;
pub const REFERENCE: &str = "git/ref/heads/pages-sync-status";
pub const CONTENT: &str = "contents/data/version-status.v1.json?ref=pages-sync-status";

#[derive(Debug)]
pub(crate) enum ReadError {
    Transient(String),
    Permanent(String),
}

pub(crate) fn attempts<T>(
    mut read: impl FnMut() -> Result<T, ReadError>,
    mut pause: impl FnMut(Duration),
) -> Result<T, String> {
    for attempt in 0..3 {
        match read() {
            Ok(value) => return Ok(value),
            Err(ReadError::Transient(_)) if attempt < 2 => {
                pause(Duration::from_secs(attempt + 1));
            }
            Err(ReadError::Transient(error) | ReadError::Permanent(error)) => return Err(error),
        }
    }
    unreachable!()
}

fn decode(status: u16, raw: &[u8]) -> Result<Value, ReadError> {
    if matches!(status, 429 | 500 | 502 | 503 | 504) {
        return Err(ReadError::Transient(format!("observation HTTP {status}")));
    }
    if status == 404 {
        return Ok(json!({"status":404}));
    }
    if status != 200 {
        return Err(ReadError::Permanent(format!("observation HTTP {status}")));
    }
    if raw.len() as u64 > CAP {
        return Err(ReadError::Permanent(
            "observation read exceeds byte bound".into(),
        ));
    }
    let value: Value = crate::release_inventory::parse_json(raw)
        .map_err(|_| ReadError::Permanent("invalid observation JSON".into()))?;
    if !value.is_object() {
        return Err(ReadError::Permanent(
            "observation response must be an object".into(),
        ));
    }
    Ok(json!({"status":200,"value":value}))
}

fn read_once(request: RequestBuilder) -> Result<Value, ReadError> {
    let response = request
        .send()
        .map_err(|_| ReadError::Transient("diagnostic request failed".into()))?;
    let status = response.status().as_u16();
    // Classify the response before reading an unneeded error body.
    if status != 200 {
        return decode(status, &[]);
    }
    let mut raw = Vec::new();
    response
        .take(CAP + 1)
        .read_to_end(&mut raw)
        .map_err(|_| ReadError::Transient("diagnostic body read interrupted".into()))?;
    decode(status, &raw)
}

pub fn fetch(repository: &str, path: &str, token: &str) -> Result<Value, String> {
    if repository != crate::health::PAGES || !matches!(path, REFERENCE | CONTENT) {
        return Err("foreign diagnostic read target".into());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("pages-native-observation-read")
        .build()
        .map_err(|_| "could not initialize diagnostic reader")?;
    attempts(
        || {
            let mut request = client
                .get(format!("https://api.github.com/repos/{repository}/{path}"))
                .query(&[(
                    "pages_observation",
                    chrono::Utc::now().timestamp_nanos_opt(),
                )])
                .header("Accept", "application/vnd.github+json")
                .header("Cache-Control", "no-cache");
            if !token.is_empty() {
                request = request.bearer_auth(token);
            }
            read_once(request)
        },
        std::thread::sleep,
    )
}

pub(crate) const HISTORY: &str = "data/library-history.v1.json";
pub(crate) const RECEIPTS: &str = "data/ingestion-receipts.v1.json";
pub(crate) const HISTORY_DIR: &str = "data/library-history/";

// Use the same compact, key-sorted JSON for staging and observation. Only the
// resulting hex digest enters the URL. The name is a cache key, never evidence.
pub(crate) fn history_path(receipts: &Value) -> Result<String, String> {
    let encoded = serde_json::to_vec(receipts).map_err(|e| e.to_string())?;
    let digest = crate::public_inputs::digest(&encoded);
    Ok(format!("{HISTORY_DIR}{}.json", &digest[7..]))
}

fn matches_receipt(entry: &Value, receipt: &Value) -> bool {
    receipt["deployed"] == true
        && receipt["release_digest"].is_string()
        && receipt["library_entry_digest"].is_string()
        && entry["truth_release_digest"] == receipt["release_digest"]
        && entry["digest"] == receipt["library_entry_digest"]
}

// Only a single trailing deployed receipt can be ahead of the served history
// after a serialized publication. Never replace a conflict with an older pair.
fn recover_pair(
    observed: &Value,
    mut read: impl FnMut(&str) -> Result<Option<Value>, ReadError>,
    pause: impl FnMut(Duration),
) -> Result<Value, String> {
    let history = &observed["history"];
    let receipts = &observed["receipts"];
    let prior = history["entries"].as_array().ok_or("missing history")?;
    let rows = receipts["entries"].as_array().ok_or("missing receipts")?;
    let (extra, prefix) = rows.split_last().ok_or("empty receipts")?;
    if history["schema_version"] != "pages-library-history.v1"
        || receipts["schema_version"] != "pages-ingestion-receipts.v1"
        || prior.is_empty()
        || prior.len() != prefix.len()
        || history["current_truth_release_digest"] != prior[prior.len() - 1]["truth_release_digest"]
        || extra["deployed"] != true
        || !prior.iter().zip(prefix).all(|(h, r)| matches_receipt(h, r))
        || prior.iter().any(|h| {
            h["truth_release_digest"] == extra["release_digest"]
                || h["digest"] == extra["library_entry_digest"]
        })
    {
        return Err("receipt mismatch is not a single pending history append".into());
    }
    let alias = history_path(receipts)?;
    let missing = || ReadError::Permanent("missing public index".into());
    attempts(
        || {
            let mut next = read(HISTORY)?.ok_or_else(missing)?;
            // Query parameters can still hit the previous Pages origin cache.
            // Only the exact old history permits a lookup on the new path.
            // An older deployment may have no alias yet. In that case keep
            // the original retries, including the check for a changed ledger.
            let bound = if next == *history {
                read(&alias)?
            } else {
                None
            };
            let ledger = read(RECEIPTS)?.ok_or_else(missing)?;
            if let Some(copy) = bound {
                if copy["current_truth_release_digest"] != extra["release_digest"] {
                    return Err(ReadError::Permanent(
                        "wrong receipt-specific history tip".into(),
                    ));
                }
                next = copy;
            }
            let entries = next["entries"]
                .as_array()
                .ok_or_else(|| ReadError::Permanent("missing served history".into()))?;
            if next["schema_version"] != history["schema_version"]
                || !entries.starts_with(prior)
                || ledger != *receipts
            {
                return Err(ReadError::Permanent(
                    "served history or receipts changed".into(),
                ));
            }
            if entries == prior
                && next["current_truth_release_digest"] == history["current_truth_release_digest"]
            {
                return Err(ReadError::Transient(
                    "served history still trails receipts".into(),
                ));
            }
            if entries.len() != rows.len()
                || !matches_receipt(&entries[prior.len()], extra)
                || next["current_truth_release_digest"] != extra["release_digest"]
            {
                return Err(ReadError::Permanent(
                    "conflicting served history append".into(),
                ));
            }
            Ok(json!({"history":next,"receipts":ledger}))
        },
        pause,
    )
}

pub fn recover_served_pair(input: impl Read) -> Result<Value, String> {
    let mut raw = Vec::new();
    input
        .take(2 * CAP + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > 2 * CAP {
        return Err("served pair input exceeds byte bound".into());
    }
    let observed =
        crate::release_inventory::parse_json(&raw).map_err(|_| "invalid served pair JSON")?;
    let client = Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("pages-native-observation-read")
        .build()
        .map_err(|_| "could not initialize served pair reader")?;
    recover_pair(
        &observed,
        |path| {
            // Only fixed public paths and the locally derived history path.
            // Never attach GitHub credentials.
            let request = client
                .get(format!("https://www.trureturing.org/{path}"))
                .query(&[("reconcile", chrono::Utc::now().timestamp_nanos_opt())])
                .header("Cache-Control", "no-cache");
            let mut response = read_once(request)?;
            Ok((response["status"] == 200).then(|| response["value"].take()))
        },
        // Give public indexes more time to converge than a GitHub API retry.
        |delay| std::thread::sleep(delay * 5),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mismatched_pair() -> (Value, Value) {
        let mut pair = json!({
            "history":{"schema_version":"pages-library-history.v1", "current_truth_release_digest":"a",
                       "entries":[{"truth_release_digest":"a","digest":"x"}]},
            "receipts":{"schema_version":"pages-ingestion-receipts.v1",
                        "entries":[{"release_digest":"a","library_entry_digest":"x","deployed":true},
                                   {"release_digest":"b","library_entry_digest":"y","deployed":true}]}
        });
        let initial = pair.clone();
        pair["history"]["entries"]
            .as_array_mut()
            .unwrap()
            .push(json!({"truth_release_digest":"b","digest":"y"}));
        pair["history"]["current_truth_release_digest"] = json!("b");
        (initial, pair)
    }

    #[test]
    fn a_persistently_cached_history_can_be_confirmed_by_the_receipt_specific_public_path() {
        let (initial, complete) = mismatched_pair();
        let mut reads = Vec::new();
        let result = recover_pair(
            &initial,
            |path| {
                reads.push(path.to_owned());
                Ok(Some(match path {
                    HISTORY => initial["history"].clone(),
                    RECEIPTS => initial["receipts"].clone(),
                    _ => complete["history"].clone(),
                }))
            },
            |_| {},
        );
        assert_eq!(result.unwrap(), complete);
        let alias = history_path(&initial["receipts"]).unwrap();
        assert_eq!(reads, [HISTORY, &alias, RECEIPTS]);
    }

    #[test]
    fn receipt_path_depends_on_the_ledger_and_never_interpolates_input_text() {
        let ledger = json!({"entries":[{"note":"../?x","deployed":true}],"schema_version":"v1"});
        let reordered: Value = serde_json::from_str(
            r#"{ "schema_version": "v1", "entries":[{"deployed":true,"note":"../?x"}]}"#,
        )
        .unwrap();
        let path = history_path(&ledger).unwrap();
        assert_eq!(path, history_path(&reordered).unwrap());
        let key = path
            .strip_prefix(HISTORY_DIR)
            .unwrap()
            .strip_suffix(".json")
            .unwrap();
        assert_eq!(key.len(), 64);
        assert!(
            key.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        let mut changed = ledger;
        changed["entries"][0]["deployed"] = json!(false);
        assert_ne!(path, history_path(&changed).unwrap());
    }

    #[test]
    fn receipt_specific_copy_requires_an_exact_append_and_an_unchanged_public_ledger() {
        let (initial, complete) = mismatched_pair();
        for (pointer, value) in [
            ("/history/entries/0/digest", json!("changed")),
            ("/history/entries/1/truth_release_digest", json!("wrong")),
            ("/history/entries/1/digest", json!("rebound")),
            ("/history/current_truth_release_digest", json!("a")),
            ("/history/schema_version", json!("different")),
            ("/receipts/entries/0/deployed", json!(false)),
            ("/receipts/entries/1/deployed", json!(false)),
            ("/receipts/entries/1/library_entry_digest", json!("rebound")),
        ] {
            let mut bad = complete.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            let result = recover_pair(
                &initial,
                |path| {
                    Ok(Some(match path {
                        HISTORY => initial["history"].clone(),
                        RECEIPTS => bad["receipts"].clone(),
                        _ => bad["history"].clone(),
                    }))
                },
                |_| panic!("conflict retried"),
            );
            assert!(result.is_err(), "{pointer}");
        }
    }

    #[test]
    fn missing_canonical_indexes_do_not_confirm_a_copy() {
        let (initial, complete) = mismatched_pair();
        for missing in [HISTORY, RECEIPTS] {
            let result = recover_pair(
                &initial,
                |path| {
                    Ok(if path == missing {
                        None
                    } else if path == HISTORY {
                        Some(initial["history"].clone())
                    } else {
                        Some(complete["history"].clone())
                    })
                },
                |_| panic!("missing canonical index retried"),
            );
            assert!(result.is_err());
        }
    }

    #[test]
    fn pending_receipt_rechecks_both_indexes_and_preserves_the_served_prefix() {
        let (initial, complete) = mismatched_pair();
        let mut reads = vec![];
        let mut pauses = vec![];
        let result = recover_pair(
            &initial,
            |path| {
                reads.push(path.to_string());
                match path {
                    HISTORY if reads.len() == 1 => Ok(Some(initial["history"].clone())),
                    HISTORY => Ok(Some(complete["history"].clone())),
                    RECEIPTS => Ok(Some(complete["receipts"].clone())),
                    _ if path == history_path(&initial["receipts"]).unwrap() => Ok(None),
                    _ => panic!("unexpected public read"),
                }
            },
            |d| pauses.push(d),
        )
        .unwrap();
        let alias = history_path(&initial["receipts"]).unwrap();
        assert_eq!(reads, [HISTORY, &alias, RECEIPTS, HISTORY, RECEIPTS]);
        assert_eq!(pauses.len(), 1);
        assert_eq!(result, complete);
    }

    #[test]
    fn persistent_lag_has_three_bounded_reads_and_never_returns_stale_success() {
        let (initial, _) = mismatched_pair();
        let mut reads = 0;
        let result = recover_pair(
            &initial,
            |path| {
                reads += 1;
                Ok(match path {
                    HISTORY => Some(initial["history"].clone()),
                    RECEIPTS => Some(initial["receipts"].clone()),
                    _ => None,
                })
            },
            |_| {},
        );
        assert!(result.is_err());
        assert_eq!(reads, 9);
        assert!(recover_served_pair(&b"{\"history\":{},\"history\":{}}"[..]).is_err());
        assert!(recover_served_pair(std::io::repeat(0).take(2 * CAP + 1)).is_err());
    }

    #[test]
    fn rebinding_and_non_append_mismatches_do_not_start_recovery() {
        let (initial, complete) = mismatched_pair();
        for (key, value) in [
            ("release_digest", json!("a")),
            ("library_entry_digest", json!("x")),
            ("deployed", json!(false)),
        ] {
            let mut bad = initial.clone();
            bad["receipts"]["entries"][1][key] = value;
            assert!(recover_pair(&bad, |_| panic!("unexpected read"), |_| {}).is_err());
        }
        let mut bad = initial;
        bad["receipts"]["entries"][0]["library_entry_digest"] = json!("rebound");
        for invalid in [bad, complete] {
            assert!(recover_pair(&invalid, |_| panic!("unexpected read"), |_| {}).is_err());
        }
    }

    #[test]
    fn changed_history_rolled_back_receipts_and_wrong_tip_cannot_confirm_a_release() {
        let (initial, complete) = mismatched_pair();
        for (pointer, value) in [
            ("/history/entries/0/digest", json!("changed")),
            ("/history/entries/1/digest", json!("rebound")),
            ("/history/current_truth_release_digest", json!("a")),
            ("/receipts/entries/1/deployed", json!(false)),
            (
                "/receipts/entries",
                json!([initial["receipts"]["entries"][0]]),
            ),
        ] {
            let mut bad = complete.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            let result = recover_pair(
                &initial,
                |path| {
                    Ok(Some(
                        bad[if path == HISTORY {
                            "history"
                        } else {
                            "receipts"
                        }]
                        .clone(),
                    ))
                },
                |_| panic!("permanent conflict retried"),
            );
            assert!(result.is_err(), "{pointer}");
        }
    }

    #[test]
    fn gateway_timeouts_are_retried_before_returning_the_complete_read() {
        let mut calls = 0;
        let mut waits = Vec::new();
        let value = attempts(
            || {
                calls += 1;
                if calls < 3 {
                    decode(504, &[])
                } else {
                    decode(200, br#"{"sha":"bound"}"#)
                }
            },
            |duration| waits.push(duration),
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(waits, [Duration::from_secs(1), Duration::from_secs(2)]);
        assert_eq!(value["value"]["sha"], "bound");
    }

    #[test]
    fn exhausted_transient_reads_fail_instead_of_becoming_missing_content() {
        let mut calls = 0;
        assert!(
            attempts(
                || {
                    calls += 1;
                    decode(504, &[])
                },
                |_| {}
            )
            .is_err()
        );
        assert_eq!(calls, 3);
    }

    #[test]
    fn missing_permanent_and_malformed_results_are_not_retried() {
        for (status, body) in [
            (404, &b""[..]),
            (403, &b""[..]),
            (200, &b"{"[..]),
            (200, &b"[]"[..]),
            (200, &br#"{"sha":"a","sha":"b"}"#[..]),
        ] {
            let mut calls = 0;
            let result = attempts(
                || {
                    calls += 1;
                    decode(status, body)
                },
                |_| panic!("permanent read retried"),
            );
            assert_eq!(calls, 1);
            if status == 404 {
                assert_eq!(result.unwrap()["status"], 404);
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn transport_failures_and_interrupted_bodies_retry_without_partial_output() {
        let mut calls = 0;
        let result = attempts(
            || {
                calls += 1;
                if calls < 3 {
                    Err(ReadError::Transient("interrupted body".into()))
                } else {
                    decode(200, br#"{"content":"complete"}"#)
                }
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(result["value"]["content"], "complete");
    }

    #[test]
    fn credentials_cannot_be_sent_to_another_repository_or_path() {
        assert!(fetch("foreign/repo", CONTENT, "secret").is_err());
        for path in [
            "../foreign",
            "actions/runs",
            "https://evil.test",
            "contents/another?ref=dev",
        ] {
            assert!(fetch(crate::health::PAGES, path, "secret").is_err());
        }
    }
}
