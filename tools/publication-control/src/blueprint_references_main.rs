//! Resolve declared Blueprint describe anchors for the document projection.
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
struct Describe {
    repo_path: String,
    describe_id: String,
}

#[derive(Deserialize)]
struct Request {
    references: Vec<String>,
    describe_nodes: Vec<Describe>,
}

fn resolve(request: &Request) -> Result<BTreeMap<&str, &str>, String> {
    let declared: HashSet<_> = request
        .describe_nodes
        .iter()
        .map(|node| (node.repo_path.as_str(), node.describe_id.as_str()))
        .collect();
    let mut result = BTreeMap::new();
    for target in &request.references {
        let Some((path, id)) = target.split_once("#describe/") else {
            return Err("unrecognized blueprint reference".into());
        };
        if id.is_empty()
            || id.contains('#')
            || path.contains('#')
            || !declared.contains(&(path, id))
        {
            return Err(format!("undeclared blueprint describe target {target}"));
        }
        result.insert(target.as_str(), path);
    }
    Ok(result)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let request: Request = serde_json::from_reader(std::io::stdin().lock())?;
    serde_json::to_writer(std::io::stdout().lock(), &resolve(&request)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_document_and_describe_id_pair_resolves() {
        let mut request = Request {
            references: vec!["A.md#describe/proof".into()],
            describe_nodes: vec![Describe {
                repo_path: "A.md".into(),
                describe_id: "proof".into(),
            }],
        };
        assert_eq!(resolve(&request).unwrap()["A.md#describe/proof"], "A.md");
        for bad in [
            "B.md#describe/proof",
            "A.md#proof",
            "A.md#describe/",
            "A.md#describe/missing",
        ] {
            request.references[0] = bad.into();
            assert!(resolve(&request).is_err());
        }
    }
}
