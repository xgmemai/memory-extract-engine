//! The memory extractor. Turns one source (a memory version or a document) into structured
//! knowledge proposals: entities, claims about them, and the evidence for each claim. Two passes:
//!
//!   1. lexical (always, deterministic, free): identifiers such as file paths, config keys and code
//!      names become FILE/CONFIG/CODE entities the chunks MENTION, so an exact identifier query
//!      finds its sources without vector search.
//!   2. LLM: the engine writes the prompts; the server makes the calls (it owns the API key and the
//!      rate budget) and hands the replies back to `parse_replies`.
//!
//! The model's output is untrusted input: it is schema-checked, size-capped, claims must name a
//! subject the model also listed, and an evidence quote that is not actually in the source is
//! dropped and the claim's confidence lowered. The extractor only PROPOSES; reconcile decides what
//! changes in the graph.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::js::{self, len16, slice16, OrderedSet};
use crate::text::{chunk, normalize_name, normalize_predicate};

/// Bump when extraction output changes: stored extractions of another version are redone.
pub const EXTRACTION_VERSION: u32 = 3;

/// Entity types offered to the model: generic, for any kind of team (sales, marketing, HR, engineering...).
/// FILE, CONFIG and CODE are also what the lexical pass finds.
pub const ENTITY_TYPES: [&str; 15] = [
    "PERSON",
    "ORGANIZATION",
    "TEAM",
    "PROJECT",
    "PRODUCT",
    "SERVICE",
    "TOOL",
    "DOCUMENT",
    "PLACE",
    "EVENT",
    "CONCEPT",
    "FILE",
    "CONFIG",
    "CODE",
    "OTHER",
];
/// Types of extraction version 1, still accepted so stored extractions and older graphs keep theirs.
const LEGACY_ENTITY_TYPES: [&str; 2] = ["COMPONENT", "TECHNOLOGY"];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Chunk {
    pub idx: i64,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ExtractedEntity {
    pub name: String,
    #[serde(rename = "type")]
    pub entity_type: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedClaim {
    /// An entity name from `entities`.
    pub subject: String,
    /// snake_case.
    pub predicate: String,
    pub object: String,
    /// The object names an entity in `entities` (creates a RELATED_TO edge).
    pub object_is_entity: bool,
    /// Environment/context the claim holds in ("production"); None = general.
    pub scope: Option<String>,
    /// "one": a new value replaces the old; "many": values accumulate.
    pub cardinality: String,
    /// ISO time the claim became true in the world, when stated.
    pub valid_from: Option<String>,
    /// The source says this replaced an earlier value ("moved to", "now uses").
    pub change: bool,
    /// "planned" (intended, not true yet) or "past" (held at an earlier stage); None = true now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub confidence: f64,
    pub importance: f64,
    /// Exact quote from the source, verified.
    pub evidence: Option<String>,
    /// Index of the chunk holding the evidence.
    pub chunk: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Mention {
    pub name: String,
    #[serde(rename = "type")]
    pub entity_type: String,
    pub chunks: Vec<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Knowledge {
    pub entities: Vec<ExtractedEntity>,
    pub claims: Vec<ExtractedClaim>,
}

/// Indexed chunks of a text, split like the server's embeddings are.
pub fn chunks_of(text: &str) -> Vec<Chunk> {
    chunk(text).into_iter().enumerate().map(|(i, text)| Chunk { idx: i as i64, text }).collect()
}

// ---------- pass 1: lexical ----------

/// One identifier pattern: `core` must not follow a `behind` character nor precede a word character
/// (JavaScript's ASCII `\b`). The trailing check is a consumed `(?:[^\w]|\z)`, which accepts and
/// prefers exactly what the lookahead does; the leading one is checked per match, so the linear-time
/// `regex` engine gives the matches a backtracking engine with lookarounds would.
struct Lexical {
    entity_type: &'static str,
    re: Regex,
    behind: fn(char) -> bool,
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
fn path_char(c: char) -> bool {
    word(c) || c == '/' || c == '.' || c == '-'
}

static LEXICAL: LazyLock<Vec<Lexical>> = LazyLock::new(|| {
    let w = "A-Za-z0-9_";
    let exts = "ts|tsx|js|mjs|cjs|jsx|py|go|rs|java|kt|rb|php|cs|cpp|c|h|sql|sh|json|ya?ml|toml|md|conf|env|lock";
    let p = |entity_type, core: String, behind| Lexical {
        entity_type,
        re: Regex::new(&format!("{core}(?:[^{w}]|\\z)")).expect("lexical regex"),
        behind,
    };
    vec![
        // paths with a directory and an extension: src/knowledge/extract.ts, ./deploy/nginx.conf
        p("FILE", format!(r"(?:\.{{0,2}}/)?(?:[{w}@.\-]+/)+[{w}.\-]+\.[A-Za-z]{{1,10}}"), path_char),
        // bare file names with a code/config extension: memories.ts, docker-compose.yml
        p("FILE", format!(r"[{w}\-]+\.(?:{exts})"), path_char),
        // CONSTANT_CASE config keys and env vars: FLASHMEMORY_MIN_SIMILARITY, DATABASE_URL
        p("CONFIG", "[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+".into(), word),
        // snake_case identifiers (two parts or more): memory_chunks, xg_spaces
        p("CODE", "[a-z][a-z0-9]*(?:_[a-z0-9]+)+".into(), word),
        // camelCase / PascalCase with at least one hump: embedMemory, NodeStreamableHTTPServerTransport
        p("CODE", "(?:[a-z]+[A-Z]|[A-Z][a-z]+[A-Z])[A-Za-z0-9]*".into(), word),
    ]
});

/// Matches of one pattern, as `String.prototype.matchAll` with the lookarounds would find them.
/// Every core ends in a word character, so a non-word last character is the consumed boundary; and
/// no match can start at that boundary (it follows a word character, which every `behind` rejects).
fn matches<'t>(l: &Lexical, text: &'t str) -> Vec<&'t str> {
    let mut out = Vec::new();
    let mut at = 0;
    while at <= text.len() {
        let Some(m) = l.re.find_at(text, at) else { break };
        if text[..m.start()].chars().next_back().is_some_and(l.behind) {
            at = m.start() + text[m.start()..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let s = m.as_str();
        let core = match s.chars().next_back() {
            Some(c) if !word(c) => &s[..s.len() - c.len_utf8()],
            _ => s,
        };
        out.push(core);
        at = m.end().max(m.start() + 1);
    }
    out
}

static BACKTICK: LazyLock<Regex> = LazyLock::new(|| Regex::new("`([^`\n]{2,80})`").unwrap());
static FILE_LIKE: LazyLock<Regex> = LazyLock::new(|| Regex::new("[/.][A-Za-z0-9_]+$").unwrap());
const MAX_MENTIONS: usize = 60;

/// Identifiers in the source, with the chunks they occur in. Deterministic.
pub fn lexical_mentions(title: &str, chunks: &[Chunk]) -> Vec<Mention> {
    let mut found: IndexMap<String, Mention> = IndexMap::new();
    let add = |found: &mut IndexMap<String, Mention>, raw: &str, entity_type: &str, idx: i64| {
        let t = js::trim(raw);
        let name = t.strip_prefix("./").unwrap_or(t).trim_end_matches(['.', ',', ';', ':']);
        let n = len16(name);
        if !(3..=120).contains(&n) || name.starts_with(|c: char| c.is_ascii_digit()) {
            return;
        }
        let m = found.entry(name.to_lowercase()).or_insert_with(|| Mention {
            name: name.to_string(),
            entity_type: entity_type.to_string(),
            chunks: vec![],
        });
        if !m.chunks.contains(&idx) {
            m.chunks.push(idx);
        }
    };
    let scan = |found: &mut IndexMap<String, Mention>, text: &str, idx: i64| {
        for l in LEXICAL.iter() {
            for m in matches(l, text) {
                add(found, m, l.entity_type, idx);
            }
        }
        for c in BACKTICK.captures_iter(text) {
            let code = js::trim(&c[1]);
            // a single token in backticks is an identifier; prose in backticks is not
            if !code.contains(js::is_ws) && !found.contains_key(&code.to_lowercase()) {
                add(found, code, if FILE_LIKE.is_match(code) { "FILE" } else { "CODE" }, idx);
            }
        }
    };
    for c in chunks {
        scan(&mut found, &c.text, c.idx);
    }
    scan(&mut found, title, 0);
    found.into_values().take(MAX_MENTIONS).collect()
}

// ---------- pass 2: LLM ----------

// The prompt ships XOR-encoded (build.rs) so it is not readable with `strings`: obfuscation, not secrecy.
static PROMPT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/prompt.bin"));
include!(concat!(env!("OUT_DIR"), "/prompt_key.rs"));

fn knowledge_prompt() -> String {
    let mut x = PROMPT_KEY;
    let bytes: Vec<u8> = PROMPT
        .iter()
        .map(|b| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            b ^ (x as u8)
        })
        .collect();
    String::from_utf8(bytes).expect("prompt").replace("{types}", &ENTITY_TYPES.join(", "))
}

const MAX_ENTITIES: usize = 40;
const MAX_CLAIMS: usize = 60;
/// Per LLM call; longer documents go in several windows.
const WINDOW_CHARS: usize = 30_000;
const MAX_WINDOWS: usize = 8;
const UNVERIFIED_EVIDENCE_PENALTY: f64 = 0.8;
const MAX_KNOWN_PREDICATES: usize = 60;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Prompt {
    pub system: String,
    pub user: String,
}

/// Source windows for the LLM: up to WINDOW_CHARS of content each, at most MAX_WINDOWS.
fn windows(content: &str) -> Vec<String> {
    let n = len16(content);
    let out: Vec<String> = (0..n).step_by(WINDOW_CHARS).take(MAX_WINDOWS).map(|i| slice16(content, i, i + WINDOW_CHARS)).collect();
    if out.is_empty() {
        vec![String::new()]
    } else {
        out
    }
}

static PREDICATE: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-z0-9_]{1,80}$").unwrap());

/// The LLM calls for one source: one per window. `known_predicates` are the predicates the space
/// already uses: the model reuses them, so the same statement lands on the same fact.
pub fn prompts(title: &str, content: &str, known_predicates: &[String]) -> Vec<Prompt> {
    let known: Vec<&str> =
        known_predicates.iter().map(String::as_str).filter(|p| PREDICATE.is_match(p)).take(MAX_KNOWN_PREDICATES).collect();
    let mut system = knowledge_prompt();
    if !known.is_empty() {
        system.push_str(&format!("\n\nPredicates already used in this knowledge base (reuse one when it fits): {}", known.join(", ")));
    }
    windows(content)
        .into_iter()
        .map(|w| Prompt {
            system: system.clone(),
            user: format!("<source>\n<title>{title}</title>\n<content>\n{w}\n</content>\n</source>"),
        })
        .collect()
}

/// The JSON object or array in a model reply (models wrap it in prose or code fences).
pub fn parse_json(reply: &str) -> Option<Value> {
    let start = reply.find(['[', '{'])?;
    let end = reply.rfind(['}', ']'])?;
    if end < start {
        return None;
    }
    serde_json::from_str(&reply[start..=end]).ok()
}

/// A required string: trimmed, 1..=max UTF-16 units.
fn req_str(v: Option<&Value>, max: usize) -> Option<String> {
    let s = js::trim(v?.as_str()?);
    (1..=max).contains(&len16(s)).then(|| s.to_string())
}

/// An optional string: trimmed and at most `max`; anything else is None.
fn opt_str(v: Option<&Value>, max: usize) -> Option<String> {
    let s = js::trim(v?.as_str()?);
    (len16(s) <= max).then(|| s.to_string())
}

/// Models write true, "true" or "yes".
fn flag(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => {
            let t = js::trim(s).to_ascii_lowercase();
            t == "true" || t == "yes"
        }
        _ => false,
    }
}

/// A number coerced like `Number(v)`, within [min, max]; missing or invalid is the default.
fn num(v: Option<&Value>, min: f64, max: f64, default: f64) -> f64 {
    match v {
        None => default,
        Some(v) => {
            let n = js::to_number(v);
            if n.is_nan() || n < min || n > max {
                default
            } else {
                n
            }
        }
    }
}

fn entity_of(x: &Value) -> Option<ExtractedEntity> {
    let o = x.as_object()?;
    let name = req_str(o.get("name"), 120)?;
    let entity_type = o
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_uppercase)
        .filter(|t| ENTITY_TYPES.contains(&t.as_str()) || LEGACY_ENTITY_TYPES.contains(&t.as_str()))
        .unwrap_or_else(|| "OTHER".into());
    let aliases = match o.get("aliases") {
        Some(Value::Array(a)) if a.len() <= 10 => a.iter().map(|v| req_str(Some(v), 120)).collect::<Option<Vec<_>>>().unwrap_or_default(),
        _ => vec![],
    };
    Some(ExtractedEntity { name, entity_type, aliases })
}

struct RawClaim {
    subject: String,
    predicate: String,
    object: String,
    object_is_entity: bool,
    scope: Option<String>,
    cardinality: String,
    valid_from: Option<String>,
    change: bool,
    state: Option<String>,
    confidence: f64,
    importance: f64,
    evidence: Option<String>,
}

/// Models also write "proposed", "future", "former"...; anything unknown counts as current.
fn state_of(v: Option<&Value>) -> Option<String> {
    let s = opt_str(v, 20)?.to_ascii_lowercase();
    match s.as_str() {
        "planned" | "proposed" | "future" | "upcoming" => Some("planned".into()),
        "past" | "former" | "previous" | "historical" => Some("past".into()),
        _ => None,
    }
}

fn claim_of(x: &Value) -> Option<RawClaim> {
    let o: &Map<String, Value> = x.as_object()?;
    Some(RawClaim {
        subject: req_str(o.get("subject"), 120)?,
        predicate: req_str(o.get("predicate"), 80)?,
        object: req_str(o.get("object"), 500)?,
        object_is_entity: flag(o.get("object_is_entity")),
        scope: opt_str(o.get("scope"), 60),
        cardinality: match o.get("cardinality").and_then(Value::as_str) {
            Some("many") => "many".into(),
            _ => "one".into(),
        },
        valid_from: opt_str(o.get("valid_from"), 40),
        change: flag(o.get("change")),
        state: state_of(o.get("state")),
        confidence: num(o.get("confidence"), 0.0, 1.0, 0.5),
        importance: num(o.get("importance"), 1.0, 10.0, 5.0),
        evidence: opt_str(o.get("evidence"), 600),
    })
}

/// ISO time, or None for anything unparseable or outside 1900..=2200.
fn iso_date(s: Option<&str>) -> Option<String> {
    let ms = js::parse_date(s.filter(|s| !s.is_empty())?)?;
    let iso = js::iso_string(ms);
    let year: i64 = iso.get(..4)?.parse().ok()?;
    (iso.len() == 24 && (1900..=2200).contains(&year)).then_some(iso)
}

fn squash(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for c in s.chars() {
        if js::is_ws(c) {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out.to_lowercase()
}

/// The chunk containing the quote (whitespace and case insensitive), or None when it is not in the source.
pub fn locate_evidence(quote: &str, chunks: &[Chunk]) -> Option<i64> {
    let q = squash(quote);
    let q = js::trim(&q);
    if len16(q) < 3 {
        return None;
    }
    chunks.iter().find(|c| squash(&c.text).contains(q)).map(|c| c.idx)
}

/// Validates one model reply against the source.
pub fn parse_knowledge(reply: &str, chunks: &[Chunk]) -> Knowledge {
    let Some(Value::Object(data)) = parse_json(reply) else {
        return Knowledge::default();
    };
    let mut entities: IndexMap<String, ExtractedEntity> = IndexMap::new();
    for x in data.get("entities").and_then(Value::as_array).into_iter().flatten() {
        let Some(e) = entity_of(x) else { continue };
        if entities.len() >= MAX_ENTITIES {
            continue;
        }
        let key = normalize_name(&e.name);
        if key.is_empty() {
            continue;
        }
        let prev = entities.get(&key);
        let mut aliases = OrderedSet::default();
        for a in prev.map(|p| p.aliases.as_slice()).unwrap_or_default().iter().chain(&e.aliases) {
            if normalize_name(a) != key {
                aliases.insert(a.clone());
            }
        }
        let merged = ExtractedEntity {
            name: prev.map_or(e.name.clone(), |p| p.name.clone()),
            entity_type: prev.map_or(e.entity_type.clone(), |p| p.entity_type.clone()),
            aliases: aliases.into_vec(),
        };
        entities.insert(key, merged);
    }
    let mut claims = Vec::new();
    for x in data.get("claims").and_then(Value::as_array).into_iter().flatten() {
        if claims.len() >= MAX_CLAIMS {
            break;
        }
        let Some(c) = claim_of(x) else { continue };
        // a claim about nothing the model named is dropped
        let Some(subject) = entities.get(&normalize_name(&c.subject)) else { continue };
        let object_entity = if c.object_is_entity { entities.get(&normalize_name(&c.object)) } else { None };
        let mut confidence = c.confidence;
        let mut evidence = c.evidence.filter(|e| !e.is_empty());
        let at = evidence.as_deref().and_then(|e| locate_evidence(e, chunks));
        if evidence.is_some() && at.is_none() {
            evidence = None; // the model paraphrased or invented the quote
            confidence *= UNVERIFIED_EVIDENCE_PENALTY;
        }
        claims.push(ExtractedClaim {
            subject: subject.name.clone(),
            predicate: normalize_predicate(&c.predicate),
            object: object_entity.map_or(c.object.clone(), |e| e.name.clone()),
            object_is_entity: object_entity.is_some(),
            scope: c.scope.filter(|s| !s.is_empty()).map(|s| normalize_name(&s)).filter(|s| !s.is_empty()),
            cardinality: c.cardinality,
            valid_from: iso_date(c.valid_from.as_deref()),
            change: c.change,
            state: c.state,
            confidence: js::round(confidence * 1000.0) / 1000.0,
            importance: js::round(c.importance),
            evidence,
            chunk: at.unwrap_or(0),
        });
    }
    Knowledge { entities: entities.into_values().collect(), claims }
}

/// Validates every window's reply and merges them into one result.
pub fn parse_replies(replies: &[String], chunks: &[Chunk]) -> Knowledge {
    let parts: Vec<Knowledge> = replies.iter().map(|r| parse_knowledge(r, chunks)).collect();
    let mut entities: IndexMap<String, ExtractedEntity> = IndexMap::new();
    for e in parts.iter().flat_map(|p| &p.entities) {
        let key = normalize_name(&e.name);
        match entities.get_mut(&key) {
            Some(prev) => {
                let mut aliases = OrderedSet::default();
                for a in prev.aliases.iter().chain(&e.aliases) {
                    aliases.insert(a.clone());
                }
                prev.aliases = aliases.into_vec();
            }
            None => {
                entities.insert(key, e.clone());
            }
        }
    }
    Knowledge {
        entities: entities.into_values().take(MAX_ENTITIES * 2).collect(),
        claims: parts.into_iter().flat_map(|p| p.claims).take(MAX_CLAIMS * 2).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_identifiers() {
        let content = "The floor is FLASHMEMORY_MIN_SIMILARITY in src/memories.ts; see `embedMemory` and memory_chunks. Not a password_hash_value\u{2026} nor `two words`.";
        let m = lexical_mentions("Search floor", &chunks_of(content));
        let ty = |n: &str| m.iter().find(|x| x.name == n).map(|x| x.entity_type.as_str());
        assert_eq!(ty("FLASHMEMORY_MIN_SIMILARITY"), Some("CONFIG"));
        assert_eq!(ty("src/memories.ts"), Some("FILE"));
        assert_eq!(ty("embedMemory"), Some("CODE"));
        assert_eq!(ty("memory_chunks"), Some("CODE"));
        assert_eq!(ty("two words"), None);
    }

    #[test]
    fn prompts_per_window() {
        let p = prompts("T", &"x".repeat(65_000), &["uses_database".into(), "Bad Predicate".into()]);
        assert_eq!(p.len(), 3);
        assert!(p[0].system.ends_with("(reuse one when it fits): uses_database"));
        assert!(p[2].user.starts_with("<source>\n<title>T</title>"));
        assert_eq!(prompts("T", "", &[]).len(), 1);
    }
}
