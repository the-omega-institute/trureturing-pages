//! Rolling deployment admission owned by Pages, not by research producers.
pub mod acquisition;
pub mod archive_cache;
mod archive_git;
pub mod archive_store;
pub mod build_inputs;
pub mod history_read;
pub mod observation_read;
pub mod public_inputs;
pub mod timeline;

/// Pages serves mutable publication indexes with Cache-Control: max-age=600.
pub const PAGES_INDEX_CACHE_SECONDS: u32 = 600;
pub mod deployment;
pub mod health;
pub mod publication_queue;
pub mod refresh;
pub mod release_inventory;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

pub fn admit(rows: &Value, now: DateTime<Utc>) -> Result<Value, String> {
    let rows = rows
        .as_array()
        .ok_or("deployment inventory must be an array")?;
    if rows.len() > 100 {
        return Err("deployment inventory exceeds requested bound".into());
    }
    let mut count = 0;
    for row in rows {
        if row["environment"] != "github-pages" {
            return Err("deployment inventory has a foreign environment".into());
        }
        let date = row["created_at"]
            .as_str()
            .ok_or("deployment creation time missing")?;
        let date = DateTime::parse_from_rfc3339(date)
            .map_err(|_| "invalid deployment creation time")?
            .with_timezone(&Utc);
        if date > now + Duration::minutes(5) {
            return Err("deployment time is in the future".into());
        }
        // Count all created deployments, including failed/in-progress ones.
        // This is conservative with respect to the Pages ten-per-hour limit.
        if date > now - Duration::hours(1) {
            count += 1;
        }
    }
    Ok(
        json!({"schema":"pages.deployment-admission.v1","allow_deploy":count<10,"deployments_last_hour":count,"limit":10,"observed_at":now.to_rfc3339()}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    fn now() -> DateTime<Utc> {
        "2026-12-01T01:00:00Z".parse().unwrap()
    }
    fn row(t: &str) -> Value {
        json!({"environment":"github-pages","created_at":t})
    }
    #[test]
    fn tenth_created_deployment_defers_without_override() {
        let rows = vec![row("2026-12-01T00:59:00Z"); 10];
        assert_eq!(admit(&json!(rows), now()).unwrap()["allow_deploy"], false);
        assert_eq!(
            admit(&json!(vec![row("2026-12-01T00:59:00Z"); 9]), now()).unwrap()["allow_deploy"],
            true
        );
    }
    #[test]
    fn completed_old_hour_does_not_block_new_publication() {
        assert_eq!(
            admit(&json!([row("2026-12-01T00:00:00Z")]), now()).unwrap()["deployments_last_hour"],
            0
        );
    }
    #[test]
    fn invalid_inventory_never_becomes_permission_to_deploy() {
        for rows in [
            json!({}),
            json!([{}]),
            json!([{"environment":"other","created_at":"2026-12-01T00:59:00Z"}]),
            json!([row("2026-12-01T02:00:00Z")]),
        ] {
            assert!(admit(&rows, now()).is_err());
        }
    }
    #[test]
    fn full_recent_inventory_still_defers() {
        assert_eq!(
            admit(&json!(vec![row("2026-12-01T00:59:00Z"); 100]), now()).unwrap()["allow_deploy"],
            false
        );
    }
}
