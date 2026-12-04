use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn selection_outputs_bind_workflow_to_oldest_release_and_empty_plan_requests_fallback() {
    let dir = std::env::temp_dir().join(format!(
        "pages-queue-test-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let plan_path = dir.join("plan.json");
    let output_path = dir.join("outputs");
    let mut plan = json!({"schema_version":"pages-release-reconciliation.v1","limit":1,
        "selected":[{"digest":format!("sha256:{}", "b".repeat(64)),"source_commit":"a".repeat(40)}]});
    let execute = |plan: &Value| {
        fs::write(&plan_path, plan.to_string()).unwrap();
        fs::write(&output_path, "").unwrap();
        Command::new(env!("CARGO_BIN_EXE_pages-publication-queue"))
            .arg("select")
            .arg(&plan_path)
            .env("GITHUB_OUTPUT", &output_path)
            .output()
            .unwrap()
    };
    let result = execute(&plan);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let outputs = fs::read_to_string(&output_path).unwrap();
    assert!(outputs.contains(&format!("release_digest=sha256:{}\n", "b".repeat(64))));
    assert!(outputs.contains("should_build=true\n"));
    assert!(outputs.contains("rebuild=false\n"));
    plan["selected"] = json!([]);
    let result = execute(&plan);
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["refresh_current"],
        true
    );
    assert!(fs::read_to_string(&output_path).unwrap().is_empty());
    let result = execute(&json!({"selected":[]}));
    assert!(!result.status.success());
    assert!(fs::read_to_string(&output_path).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}
