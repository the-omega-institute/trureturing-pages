//! Source identity, notation protection, review admission and typed display text.
use crate::{POLICY, hash};
use anyhow::{Context, Result, ensure};
use fancy_regex::Regex as Fancy;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

pub const FIELDS: [&str; 8] = [
    "headline",
    "formal_title",
    "question",
    "finding",
    "context",
    "impact",
    "idea",
    "boundary",
];
static LITERAL: LazyLock<Fancy> = LazyLock::new(|| {
    Fancy::new(r"```[\s\S]*?```|`[^`\n]+`|\$\$[\s\S]*?\$\$|(?<!\\)\$[^$]+\$|\\\([\s\S]*?\\\)|\\\[[\s\S]*?\\\]|https?://[^\s)]+|\b[A-Za-z][A-Za-z0-9_]*\d[A-Za-z0-9_]*\b|[α-ωΑ-ΩµΞτχ]+(?:_?\d+)?|[-−+]?\d+(?:[.,]\d+)*|(?:<=|>=|!=|[<>=∀∃≤≥≠⇒⇔↔∑∏∞√∈∉⊆⊂])").unwrap()
});
static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"__LITERAL_[a-f0-9]{12}_\d+__").unwrap());
static MATH_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\text\{([^{}]*)\}").unwrap());
static PROSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:for|if|and|or|is|are|even|odd|distinct|otherwise|such|when|with|where)\b")
        .unwrap()
});
static ONE_LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Za-z]\b").unwrap());
static ANNOTATION: LazyLock<Fancy> = LazyLock::new(|| {
    Fancy::new(
        r"(?i)\[((?:Conjectured|Asked|Posed|Proposed|Suggested|Stated) by [^\[\]`\n]+)\](?=`$)",
    )
    .unwrap()
});
static CODE_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:if|and|or|distinct)\b").unwrap());
static PROGRAM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r":=|=>|\b(?:then|else|return|def|fun|lambda)\b").unwrap());
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d").unwrap());
static CHINESE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\u{3400}-\u{9fff}]").unwrap());
static ENGLISH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Za-z]{2,}(?:\s+[A-Za-z]{2,}){2,}\b").unwrap());
const NUMBERED: &str = "arity base bound by case characteristic class codimension color colour degree depth dimension height index length level mod modulo multiplicity non order period phase rank revision size span spin stage step sum tier token type version weight width";

