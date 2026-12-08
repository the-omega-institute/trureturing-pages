//! Append one verified snapshot transition without replaying historical events.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn items<'a>(
    snapshot: &'a Value,
    pointer: &str,
    key: &str,
) -> Result<BTreeMap<String, &'a Value>, String> {
    if snapshot["schema_version"] != "pages-library-snapshot.v1" {
        return Err("invalid timeline snapshot schema".into());
    }
    let mut out = BTreeMap::new();
    for row in snapshot
        .pointer(pointer)
        .and_then(Value::as_array)
        .ok_or("missing timeline snapshot items")?
    {
        let id = row[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("invalid timeline item identity")?;
        if out.insert(id.into(), row).is_some() {
            return Err("duplicate timeline item identity".into());
        }
    }
    Ok(out)
}
fn present(value: Option<&&Value>) -> bool {
    value.is_some()
}
fn get<'a>(value: Option<&&'a Value>, field: &str) -> &'a Value {
    value.map(|v| &v[field]).unwrap_or(&Value::Null)
}
fn push(timeline: &mut Value, kind: &str, key: &str, event: Value) -> Result<(), String> {
    let entries = timeline[kind]
        .as_object_mut()
        .ok_or("invalid timeline collection")?;
    entries
        .entry(key.to_owned())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("invalid timeline event list")?
        .push(event);
    Ok(())
}
pub fn append(input: &Value) -> Result<Value, String> {
    let index = input["observation"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("append requires a prior observation")?;
    let mut timeline = input["timeline"].clone();
    if timeline["schema_version"] != "pages-content-timeline.v1" {
        return Err("invalid prior timeline schema".into());
    }
    for kind in ["nodes", "problems"] {
        for events in timeline[kind]
            .as_object()
            .ok_or("missing prior timeline collection")?
            .values()
        {
            let mut previous = None;
            for event in events.as_array().ok_or("invalid prior timeline events")? {
                let n = event["observation"]
                    .as_u64()
                    .ok_or("invalid timeline observation")?;
                if n >= index || previous.is_some_and(|p| p >= n) {
                    return Err(
                        "prior timeline observation is out of order or outside the bound".into(),
                    );
                }
                previous = Some(n);
            }
        }
    }
    let before_nodes = items(&input["before"], "/graph/nodes", "id")?;
    let after_nodes = items(&input["after"], "/graph/nodes", "id")?;
    for id in before_nodes
        .keys()
        .chain(after_nodes.keys())
        .collect::<BTreeSet<_>>()
    {
        let before = before_nodes.get(id);
        let after = after_nodes.get(id);
        if !present(before)
            || !present(after)
            || get(before, "content_digest") != get(after, "content_digest")
        {
            let node = after.or(before).unwrap();
            let title = node["human_title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| node["title"].as_str().filter(|s| !s.is_empty()))
                .unwrap_or(id);
            let event = if !present(before) {
                "Appeared"
            } else if !present(after) {
                "Absent"
            } else {
                "Content changed"
            };
            push(
                &mut timeline,
                "nodes",
                id,
                json!({"observation":index,"event":event,"title":title,
                "present":present(after),"source_changed":present(before)&&present(after)&&get(before,"source_blob")!=get(after,"source_blob")}),
            )?;
        }
    }
    let before_problems = items(&input["before"], "/problems", "slug")?;
    let after_problems = items(&input["after"], "/problems", "slug")?;
    for id in before_problems
        .keys()
        .chain(after_problems.keys())
        .collect::<BTreeSet<_>>()
    {
        let before = before_problems.get(id);
        let after = after_problems.get(id);
        let problem = after.or(before).unwrap();
        let mut changed = vec![];
        for anchor in problem["motivation_gids"]
            .as_array()
            .ok_or("missing problem anchors")?
        {
            let key = anchor.as_str().ok_or("invalid problem anchor")?;
            if get(before_nodes.get(key), "content_digest")
                != get(after_nodes.get(key), "content_digest")
            {
                changed.push(anchor.clone());
            }
        }
        let dossier_changed = present(before)
            && present(after)
            && get(before, "source_digest") != get(after, "source_digest");
        let resolution_changed = present(before)
            && present(after)
            && get(before, "resolution") != get(after, "resolution");
        if !present(before)
            || !present(after)
            || !changed.is_empty()
            || dossier_changed
            || resolution_changed
        {
            let event = if !present(before) {
                "Added"
            } else if !present(after) {
                "Absent"
            } else if resolution_changed {
                "Resolution changed"
            } else if dossier_changed {
                "Dossier changed"
            } else {
                "Anchors changed"
            };
            let review = if let Some(kind) = get(after, "resolution")["kind"].as_str() {
                format!("Source-recorded {kind}")
            } else if present(after) && (!changed.is_empty() || resolution_changed) {
                "Reassessment needed".into()
            } else {
                "Proposed route".into()
            };
            push(
                &mut timeline,
                "problems",
                id,
                json!({"observation":index,"event":event,"present":present(after),"changed_anchors":changed,"review":review}),
            )?;
        }
    }
    Ok(timeline)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_new_transition_adds_events_and_analysis_changes_are_ignored() {
        let before = json!({"schema_version":"pages-library-snapshot.v1","graph":{"nodes":[{"id":"a","content_digest":"old","source_blob":"one","title":"A"}]},"problems":[{"slug":"p","motivation_gids":["a"],"source_digest":"same"}]});
        let mut after = before.clone();
        after["graph"]["nodes"][0]["content_digest"] = "new".into();
        let baseline = json!({"schema_version":"pages-content-timeline.v1","nodes":{"a":[{"observation":0,"event":"Baseline"}]},"problems":{"p":[{"observation":0,"event":"Baseline"}]}});
        let input = json!({"timeline":baseline,"before":before,"after":after,"observation":4});
        let result = append(&input).unwrap();
        assert_eq!(result["nodes"]["a"][0], baseline["nodes"]["a"][0]);
        assert_eq!(result["nodes"]["a"][1]["observation"], 4);
        assert_eq!(result["problems"]["p"][1]["review"], "Reassessment needed");
        let mut unchanged = input.clone();
        unchanged["after"] = unchanged["before"].clone();
        unchanged["after"]["graph"]["nodes"][0]["depth"] = 12.into();
        assert_eq!(append(&unchanged).unwrap(), baseline);
        let mut wrong = input.clone();
        wrong["timeline"]["nodes"]["a"][0]["observation"] = 4.into();
        assert!(append(&wrong).is_err());
    }
}
