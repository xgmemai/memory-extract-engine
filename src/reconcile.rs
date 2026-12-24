//! The reconciliation engine: K(t+1) = Reconcile(K(t), O(t+1)).
//!
//! Pure and deterministic. Given the extractor's proposals for one source and a snapshot of the
//! relevant part of the graph, it returns the exact set of graph writes. It never deletes history:
//! a changed value creates a new claim and marks the old one SUPERSEDED, HISTORICAL or DISPUTED.
//! Ids are content-derived, so planning the same event twice yields the same writes (idempotent).

use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};

use crate::extract::{ExtractedClaim, ExtractedEntity, Mention};
use crate::js;
use crate::text::{jaccard, normalize_name, normalize_value, slug, stable_id, SimCache};

/// Statuses that can still conflict.
const OPEN: [&str; 3] = ["ACTIVE", "DISPUTED", "UNVERIFIED"];
fn is_open(s: &str) -> bool {
    OPEN.contains(&s)
}

/// Some source states both values, so they are parts of a list ("three parts: ..."), not rivals.
fn stated_together(a: &ExistingClaim, b: &ExistingClaim) -> bool {
    a.source_ids.iter().any(|s| b.source_ids.contains(s))
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    pub source_id: String,
    /// When FlashMemory learned it (from the ledger, so rebuilds are identical). ISO.
    pub observed_at: String,
    /// The source this one revises (previous memory version).
    #[serde(default)]
    pub supersedes_id: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct Extraction {
    #[serde(default)]
    pub entities: Vec<ExtractedEntity>,
    #[serde(default)]
    pub claims: Vec<ExtractedClaim>,
    #[serde(default)]
    pub mentions: Vec<Mention>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EntityCandidate {
    pub entity_id: String,
    pub canonical_name: String,
    pub normalized_name: String,
    pub entity_type: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExistingClaim {
    pub claim_id: String,
    pub value_text: String,
    pub value_norm: String,
    pub status: String,
    pub valid_from: Option<String>,
    pub confidence: f64,
    #[serde(default)]
    pub source_ids: Vec<String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExistingFact {
    pub fact_id: String,
    pub entity_id: String,
    pub predicate: String,
    pub scope_key: String,
    pub cardinality: String,
    #[serde(default)]
    pub claims: Vec<ExistingClaim>,
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Thresholds {
    /// Fuzzy entity-name match needed to reuse an entity without an exact name/alias hit.
    pub entity_match: f64,
    /// M score needed to treat a claim as being about an existing fact.
    pub fact_match: f64,
    /// Value similarity needed to treat two values as the same claim.
    pub value_match: f64,
    /// Below this a new claim is UNVERIFIED.
    pub min_confidence: f64,
}

fn env_num(k: &str, d: f64) -> f64 {
    match std::env::var(format!("FLASHMEMORY_KG_{k}")).or_else(|_| std::env::var(format!("XGMEM_KG_{k}"))) {
        Ok(v) if !v.is_empty() => {
            let n = js::string_to_number(&v);
            if n.is_finite() {
                n
            } else {
                d
            }
        }
        _ => d,
    }
}

impl Thresholds {
    /// Starting heuristics, overridable with FLASHMEMORY_KG_* variables (XGMEM_KG_*, the names before the
    /// rename, still work). Precision matters more than recall.
    pub fn from_env() -> Self {
        Self {
            entity_match: env_num("ENTITY_MATCH", 0.9),
            fact_match: env_num("FACT_MATCH", 0.75),
            value_match: env_num("VALUE_MATCH", 0.88),
            min_confidence: env_num("MIN_CONFIDENCE", 0.5),
        }
    }
}

/// M = αE + βC + γR + δT, α..δ = 0.25, 0.35, 0.25, 0.15. Candidate scoring only.
pub fn match_score(e: f64, c: f64, r: f64, t: f64) -> f64 {
    0.25 * e + 0.35 * c + 0.25 * r + 0.15 * t
}

fn predicate_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        1.0
    } else {
        jaccard(&a.split('_').collect::<Vec<_>>(), &b.split('_').collect::<Vec<_>>())
    }
}

fn scope_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        1.0
    } else if a.is_empty() || b.is_empty() {
        0.5
    } else {
        0.0
    }
}

// ---------- entity resolution ----------

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedEntity {
    pub entity_id: String,
    pub canonical_name: String,
    pub normalized_name: String,
    pub canonical_key: String,
    pub entity_type: String,
    pub is_new: bool,
    pub how: &'static str,
    /// Names seen in this source that are not the canonical one.
    pub aliases: Vec<String>,
}

struct Wanted {
    name: String,
    entity_type: String,
    aliases: Vec<String>,
    mention_only: bool,
}

/// Normalized names the resolver will look up: every extracted entity, alias and identifier.
pub fn lookup_names(ex: &Extraction) -> Vec<String> {
    let mut s: IndexSet<String> = IndexSet::new();
    for e in &ex.entities {
        s.insert(normalize_name(&e.name));
        for a in &e.aliases {
            s.insert(normalize_name(a));
        }
    }
    for m in &ex.mentions {
        s.insert(normalize_name(&m.name));
    }
    s.shift_remove("");
    s.into_iter().collect()
}

/// Every entity this source refers to, merged by name, with LLM-typed entities winning over identifiers.
fn wanted(ex: &Extraction) -> Vec<Wanted> {
    let mut by: IndexMap<String, Wanted> = IndexMap::new();
    for e in &ex.entities {
        by.insert(
            normalize_name(&e.name),
            Wanted { name: e.name.clone(), entity_type: e.entity_type.clone(), aliases: e.aliases.clone(), mention_only: false },
        );
    }
    for m in &ex.mentions {
        let k = normalize_name(&m.name);
        let owned = by.values().any(|w| normalize_name(&w.name) == k || w.aliases.iter().any(|a| normalize_name(a) == k));
        if !owned {
            by.insert(k, Wanted { name: m.name.clone(), entity_type: m.entity_type.clone(), aliases: vec![], mention_only: true });
        }
    }
    by.into_values().collect()
}

/// Resolution result: `by_name` maps every normalized name used in the source to an entry of `arena`.
pub struct Resolution {
    arena: Vec<ResolvedEntity>,
    by_name: IndexMap<String, usize>,
    out: IndexMap<String, usize>,
}

impl Resolution {
    pub fn get(&self, name: &str) -> Option<&ResolvedEntity> {
        self.by_name.get(name).map(|&i| &self.arena[i])
    }
    pub fn entities(&self) -> Vec<ResolvedEntity> {
        self.out.values().map(|&i| self.arena[i].clone()).collect()
    }
}

/// Maps every extracted name to an entity: an existing one by exact name/alias, else a confident fuzzy
/// match, else a new one. Ambiguous fuzzy matches create a new entity rather than force a merge.
pub fn resolve_entities(ex: &Extraction, candidates: &[EntityCandidate], th: &Thresholds) -> Resolution {
    resolve_with(ex, candidates, th, &mut SimCache::default())
}

fn resolve_with(ex: &Extraction, candidates: &[EntityCandidate], th: &Thresholds, sim: &mut SimCache) -> Resolution {
    let mut r = Resolution { arena: vec![], by_name: IndexMap::new(), out: IndexMap::new() };
    for w in wanted(ex) {
        let mut names: IndexSet<String> = IndexSet::new();
        for n in std::iter::once(&w.name).chain(&w.aliases) {
            let n = normalize_name(n);
            if !n.is_empty() {
                names.insert(n);
            }
        }
        let first = names.get_index(0).cloned().unwrap_or_default();
        let mut exact: Vec<&EntityCandidate> =
            candidates.iter().filter(|c| names.contains(&c.normalized_name) || c.aliases.iter().any(|a| names.contains(a))).collect();
        exact.sort_by(|a, b| {
            (a.entity_type != w.entity_type)
                .cmp(&(b.entity_type != w.entity_type))
                .then((a.normalized_name != first).cmp(&(b.normalized_name != first)))
                .then(a.entity_id.cmp(&b.entity_id))
        });
        let from_candidate = |c: &EntityCandidate, how: &'static str| ResolvedEntity {
            entity_id: c.entity_id.clone(),
            canonical_name: c.canonical_name.clone(),
            normalized_name: c.normalized_name.clone(),
            canonical_key: String::new(),
            entity_type: c.entity_type.clone(),
            is_new: false,
            how,
            aliases: vec![],
        };
        let mut idx: Option<usize> = None;
        if let Some(c) = exact.first() {
            r.arena.push(from_candidate(c, "exact"));
            idx = Some(r.arena.len() - 1);
        } else if !w.mention_only {
            // identifiers only ever match exactly: "memory_chunks" must not resolve to "memory_chunk"
            let mut scored: Vec<(&EntityCandidate, f64)> = candidates
                .iter()
                .map(|c| {
                    let canonical = sim.sim(&w.name, &c.canonical_name);
                    let best = c.aliases.iter().map(|a| sim.sim(&w.name, a)).fold(canonical, f64::max);
                    (c, best * if c.entity_type == w.entity_type { 1.0 } else { 0.9 })
                })
                .collect();
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.entity_id.cmp(&b.0.entity_id)));
            if let Some(&(best, s)) = scored.first() {
                if s >= th.entity_match && scored.get(1).is_none_or(|second| second.1 < s - 0.03) {
                    r.arena.push(from_candidate(best, "fuzzy"));
                    idx = Some(r.arena.len() - 1);
                }
            }
        }
        let i = match idx {
            Some(i) => i,
            None => match r.by_name.get(&first) {
                Some(&i) => i,
                None => {
                    let key = format!("{}:{}", w.entity_type.to_lowercase(), slug(&w.name));
                    r.arena.push(ResolvedEntity {
                        entity_id: stable_id("ent", &[&key]),
                        canonical_name: w.name.clone(),
                        normalized_name: first.clone(),
                        canonical_key: key,
                        entity_type: w.entity_type.clone(),
                        is_new: true,
                        how: "new",
                        aliases: vec![],
                    });
                    r.arena.len() - 1
                }
            },
        };
        // Learn the names used here as aliases of the resolved entity.
        let e = &mut r.arena[i];
        for n in &names {
            if *n != e.normalized_name && !e.aliases.contains(n) {
                e.aliases.push(n.clone());
            }
        }
        for n in &names {
            r.by_name.insert(n.clone(), i);
        }
        let id = r.arena[i].entity_id.clone();
        r.out.insert(id, i);
    }
    r
}

