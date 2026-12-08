use pages_translation_agent::{MODEL, contract as c, provider as p};
use serde_json::{Value, json};

#[test]
fn python_notation_contract_fixtures_are_preserved_in_rust() {
    let cases: Value = serde_json::from_str(include_str!("fixtures/literals.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let source = case["source"].as_str().unwrap();
        let (masked, literals) = c::protect(source).unwrap();
        assert_eq!(masked, case["masked"], "{source}");
        assert_eq!(
            serde_json::to_value(&literals).unwrap(),
            case["literals"],
            "{source}"
        );
        assert_eq!(c::restore(&masked, &literals).unwrap(), source);
        if let Some(candidate) = case["candidate"].as_str() {
            assert_eq!(
                c::mask_candidate(source, candidate).unwrap(),
                case["candidate_mask"],
                "{source}"
            );
        }
    }
}

#[test]
fn existing_python_reviewed_cache_is_admitted_without_model_retranslation() {
    let value: Value = serde_json::from_str(include_str!("fixtures/reviewed.json")).unwrap();
    c::validate_source(&value["source"]).unwrap();
    c::validate_cache(&value["cache"]).unwrap();
    assert_eq!(
        c::admit(&value["source"], &value["cache"]).unwrap(),
        value["cache"]
    );
    let mut bad = value.clone();
    bad["source"]["results"][0]["fields"]["finding"] = json!("Unbound change");
    assert!(c::admit(&bad["source"], &bad["cache"]).is_err());
    let mut bad = value;
    let key = bad["cache"]["entries"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    bad["cache"]["entries"][&key]["review"]["passed"] = json!(false);
    assert!(c::validate_cache(&bad["cache"]).is_err());
}

#[test]
fn generated_translation_projection_requires_the_exact_deployment_source() {
    let value: Value = serde_json::from_str(include_str!("fixtures/reviewed.json")).unwrap();
    let deployment = json!({"schema":"pages-deployment-manifest.v1",
        "source_commit":value["source"]["source_commit"],
        "release_digest":value["source"]["truth_release_digest"]});
    assert_eq!(
        c::project_for_deployment(&value["source"], &value["cache"], &deployment).unwrap(),
        value["cache"]
    );
    for key in ["source_commit", "release_digest", "schema"] {
        let mut changed = deployment.clone();
        changed[key] = json!("foreign");
        assert!(c::project_for_deployment(&value["source"], &value["cache"], &changed).is_err());
    }
    let mut source = value["source"].clone();
    source["results"] = json!([]);
    source["source_set_digest"] = json!(pages_translation_agent::hash(&json!([])).unwrap());
    assert_eq!(
        c::project_for_deployment(&source, &value["cache"], &deployment).unwrap(),
        c::empty_cache()
    );
}

#[test]
fn formula_prose_and_numbered_modifiers_cannot_silently_change_meaning() {
    assert!(c::mask_candidate("sum-3 rectangles", "元素和为 3 的矩形").is_ok());
    assert!(c::mask_candidate("sum-3 rectangles", "元素和为 -3 的矩形").is_err());
    assert!(
        c::mask_candidate(
            "For a hypothetical span-39 coloring",
            "假设存在一种跨度为 39 的染色"
        )
        .is_ok()
    );
    assert!(
        c::mask_candidate(
            "For a hypothetical span-39 coloring",
            "假设存在一种跨度为 -39 的染色"
        )
        .is_err()
    );
    assert!(c::mask_candidate("A value of -39", "值为 39").is_err());
    assert!(
        c::mask_candidate(
            r"$\min_{i,j\text{ distinct}} f(i,j)$",
            r"$\min_{i,j\text{ distinct}} f(i,j)$"
        )
        .is_err()
    );
    let (masked, literals) = c::protect("For $n>1$ the inequality holds.").unwrap();
    assert!(c::restore(&(masked + " 123"), &literals).is_err());
}

#[test]
fn typed_segments_never_execute_model_supplied_html() {
    let nodes = c::segments(r"中文 <img src=x onerror=bad()> 与 $n>5040$ 和 `code`。");
    assert!(
        nodes
            .as_array()
            .unwrap()
            .iter()
            .all(|n| matches!(n["kind"].as_str(), Some("text" | "math" | "code")))
    );
    assert!(
        nodes
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "math" && n["text"] == "n>5040")
    );
    assert!(
        nodes
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "code" && n["text"] == "code")
    );
}

#[test]
fn model_transport_is_fresh_fixed_and_bounded_and_checks_real_receipts() {
    let payload = p::ModelClient::payload(
        json!([{"role":"system","content":"Review"},{"role":"user","content":"Quoted text"}]),
        true,
    );
    assert_eq!(payload["model"], MODEL);
    assert_eq!(payload["max_tokens"], 8192);
    for key in ["tools", "previous_response_id", "conversation"] {
        assert!(payload.get(key).is_none());
    }
    let good=json!({"model":MODEL,"choices":[{"message":{"content":"{\"passed\":true,\"issues\":[]}"},"finish_reason":"stop"}]}).to_string();
    let (value, receipt) = p::decode_response(good.as_bytes()).unwrap();
    assert_eq!(value["passed"], true);
    assert_eq!(receipt["model"], MODEL);
    for bad in [
        good.replace(MODEL, "other-model"),
        good.replace("stop", "length"),
        "{\"error\":{\"message\":\"refused\"}}".into(),
        "data: {broken\n".into(),
    ] {
        assert!(p::decode_response(bad.as_bytes()).is_err());
    }
    let sse = format!(
        "data: {{\"model\":\"{MODEL}\",\"choices\":[{{\"delta\":{{\"content\":\"{{}}\"}}}}]}}\n\ndata: [DONE]\n"
    );
    assert_eq!(p::decode_response(sse.as_bytes()).unwrap().0, json!({}));
}

#[test]
fn publication_compare_and_swap_does_not_clobber_concurrent_writer() {
    let cache = c::empty_cache();
    let sha = p::blob_sha(&cache).unwrap();
    let body = p::publication_body(&cache, &cache, &sha).unwrap();
    assert_eq!(body["sha"], sha);
    assert!(p::publication_body(&cache, &cache, "concurrent-writer-sha").is_err());
}