fn numbered_word(text: &str) -> bool {
    let start = text
        .char_indices()
        .rev()
        .find(|(_, c)| !c.is_ascii_alphabetic())
        .map_or(0, |(i, c)| i + c.len_utf8());
    !text[..start].ends_with('\\')
        && NUMBERED
            .split_whitespace()
            .any(|w| w.eq_ignore_ascii_case(&text[start..]))
}
fn exposed(text: &str, start: usize) -> Result<Vec<(usize, usize)>> {
    let mut out = vec![];
    if text.starts_with('$') || text.starts_with(r"\(") || text.starts_with(r"\[") {
        for c in MATH_TEXT.captures_iter(text) {
            let p = c.get(1).unwrap();
            if PROSE.is_match(p.as_str())
                && p.as_str()
                    .chars()
                    .all(|c| c.is_ascii_alphabetic() || c.is_whitespace() || ".,;:!?-".contains(c))
                && !ONE_LETTER.is_match(p.as_str())
            {
                out.push((start + p.start(), start + p.end()));
            }
        }
    } else if text.starts_with('`') && !text.starts_with("```") {
        for c in ANNOTATION.captures_iter(text) {
            let c = c?;
            let p = c.get(1).unwrap();
            out.push((start + p.start(), start + p.end()));
        }
        if text.chars().any(|c| "$\\∀∃≤≥≠∈∉⊂⊆…".contains(c)) && !PROGRAM.is_match(text)
        {
            for p in CODE_WORD.find_iter(text) {
                let a = start + p.start();
                if !out.iter().any(|(s, e)| *s <= a && a < *e) {
                    out.push((a, start + p.end()));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}
#[derive(Clone, Debug)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub joining: bool,
}
fn spans(text: &str) -> Result<Vec<Span>> {
    let mut out = vec![];
    for m in LITERAL.find_iter(text) {
        let m = m?;
        let mut cursor = m.start();
        for (start, end) in exposed(m.as_str(), m.start())? {
            if cursor < start {
                out.push(Span {
                    start: cursor,
                    end: start,
                    joining: false,
                });
            }
            for inner in LITERAL.find_iter(&text[start..end]) {
                let inner = inner?;
                let a = start + inner.start();
                out.push(Span {
                    start: a,
                    end: start + inner.end(),
                    joining: inner.as_str().starts_with('-') && numbered_word(&text[..a]),
                });
            }
            cursor = end;
        }
        if cursor < m.end() {
            out.push(Span {
                start: cursor,
                end: m.end(),
                joining: m.as_str().starts_with('-') && numbered_word(&text[..m.start()]),
            });
        }
    }
    Ok(out)
}
pub fn protect(text: &str) -> Result<(String, Vec<(String, String)>)> {
    ensure!(
        !PLACEHOLDER.is_match(text),
        "Reserved placeholder in source"
    );
    let prefix = format!("{:x}", Sha256::digest(text.as_bytes()));
    let mut out = String::new();
    let mut cursor = 0;
    let mut literals = vec![];
    for span in spans(text)? {
        let start = span.start + usize::from(span.joining);
        let token = format!("__LITERAL_{}_{}__", &prefix[..12], literals.len());
        out.push_str(&text[cursor..start]);
        out.push_str(&token);
        literals.push((token, text[start..span.end].into()));
        cursor = span.end;
    }
    out.push_str(&text[cursor..]);
    Ok((out, literals))
}
pub fn restore(text: &str, literals: &[(String, String)]) -> Result<String> {
    let tokens: Vec<_> = PLACEHOLDER.find_iter(text).map(|m| m.as_str()).collect();
    ensure!(
        tokens == literals.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
        "Translation changed, reordered or omitted a mathematical literal"
    );
    ensure!(
        !DIGITS.is_match(&PLACEHOLDER.replace_all(text, "")),
        "Translation introduced an unrecorded numeral"
    );
    let mut out = text.to_owned();
    for (token, literal) in literals {
        out = out.replace(token, literal);
    }
    Ok(out)
}
pub fn mask_candidate(original: &str, translated: &str) -> Result<String> {
    let (_, literals) = protect(original)?;
    let spans = spans(original)?;
    let mut masked = String::new();
    let mut cursor = 0;
    let mut boundaries = BTreeMap::new();
    for ((token, literal), span) in literals.iter().zip(spans) {
        let offset = cursor
            + translated[cursor..]
                .find(literal)
                .context("Candidate changed a source literal")?;
        if span.joining {
            let prev = translated[..offset].chars().next_back();
            if matches!(prev, Some('-' | '−')) {
                let prefix = &translated[..offset - prev.unwrap().len_utf8()];
                ensure!(
                    prev == Some('-') && numbered_word(prefix),
                    "A joining hyphen became a negative value"
                );
            }
        }
        masked.push_str(&translated[cursor..offset]);
        masked.push_str(token);
        boundaries.insert(span.start + usize::from(span.joining), offset);
        cursor = offset + literal.len();
        boundaries.insert(span.end, cursor);
    }
    for m in LITERAL.find_iter(original) {
        let m = m?;
        for (start, end) in exposed(m.as_str(), m.start())? {
            let a = *boundaries.get(&start).context("Missing prose boundary")?;
            let b = *boundaries.get(&end).context("Missing prose boundary")?;
            ensure!(
                CHINESE.is_match(&translated[a..b]),
                "English prose retained inside a formula"
            );
        }
    }
    masked.push_str(&translated[cursor..]);
    ensure!(
        restore(&masked, &literals)? == translated,
        "Candidate cannot preserve literals"
    );
    Ok(masked)
}

pub fn segments(text: &str) -> Value {
    use pulldown_cmark::{Event, Options, Parser};
    // Normalize the existing inline delimiters into the Markdown parser's math
    // events. Only typed text, code and math reach display consumers.
    let normalized = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(r"\(", "$")
        .replace(r"\)", "$")
        .replace(r"\[", "$$")
        .replace(r"\]", "$$");
    let parser = Parser::new_ext(&normalized, Options::ENABLE_MATH);
    json!(
        parser
            .filter_map(|e| match e {
                Event::Text(s) => Some(json!({"kind":"text","text":s.as_ref()})),
                Event::Code(s) => Some(json!({"kind":"code","text":s.as_ref()})),
                Event::InlineMath(s) | Event::DisplayMath(s) =>
                    Some(json!({"kind":"math","text":s.as_ref()})),
                _ => None,
            })
            .collect::<Vec<_>>()
    )
}
fn hash_string(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 71
            && s.starts_with("sha256:")
            && s[7..]
                .bytes()
                .all(|b| b.is_ascii_digit() || ('a'..='f').contains(&(b as char)))
    })
}
fn oid(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 40
            && s.bytes()
                .all(|b| b.is_ascii_digit() || ('a'..='f').contains(&(b as char)))
    })
}
pub fn validate_source(source: &Value) -> Result<()> {
    ensure!(
        source["schema_version"] == "research-translation-source.v1"
            && source["policy"] == POLICY
            && oid(&source["source_commit"])
            && hash_string(&source["truth_release_digest"]),
        "Invalid published source identity"
    );
    let rows = source["results"]
        .as_array()
        .context("Missing source rows")?;
    ensure!(
        hash(&source["results"])? == source["source_set_digest"],
        "Source set digest mismatch"
    );
    let mut seen = BTreeSet::new();
    for row in rows {
        let id = row["id"].as_str().context("Missing source ID")?;
        let fields = row["fields"].as_object().context("Missing source fields")?;
        ensure!(
            !id.is_empty()
                && seen.insert(id)
                && matches!(row["kind"].as_str(), Some("proved" | "refuted"))
                && row["source_binding"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                && fields.len() == 8
                && FIELDS.iter().all(|k| fields
                    .get(*k)
                    .is_some_and(|v| v.as_str().is_some_and(|s| s.chars().count() <= 16000))),
            "Invalid source row"
        );
        ensure!(
            hash(
                &json!({"policy":POLICY,"id":id,"kind":row["kind"],"source_binding":row["source_binding"],"fields":fields})
            )? == row["source_digest"],
            "Source item digest mismatch"
        );
    }
    Ok(())
}
pub fn empty_cache() -> Value {
    json!({"schema_version":"research-translations.v1","policy":POLICY,"locale":"zh-CN","entries":{}})
}
pub fn validate_cache(cache: &Value) -> Result<()> {
    ensure!(
        cache["schema_version"] == "research-translations.v1"
            && cache["policy"] == POLICY
            && cache["locale"] == "zh-CN",
        "Invalid cache identity"
    );
    for (key, entry) in cache["entries"]
        .as_object()
        .context("Missing cache entries")?
    {
        let fields = entry["fields"]
            .as_object()
            .context("Missing Chinese fields")?;
        let nodes = entry["segments"]
            .as_object()
            .context("Missing display nodes")?;
        let review = &entry["review"];
        ensure!(
            hash_string(&json!(key))
                && entry["source_digest"] == *key
                && fields.len() == 8
                && nodes.len() == 8
                && FIELDS
                    .iter()
                    .all(|k| fields.get(*k).is_some_and(Value::is_string)
                        && nodes
                            .get(*k)
                            .is_some_and(|v| v.as_array().is_some_and(|rows| rows.iter().all(
                                |r| r.as_object().is_some_and(|r| r.len() == 2)
                                    && matches!(r["kind"].as_str(), Some("text" | "code" | "math"))
                                    && r["text"].is_string()
                            )))),
            "Invalid cache entry"
        );
        ensure!(
            hash(&json!({"fields":fields,"segments":nodes}))? == entry["content_digest"]
                && review["passed"] == true
                && review["issues"] == json!([])
                && review["source_digest"] == *key
                && review["content_digest"] == entry["content_digest"]
                && review["model"].as_str().is_some_and(|s| !s.is_empty())
                && hash_string(&review["response_digest"]),
            "Missing faithful review receipt"
        );
    }
    Ok(())
}
pub fn project_for_deployment(source: &Value, cache: &Value, deployment: &Value) -> Result<Value> {
    validate_source(source)?;
    ensure!(
        deployment["schema"] == "pages-deployment-manifest.v1"
            && source["truth_release_digest"] == deployment["release_digest"]
            && source["source_commit"] == deployment["source_commit"],
        "Translation source does not match the cached deployment"
    );
    admit(source, cache)
}

pub fn admit(source: &Value, cache: &Value) -> Result<Value> {
    validate_source(source)?;
    validate_cache(cache)?;
    let mut out = empty_cache();
    for row in source["results"].as_array().unwrap() {
        let key = row["source_digest"].as_str().unwrap();
        let entry = &cache["entries"][key];
        if entry.is_null() || entry["review"]["source_context"] != "full-source.v1" {
            continue;
        }
        if FIELDS.iter().all(|field| {
            mask_candidate(
                row["fields"][field].as_str().unwrap(),
                entry["fields"][field].as_str().unwrap(),
            )
            .is_ok()
        }) {
            out["entries"][key] = entry.clone();
        }
    }
    Ok(out)
}
pub fn validate_fields(item: &Value, fields: &Value) -> Result<Value> {
    ensure!(
        fields.as_object().is_some_and(|o| o.len() == 8),
        "Missing translation fields"
    );
    let mut masked = json!({});
    for field in FIELDS {
        let original = item["fields"][field]
            .as_str()
            .context("Invalid English field")?;
        let value = fields[field].as_str().context("Invalid translated field")?;
        ensure!(
            original.trim().is_empty() == value.trim().is_empty(),
            "Translation omitted a nonempty field"
        );
        let mask = mask_candidate(original, value).with_context(|| format!("Field {field}"))?;
        let prose = LITERAL.replace_all(original, "");
        ensure!(
            !(prose.len() > 40 && ENGLISH.is_match(&prose)) || CHINESE.is_match(value),
            "Translation retained an English paragraph"
        );
        masked[format!("s{:x}", Sha256::digest(original.as_bytes()))[..17].to_owned()] =
            json!(mask);
    }
    Ok(masked)
}