// ---------- claims ----------

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChunkRef {
    pub chunk_id: String,
    pub idx: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanMention {
    pub chunk_id: String,
    pub entity_id: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanFact {
    pub fact_id: String,
    pub entity_id: String,
    pub predicate: String,
    pub scope_key: String,
    pub cardinality: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanClaim {
    pub claim_id: String,
    pub fact_id: String,
    pub value_text: String,
    pub value_norm: String,
    pub object_entity_id: Option<String>,
    pub confidence: f64,
    pub importance: f64,
    pub valid_from: Option<String>,
    pub observed_at: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Support {
    pub claim_id: String,
    pub chunk_id: String,
    pub source_id: String,
    pub quote: Option<String>,
    pub confidence: f64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StatusChange {
    pub claim_id: String,
    pub status: String,
    pub valid_until: Option<String>,
    pub reason: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Supersedes {
    pub from: String,
    pub to: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Contradicts {
    pub a: String,
    pub b: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    pub from: String,
    pub to: String,
    pub predicate: String,
    pub claim_id: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub claim_id: String,
    /// create | reinforce | supersede | dispute | historical | planned | revised
    pub action: &'static str,
}

/// The graph writes for one source (the server adds the source and chunk payloads it already has).
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub entities: Vec<ResolvedEntity>,
    pub mentions: Vec<PlanMention>,
    pub facts: Vec<PlanFact>,
    pub claims: Vec<PlanClaim>,
    pub supports: Vec<Support>,
    /// Final status of every claim this source touched, including the new ones. Applied as plain SETs.
    pub statuses: Vec<StatusChange>,
    pub supersedes: Vec<Supersedes>,
    pub contradicts: Vec<Contradicts>,
    pub relations: Vec<Relation>,
    /// Why each claim ended up as it did, for the audit log and tests.
    pub decisions: Vec<Decision>,
}

pub fn chunk_id_of(source_id: &str, idx: i64) -> String {
    stable_id("chk", &[source_id, &idx.to_string()])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Newer,
    Older,
    Conflict,
}

impl Order {
    pub fn as_str(self) -> &'static str {
        match self {
            Order::Newer => "newer",
            Order::Older => "older",
            Order::Conflict => "conflict",
        }
    }
}

/// Whether an incoming claim replaces `o` in time, is replaced by it, or conflicts with it.
pub fn compare_claims(valid_from: Option<&str>, change: bool, o: &ExistingClaim, revised_source_id: Option<&str>) -> Order {
    // The source is an edit of the only source that said `o`: the author changed the value.
    if let Some(rev) = revised_source_id.filter(|r| !r.is_empty()) {
        if !o.source_ids.is_empty() && o.source_ids.iter().all(|s| s == rev) {
            return Order::Newer;
        }
    }
    if let (Some(a), Some(b)) = (valid_from.filter(|s| !s.is_empty()), o.valid_from.as_deref().filter(|s| !s.is_empty())) {
        if a > b {
            return Order::Newer;
        }
        if a < b {
            return Order::Older;
        }
    }
    // Same or unknown valid time: only an explicit change statement justifies replacing a value.
    if change {
        Order::Newer
    } else {
        Order::Conflict
    }
}

pub struct PlanInput<'a> {
    pub source: &'a SourceInfo,
    pub chunks: &'a [ChunkRef],
    pub extraction: &'a Extraction,
    pub candidates: &'a [EntityCandidate],
    /// The existing facts (with claims) of the resolved existing entities.
    pub facts: &'a [ExistingFact],
    /// The claims supported by the source this one revises.
    pub revised_claims: &'a [ExistingClaim],
    pub thresholds: Thresholds,
}

struct WorkFact {
    fact_id: String,
    entity_id: String,
    predicate: String,
    scope_key: String,
    cardinality: String,
    claims: Vec<ExistingClaim>,
}

/// Plans the graph writes for one source.
pub fn plan(a: PlanInput<'_>) -> Plan {
    let th = a.thresholds;
    let source = a.source;
    let ex = a.extraction;
    let mut sim = SimCache::default();
    let res = resolve_with(ex, a.candidates, &th, &mut sim);
    let chunk_at = |idx: i64| a.chunks.iter().find(|c| c.idx == idx).or(a.chunks.first());

    let mut p = Plan { entities: res.entities(), ..Plan::default() };
    let mention = |p: &mut Plan, chunk_id: &str, entity_id: &str| {
        if !p.mentions.iter().any(|m| m.chunk_id == chunk_id && m.entity_id == entity_id) {
            p.mentions.push(PlanMention { chunk_id: chunk_id.into(), entity_id: entity_id.into() });
        }
    };
    for m in &ex.mentions {
        if let Some(e) = res.get(&normalize_name(&m.name)) {
            for &idx in &m.chunks {
                if let Some(c) = chunk_at(idx) {
                    mention(&mut p, &c.chunk_id, &e.entity_id);
                }
            }
        }
    }

    // Working copy of the facts, so claims later in this source see claims made earlier in it.
    let mut facts: Vec<WorkFact> = a
        .facts
        .iter()
        .map(|f| WorkFact {
            fact_id: f.fact_id.clone(),
            entity_id: f.entity_id.clone(),
            predicate: f.predicate.clone(),
            scope_key: f.scope_key.clone(),
            cardinality: f.cardinality.clone(),
            claims: f.claims.clone(),
        })
        .collect();
    let mut status: IndexMap<String, (String, Option<String>, Option<String>)> = IndexMap::new();
    let set_status = |facts: &mut Vec<WorkFact>,
                      status: &mut IndexMap<String, (String, Option<String>, Option<String>)>,
                      id: &str,
                      s: &str,
                      valid_until: Option<String>,
                      reason: Option<&str>| {
        status.insert(id.to_string(), (s.to_string(), valid_until, reason.map(String::from)));
        for f in facts.iter_mut() {
            for c in f.claims.iter_mut() {
                if c.claim_id == id {
                    c.status = s.to_string();
                }
            }
        }
    };
    let mut touched: HashSet<String> = HashSet::new();
    // Undated current values this source gives for one property: a list, unless it says one replaced another.
    let listed: HashSet<(String, &str, &str, String)> = ex
        .claims
        .iter()
        .filter(|c| !c.change && c.valid_from.is_none() && c.state.is_none())
        .map(|c| (normalize_name(&c.subject), c.predicate.as_str(), c.scope.as_deref().unwrap_or(""), normalize_value(&c.object)))
        .collect();

    for c in &ex.claims {
        let Some(subject) = res.get(&normalize_name(&c.subject)) else { continue };
        let scope_key = c.scope.clone().unwrap_or_default();
        let value_norm = normalize_value(&c.object);
        if value_norm.is_empty() {
            continue;
        }
        let Some(chunk) = chunk_at(c.chunk) else { continue };
        mention(&mut p, &chunk.chunk_id, &subject.entity_id);

        // Fact: exact (predicate, scope) first, else the best M-scored fact of this entity.
        let mut fi = facts.iter().position(|f| f.entity_id == subject.entity_id && f.predicate == c.predicate && f.scope_key == scope_key);
        if fi.is_none() {
            let mut scored: Vec<(usize, f64)> = facts
                .iter()
                .enumerate()
                .filter(|(_, f)| f.entity_id == subject.entity_id)
                .map(|(i, f)| {
                    let value = f.claims.iter().map(|x| sim.sim(&c.object, &x.value_text)).fold(0.0, f64::max);
                    (
                        i,
                        match_score(
                            1.0,
                            value,
                            predicate_similarity(&c.predicate, &f.predicate),
                            scope_similarity(&scope_key, &f.scope_key),
                        ),
                    )
                })
                .collect();
            scored.sort_by(|x, y| y.1.total_cmp(&x.1).then_with(|| facts[x.0].fact_id.cmp(&facts[y.0].fact_id)));
            if let Some(&(i, m)) = scored.first() {
                if m >= th.fact_match {
                    fi = Some(i);
                }
            }
        }
        let fi = fi.unwrap_or_else(|| {
            facts.push(WorkFact {
                fact_id: stable_id("fct", &[&subject.entity_id, &c.predicate, &scope_key]),
                entity_id: subject.entity_id.clone(),
                predicate: c.predicate.clone(),
                scope_key: scope_key.clone(),
                cardinality: c.cardinality.clone(),
                claims: vec![],
            });
            facts.len() - 1
        });
        let (fact_id, fact_predicate, fact_one) = {
            let f = &facts[fi];
            if !p.facts.iter().any(|x| x.fact_id == f.fact_id) {
                p.facts.push(PlanFact {
                    fact_id: f.fact_id.clone(),
                    entity_id: f.entity_id.clone(),
                    predicate: f.predicate.clone(),
                    scope_key: f.scope_key.clone(),
                    cardinality: f.cardinality.clone(),
                });
            }
            (f.fact_id.clone(), f.predicate.clone(), f.cardinality == "one")
        };

        // Claim: the same value (exactly, or close enough) is the same claim: reinforce it.
        let same: Option<ExistingClaim> = {
            let claims = &facts[fi].claims;
            claims.iter().find(|x| x.value_norm == value_norm).cloned().or_else(|| {
                let mut near: Vec<(&ExistingClaim, f64)> =
                    claims.iter().map(|x| (x, sim.sim(&value_norm, &x.value_norm))).filter(|(_, s)| *s >= th.value_match).collect();
                near.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.claim_id.cmp(&y.0.claim_id)));
                near.first().map(|(x, _)| (*x).clone())
            })
        };
        let claim_id = same.as_ref().map_or_else(|| stable_id("clm", &[&fact_id, &value_norm]), |s| s.claim_id.clone());
        let object_entity_id = if c.object_is_entity { res.get(&normalize_name(&c.object)).map(|e| e.entity_id.clone()) } else { None };
        if !p.claims.iter().any(|x| x.claim_id == claim_id) {
            p.claims.push(PlanClaim {
                claim_id: claim_id.clone(),
                fact_id: fact_id.clone(),
                value_text: same.as_ref().map_or_else(|| c.object.clone(), |s| s.value_text.clone()),
                value_norm: same.as_ref().map_or_else(|| value_norm.clone(), |s| s.value_norm.clone()),
                object_entity_id: object_entity_id.clone(),
                confidence: c.confidence,
                importance: c.importance,
                valid_from: c.valid_from.clone(),
                observed_at: source.observed_at.clone(),
            });
        }
        if !p.supports.iter().any(|s| s.claim_id == claim_id && s.chunk_id == chunk.chunk_id) {
            p.supports.push(Support {
                claim_id: claim_id.clone(),
                chunk_id: chunk.chunk_id.clone(),
                source_id: source.source_id.clone(),
                quote: c.evidence.clone(),
                confidence: c.confidence,
            });
        }
        if let Some(to) = &object_entity_id {
            if !p.relations.iter().any(|r| r.claim_id == claim_id) {
                p.relations.push(Relation {
                    from: subject.entity_id.clone(),
                    to: to.clone(),
                    predicate: fact_predicate.clone(),
                    claim_id: claim_id.clone(),
                });
            }
        }
        touched.insert(claim_id.clone());

        let ci = match facts[fi].claims.iter().position(|x| x.claim_id == claim_id) {
            Some(ci) => ci,
            None => {
                facts[fi].claims.push(ExistingClaim {
                    claim_id: claim_id.clone(),
                    value_text: c.object.clone(),
                    value_norm: value_norm.clone(),
                    status: "ACTIVE".into(),
                    valid_from: c.valid_from.clone(),
                    confidence: c.confidence,
                    source_ids: vec![],
                });
                facts[fi].claims.len() - 1
            }
        };
        {
            let mine = &mut facts[fi].claims[ci];
            if !mine.source_ids.contains(&source.source_id) {
                mine.source_ids.push(source.source_id.clone());
            }
            mine.confidence = mine.confidence.max(c.confidence);
            if mine.status == "RETRACTED" {
                continue; // withdrawn claims stay withdrawn
            }
        }
        // A plan is recorded but never replaces or disputes what holds now, and planning something that is
        // already true changes nothing.
        if c.state.as_deref() == Some("planned") {
            let kept = facts[fi].claims[ci].status.clone();
            let (result, action) =
                if same.is_some() && kept != "PLANNED" { (kept, "reinforce") } else { ("PLANNED".to_string(), "planned") };
            if result == "PLANNED" {
                set_status(&mut facts, &mut status, &claim_id, "PLANNED", None, None);
            }
            p.decisions.retain(|d| d.claim_id != claim_id);
            p.decisions.push(Decision { claim_id, action });
            continue;
        }
        // It held at an earlier stage: history, older than any value that holds now.
        if c.state.as_deref() == Some("past") {
            let now: Vec<ExistingClaim> =
                facts[fi].claims.iter().filter(|x| fact_one && x.claim_id != claim_id && is_open(&x.status)).cloned().collect();
            let until = now.iter().filter_map(|x| x.valid_from.clone()).min();
            for o in &now {
                if !p.supersedes.iter().any(|e| e.from == o.claim_id && e.to == claim_id) {
                    p.supersedes.push(Supersedes { from: o.claim_id.clone(), to: claim_id.clone() });
                }
            }
            set_status(&mut facts, &mut status, &claim_id, "HISTORICAL", until, Some("stated_as_past"));
            p.decisions.retain(|d| d.claim_id != claim_id);
            p.decisions.push(Decision { claim_id, action: "historical" });
            continue;
        }
        // What was planned is now stated as true: that is the change, even if the source does not say so.
        let change = c.change || same.as_ref().is_some_and(|s| s.status == "PLANNED");
        let in_list =
            |norm: &str| listed.contains(&(normalize_name(&c.subject), c.predicate.as_str(), scope_key.as_str(), norm.to_string()));
        let mine_listed = in_list(&value_norm);
        let mine_confidence = facts[fi].claims[ci].confidence;
        let mut result = if mine_confidence >= th.min_confidence { "ACTIVE" } else { "UNVERIFIED" };
        let mut valid_until: Option<String> = None;
        let mut action: &'static str = if same.is_some() { "reinforce" } else { "create" };
        if fact_one {
            let others: Vec<String> = facts[fi].claims.iter().map(|x| x.claim_id.clone()).collect();
            for oid in others {
                let Some(o) = facts[fi].claims.iter().find(|x| x.claim_id == oid).cloned() else { continue };
                if o.claim_id == claim_id || !is_open(&o.status) {
                    continue;
                }
                if mine_listed && !change && in_list(&o.value_norm) {
                    continue; // both are in this source's list
                }
                let order = compare_claims(c.valid_from.as_deref(), change, &o, source.supersedes_id.as_deref());
                if order == Order::Conflict && stated_together(&facts[fi].claims[ci], &o) {
                    continue;
                }
                match order {
                    Order::Newer => {
                        let until = c.valid_from.clone().unwrap_or_else(|| source.observed_at.clone());
                        set_status(&mut facts, &mut status, &o.claim_id, "SUPERSEDED", Some(until), Some("superseded"));
                        if !p.supersedes.iter().any(|e| e.from == claim_id && e.to == o.claim_id) {
                            p.supersedes.push(Supersedes { from: claim_id.clone(), to: o.claim_id.clone() });
                        }
                        if action != "dispute" {
                            action = "supersede";
                        }
                    }
                    Order::Older => {
                        result = "HISTORICAL";
                        valid_until = o.valid_from.clone();
                        if !p.supersedes.iter().any(|e| e.from == o.claim_id && e.to == claim_id) {
                            p.supersedes.push(Supersedes { from: o.claim_id.clone(), to: claim_id.clone() });
                        }
                        action = "historical";
                    }
                    Order::Conflict => {
                        set_status(&mut facts, &mut status, &o.claim_id, "DISPUTED", None, Some("contradicted"));
                        if !p.contradicts.iter().any(|e| (e.a == claim_id && e.b == o.claim_id) || (e.a == o.claim_id && e.b == claim_id)) {
                            p.contradicts.push(Contradicts { a: claim_id.clone(), b: o.claim_id.clone() });
                        }
                        if result != "HISTORICAL" {
                            result = "DISPUTED";
                        }
                        if action != "historical" {
                            action = "dispute";
                        }
                    }
                }
            }
            // Still disputed by an earlier event: reinforcing one side does not settle the conflict.
            let claims = &facts[fi].claims;
            if result != "HISTORICAL"
                && claims.iter().any(|x| x.claim_id == claim_id && x.status == "DISPUTED")
                && claims.iter().any(|x| {
                    x.claim_id != claim_id
                        && x.status == "DISPUTED"
                        && !stated_together(x, &claims[ci])
                        && !(mine_listed && in_list(&x.value_norm))
                })
            {
                result = "DISPUTED";
            }
        }
        let reason = match result {
            "DISPUTED" => Some("contradicted"),
            "HISTORICAL" => Some("older_valid_time"),
            _ => None,
        };
        set_status(&mut facts, &mut status, &claim_id, result, valid_until, reason);
        p.decisions.retain(|d| d.claim_id != claim_id);
        p.decisions.push(Decision { claim_id, action });
    }

    // An edited memory: what the previous version said and this one no longer does is history now.
    for o in a.revised_claims {
        let current = status.get(&o.claim_id).map_or(o.status.as_str(), |s| s.0.as_str());
        if touched.contains(&o.claim_id) || !(is_open(current) || current == "PLANNED") {
            continue;
        }
        if !o.source_ids.iter().all(|s| Some(s.as_str()) == source.supersedes_id.as_deref()) {
            continue; // other sources still say it
        }
        set_status(&mut facts, &mut status, &o.claim_id, "HISTORICAL", Some(source.observed_at.clone()), Some("source_revised"));
        p.decisions.push(Decision { claim_id: o.claim_id.clone(), action: "revised" });
    }

    p.statuses = status
        .into_iter()
        .map(|(claim_id, (status, valid_until, reason))| StatusChange { claim_id, status, valid_until, reason })
        .collect();
    p
}
