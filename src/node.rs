//! N-API bindings. Structured inputs and outputs cross the boundary as JSON text: V8's JSON and serde
//! are both far faster than building objects one N-API call per field. index.js wraps these
//! `*Json` functions into the object API the server uses.

// Every item here is reached from JavaScript through the #[napi] exports, which rustc cannot see.
#![allow(dead_code)]

use napi::{Error, Result};
use napi_derive::napi;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::extract::{self, Chunk};
use crate::rank::{self, RankInput, TimelineItem};
use crate::reconcile::{self, ChunkRef, EntityCandidate, ExistingClaim, ExistingFact, Extraction, PlanInput, SourceInfo, Thresholds};
use crate::text;

fn input<T: DeserializeOwned>(what: &str, v: String) -> Result<T> {
    serde_json::from_str(&v).map_err(|e| Error::from_reason(format!("flashmemory-engine: invalid {what}: {e}")))
}

fn output<T: Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| Error::from_reason(format!("flashmemory-engine: {e}")))
}

/// The extraction format version; stored extractions of another version are redone.
#[napi(js_name = "extractionVersion")]
pub fn extraction_version() -> u32 {
    extract::EXTRACTION_VERSION
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrepareInput {
    title: String,
    content: String,
    #[serde(default)]
    known_predicates: Vec<String>,
    #[serde(default = "yes")]
    llm: bool,
}
fn yes() -> bool {
    true
}

#[derive(Serialize)]
struct Prepared {
    version: u32,
    chunks: Vec<Chunk>,
    mentions: Vec<extract::Mention>,
    prompts: Vec<extract::Prompt>,
}

/// Chunks the source, runs the lexical pass, and writes the LLM calls (none when `llm` is false).
#[napi(js_name = "prepareJson")]
pub fn prepare(v: String) -> Result<String> {
    let i: PrepareInput = input("prepare input", v)?;
    let chunks = extract::chunks_of(&i.content);
    let mentions = extract::lexical_mentions(&i.title, &chunks);
    let prompts = if i.llm { extract::prompts(&i.title, &i.content, &i.known_predicates) } else { vec![] };
    output(&Prepared { version: extract::EXTRACTION_VERSION, chunks, mentions, prompts })
}

#[derive(Deserialize)]
struct ParseInput {
    replies: Vec<String>,
    chunks: Vec<Chunk>,
}

/// Validates the model's replies (one per prompt) against the source: `{ entities, claims }`.
#[napi(js_name = "parseJson")]
pub fn parse(v: String) -> Result<String> {
    let i: ParseInput = input("parse input", v)?;
    output(&extract::parse_replies(&i.replies, &i.chunks))
}

#[napi(js_name = "lookupNamesJson")]
pub fn lookup_names(extraction: String) -> Result<Vec<String>> {
    let ex: Extraction = input("extraction", extraction)?;
    Ok(reconcile::lookup_names(&ex))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveInput {
    extraction: Extraction,
    candidates: Vec<EntityCandidate>,
    thresholds: Option<Thresholds>,
}

#[napi(js_name = "resolveEntitiesJson")]
pub fn resolve_entities(v: String) -> Result<String> {
    let i: ResolveInput = input("resolve input", v)?;
    let th = i.thresholds.unwrap_or_else(Thresholds::from_env);
    output(&reconcile::resolve_entities(&i.extraction, &i.candidates, &th).entities())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanArgs {
    source: SourceInfo,
    chunks: Vec<ChunkRef>,
    extraction: Extraction,
    candidates: Vec<EntityCandidate>,
    facts: Vec<ExistingFact>,
    #[serde(default)]
    revised_claims: Vec<ExistingClaim>,
    thresholds: Option<Thresholds>,
}

/// Plans the graph writes for one source.
#[napi(js_name = "planJson")]
pub fn plan(v: String) -> Result<String> {
    let a: PlanArgs = input("plan input", v)?;
    output(&reconcile::plan(PlanInput {
        source: &a.source,
        chunks: &a.chunks,
        extraction: &a.extraction,
        candidates: &a.candidates,
        facts: &a.facts,
        revised_claims: &a.revised_claims,
        thresholds: a.thresholds.unwrap_or_else(Thresholds::from_env),
    }))
}

#[napi(js_name = "chunkId")]
pub fn chunk_id(source_id: String, idx: i64) -> String {
    reconcile::chunk_id_of(&source_id, idx)
}

#[napi(js_name = "stableId")]
pub fn stable_id(prefix: String, parts: Vec<String>) -> String {
    text::stable_id(&prefix, &parts.iter().map(String::as_str).collect::<Vec<_>>())
}

#[napi(js_name = "normalizeName")]
pub fn normalize_name(s: String) -> String {
    text::normalize_name(&s)
}

#[napi]
pub fn terms(s: String) -> Vec<String> {
    text::terms(&s)
}

#[napi]
pub fn jaccard(a: Vec<String>, b: Vec<String>) -> f64 {
    text::jaccard(&a, &b)
}

#[napi(js_name = "fulltextQuery")]
pub fn fulltext_query(s: String, max: Option<u32>) -> Option<String> {
    text::fulltext_query(&s, max.unwrap_or(12) as usize)
}

#[napi(js_name = "queryNamesJson")]
pub fn query_names(text: String) -> Result<String> {
    output(&rank::query_names(&text))
}

/// R and its parts, for each input.
#[napi(js_name = "rankJson")]
pub fn rank(v: String) -> Result<String> {
    let xs: Vec<RankInput> = input("rank input", v)?;
    output(&xs.iter().map(rank::rank).collect::<Vec<_>>())
}

/// Indices of `claims`, oldest value first.
#[napi(js_name = "timelineOrderJson")]
pub fn timeline_order(v: String) -> Result<Vec<u32>> {
    let items: Vec<TimelineItem> = input("timeline", v)?;
    Ok(rank::timeline_order(&items).into_iter().map(|i| i as u32).collect())
}
