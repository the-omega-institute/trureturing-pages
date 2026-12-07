//! Retry only bounded, read-only reads of this repository's diagnostic state.
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{io::Read, time::Duration};

const CAP: u64 = 4 * 1024 * 1024;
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
        },
        std::thread::sleep,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
