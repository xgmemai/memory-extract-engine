//! Parity with the TypeScript engine this crate replaced: tests/fixtures/golden.json holds its outputs
//! over a deterministic corpus (regenerate with tests/fixtures/golden.cjs against the old build).

use flashmemory_engine::extract::{self, Chunk};
use flashmemory_engine::rank::{self, RankInput, TimelineItem};
use flashmemory_engine::reconcile::{
    self, ChunkRef, EntityCandidate, ExistingClaim, ExistingFact, Extraction, PlanInput, SourceInfo, Thresholds,
};
use flashmemory_engine::text;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

fn golden() -> Value {
    serde_json::from_str(include_str!("fixtures/golden.json")).unwrap()
}
fn de<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-12 || (a.is_nan() && b.is_nan())
}
/// JSON equality with numbers compared as f64 (9 == 9.0).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => close(x.as_f64().unwrap(), y.as_f64().unwrap()),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

#[test]
fn text_helpers() {
    let g = golden();
    let mut bad = 0;
    for c in g["text"].as_array().unwrap() {
        let s = c["s"].as_str().unwrap();
        let got = json!({
            "normalizeName": text::normalize_name(s),
            "normalizePredicate": text::normalize_predicate(s),
            "normalizeValue": text::normalize_value(s),
            "slug": text::slug(s),
            "terms": text::terms(s),
            "fulltextQuery": text::fulltext_query(s, 12),
            "fulltextQuery3": text::fulltext_query(s, 3),
            "stableId": text::stable_id("ent", &[s, "x"]),
            "sha256": text::sha256(s),
        });
        for (k, v) in got.as_object().unwrap() {
            if !same(v, &c[k]) {
                bad += 1;
                eprintln!("{k}({s:?}): rust {v} ts {}", c[k]);
            }
        }
    }
    for c in g["pairs"].as_array().unwrap() {
        let (a, b) = (c["a"].as_str().unwrap(), c["b"].as_str().unwrap());
        let ns = text::name_similarity(a, b);
        let jc = text::jaccard(&text::terms(a), &text::terms(b));
        if !close(ns, c["nameSimilarity"].as_f64().unwrap()) || !close(jc, c["jaccard"].as_f64().unwrap()) {
            bad += 1;
            eprintln!("similarity({a:?}, {b:?}): rust {ns} {jc} ts {} {}", c["nameSimilarity"], c["jaccard"]);
        }
    }
    assert_eq!(bad, 0);
}

#[test]
fn chunking_and_lexical_mentions() {
    let g = golden();
    for c in g["chunk"].as_array().unwrap() {
        let got = text::chunk(c["content"].as_str().unwrap());
        assert_eq!(json!(got), c["chunks"]);
    }
    let mut bad = 0;
    for c in g["lexical"].as_array().unwrap() {
        let chunks = extract::chunks_of(c["content"].as_str().unwrap());
        let got = json!(extract::lexical_mentions(c["title"].as_str().unwrap(), &chunks));
        if !same(&got, &c["mentions"]) {
            bad += 1;
            eprintln!("mentions({:?}):\n rust {got}\n ts   {}", c["content"], c["mentions"]);
        }
    }
    for c in g["queryNames"].as_array().unwrap() {
        let got = json!(rank::query_names(c["s"].as_str().unwrap()));
        if got["names"] != c["names"] || got["identifiers"] != c["identifiers"] {
            bad += 1;
            eprintln!("queryNames({:?}):\n rust {got}\n ts   {} {}", c["s"], c["names"], c["identifiers"]);
        }
    }
    assert_eq!(bad, 0);
}

#[test]
fn model_replies() {
    let g = golden();
    let mut bad = 0;
    for c in g["parse"].as_array().unwrap() {
        let chunks: Vec<Chunk> =
            de(&json!(c["chunks"].as_array().unwrap().iter().map(|x| json!({"idx": x["idx"], "text": x["text"]})).collect::<Vec<_>>()));
        let got = json!(extract::parse_knowledge(c["reply"].as_str().unwrap(), &chunks));
        // V8's legacy date parser reads some non-dates as dates ("G6e" -> 2000-09-01); the engine
        // rejects them, so a TS date where the engine has none is the expected difference.
        let mut want = c["result"].clone();
        if let (Some(g), Some(w)) = (got["claims"].as_array(), want["claims"].as_array_mut()) {
            for (a, b) in g.iter().zip(w.iter_mut()) {
                if a["validFrom"].is_null() && !b["validFrom"].is_null() {
                    b["validFrom"] = Value::Null;
                }
            }
        }
        if !same(&got, &want) {
            bad += 1;
            eprintln!("parse({}):\n rust {got}\n ts   {}", c["reply"], c["result"]);
        }
    }
    assert_eq!(bad, 0);
}

/// The one intended difference from the TypeScript engine (extraction version 3): values stated by the
/// same source are a list, not rivals. Every edge the engine no longer draws must be between two claims
/// that share a source, it draws no new ones, and everything outside the conflict fields is identical.
fn only_lists_differ(got: &Value, want: &Value, args: &Value) -> bool {
    let sources = |claim: &str| -> Vec<String> {
        let facts = args["facts"].as_array().unwrap().iter().flat_map(|f| f["claims"].as_array().unwrap());
        let mut out: Vec<String> = facts.filter(|c| c["claimId"] == claim).flat_map(|c| de::<Vec<String>>(&c["sourceIds"])).collect();
        out.extend(got["supports"].as_array().unwrap().iter().filter(|s| s["claimId"] == claim).map(|s| de(&s["sourceId"])));
        out
    };
    for (field, a, b) in [("contradicts", "a", "b"), ("supersedes", "from", "to")] {
        let (g, w) = (got[field].as_array().unwrap(), want[field].as_array().unwrap());
        if g.iter().any(|e| !w.contains(e) && !w.contains(&json!({a: e[b], b: e[a]}))) {
            return false;
        }
        for e in w.iter().filter(|e| !g.contains(e)) {
            let other = sources(e[b].as_str().unwrap());
            if !sources(e[a].as_str().unwrap()).iter().any(|s| other.contains(s)) {
                return false;
            }
        }
    }
    let rest = |v: &Value| {
        let mut o = v.as_object().unwrap().clone();
        for k in ["statuses", "contradicts", "supersedes", "decisions"] {
            o.remove(k);
        }
        Value::Object(o)
    };
    same(&rest(got), &rest(want))
}

#[test]
fn reconciliation() {
    let g = golden();
    let mut bad = 0;
    for c in g["plan"].as_array().unwrap() {
        let a = &c["args"];
        let ex: Extraction = de(&a["extraction"]);
        let source: SourceInfo = de(&a["source"]);
        let chunks: Vec<ChunkRef> = de(&a["chunks"]);
        let candidates: Vec<EntityCandidate> = de(&a["candidates"]);
        let facts: Vec<ExistingFact> = de(&a["facts"]);
        let revised: Vec<ExistingClaim> = de(&a["revisedClaims"]);
        let th: Thresholds = de(&a["thresholds"]);
        assert_eq!(json!(reconcile::lookup_names(&ex)), c["lookupNames"]);
        let p = reconcile::plan(PlanInput {
            source: &source,
            chunks: &chunks,
            extraction: &ex,
            candidates: &candidates,
            facts: &facts,
            revised_claims: &revised,
            thresholds: th,
        });
        let mut want = c["plan"].clone();
        let w = want.as_object_mut().unwrap();
        w.remove("source");
        w.remove("chunks");
        let got = json!(p);
        if !same(&got, &want) && !only_lists_differ(&got, &want, a) {
            bad += 1;
            eprintln!("plan({a}):\n rust {got}\n ts   {want}");
        }
    }
    for c in g["resolve"].as_array().unwrap() {
        let ex: Extraction = de(&c["extraction"]);
        let candidates: Vec<EntityCandidate> = de(&c["candidates"]);
        let th = Thresholds { entity_match: 0.9, fact_match: 0.75, value_match: 0.88, min_confidence: 0.5 };
        let got = json!(reconcile::resolve_entities(&ex, &candidates, &th).entities());
        if !same(&got, &c["result"]) {
            bad += 1;
            eprintln!("resolve:\n rust {got}\n ts   {}", c["result"]);
        }
    }
    for c in g["compare"].as_array().unwrap() {
        let o: ExistingClaim = de(&c["o"]);
        let got = reconcile::compare_claims(c["inc"]["validFrom"].as_str(), c["inc"]["change"].as_bool().unwrap(), &o, c["rev"].as_str());
        assert_eq!(got.as_str(), c["result"].as_str().unwrap());
    }
    for c in g["match"].as_array().unwrap() {
        let m: Vec<f64> = de(&c["m"]);
        assert!(close(reconcile::match_score(m[0], m[1], m[2], m[3]), c["result"].as_f64().unwrap()));
    }
    assert_eq!(bad, 0);
}

#[test]
fn ranking_and_timeline() {
    let g = golden();
    for c in g["rank"].as_array().unwrap() {
        let x: RankInput = de(&c["x"]);
        let got = json!(rank::rank(&x));
        assert!(same(&got, &c["result"]), "rank({}): rust {got} ts {}", c["x"], c["result"]);
    }
    let mut bad = 0;
    for c in g["timeline"].as_array().unwrap() {
        let items: Vec<TimelineItem> = de(&c["claims"]);
        let got: Vec<&str> = rank::timeline_order(&items).into_iter().map(|i| items[i].claim_id.as_str()).collect();
        if json!(got) != c["order"] {
            bad += 1;
            eprintln!("timeline({}):\n rust {got:?}\n ts   {}", c["claims"], c["order"]);
        }
    }
    assert_eq!(bad, 0);
}

// ---------- extraction version 3: lists, plans and the past ----------

struct Kg {
    facts: Vec<ExistingFact>,
}

impl Kg {
    /// Applies one source to a single-entity graph, as the server does, and returns "value:STATUS" pairs.
    fn add(&mut self, source: &str, revises: Option<&str>, claims: Value) -> Vec<String> {
        let reply = json!({ "entities": [{ "name": "GeoRef", "type": "PROJECT" }], "claims": claims }).to_string();
        let k = extract::parse_knowledge(&reply, &extract::chunks_of("text"));
        let ex = Extraction { entities: k.entities, claims: k.claims, mentions: vec![] };
        let revised: Vec<ExistingClaim> = self
            .facts
            .iter()
            .flat_map(|f| &f.claims)
            .filter(|c| revises.is_some_and(|r| c.source_ids.iter().any(|s| s == r)))
            .cloned()
            .collect();
        let info: SourceInfo = de(&json!({ "sourceId": source, "observedAt": "2026-12-20T00:00:00.000Z", "supersedesId": revises }));
        let candidates: Vec<EntityCandidate> = if self.facts.is_empty() {
            vec![]
        } else {
            vec![de(
                &json!({ "entityId": self.facts[0].entity_id, "canonicalName": "GeoRef", "normalizedName": "georef", "entityType": "PROJECT" }),
            )]
        };
        let p = reconcile::plan(PlanInput {
            source: &info,
            chunks: &[ChunkRef { chunk_id: format!("chk_{source}"), idx: 0 }],
            extraction: &ex,
            candidates: &candidates,
            facts: &self.facts,
            revised_claims: &revised,
            thresholds: Thresholds { entity_match: 0.9, fact_match: 0.75, value_match: 0.88, min_confidence: 0.5 },
        });
        for f in &p.facts {
            if !self.facts.iter().any(|x| x.fact_id == f.fact_id) {
                let mut v = json!(f);
                v["claims"] = json!([]);
                self.facts.push(de(&v));
            }
        }
        for f in &mut self.facts {
            for c in p.claims.iter().filter(|c| c.fact_id == f.fact_id) {
                if !f.claims.iter().any(|x| x.claim_id == c.claim_id) {
                    let mut v = json!(c);
                    v["status"] = json!("ACTIVE");
                    f.claims.push(de(&v));
                }
            }
            for c in &mut f.claims {
                if p.supports.iter().any(|s| s.claim_id == c.claim_id) && !c.source_ids.iter().any(|s| s == source) {
                    c.source_ids.push(source.into());
                }
                if let Some(s) = p.statuses.iter().find(|s| s.claim_id == c.claim_id) {
                    c.status = s.status.clone();
                }
            }
        }
        self.facts.iter().flat_map(|f| &f.claims).map(|c| format!("{}:{}", c.value_text, c.status)).collect()
    }
}

fn gpu(object: &str, extra: Value) -> Value {
    let mut c = json!({ "subject": "GeoRef", "predicate": "gpu_instance", "object": object, "cardinality": "one", "confidence": 0.9 });
    c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    c
}

#[test]
fn a_list_in_one_source_is_not_a_conflict() {
    let parts = |xs: &[&str]| json!(xs.iter().map(|x| gpu(x, json!({}))).collect::<Vec<_>>());
    let mut kg = Kg { facts: vec![] };
    assert_eq!(kg.add("s1", None, parts(&["principles", "case studies"])), ["principles:ACTIVE", "case studies:ACTIVE"]);
    // An edit that lists them again, and a copy that names only one of them.
    assert_eq!(kg.add("s2", Some("s1"), parts(&["principles", "case studies"])), ["principles:ACTIVE", "case studies:ACTIVE"]);
    assert_eq!(kg.add("s3", None, parts(&["case studies"])), ["principles:ACTIVE", "case studies:ACTIVE"]);
    // Two sources that each give a different single value still conflict.
    let mut kg = Kg { facts: vec![] };
    kg.add("s1", None, parts(&["g5"]));
    assert_eq!(kg.add("s2", None, parts(&["a100"])), ["g5:DISPUTED", "a100:DISPUTED"]);
    // One source saying "moved from g5 to a100" is still a change.
    let mut kg = Kg { facts: vec![] };
    assert_eq!(kg.add("s1", None, json!([gpu("g5", json!({})), gpu("a100", json!({ "change": true }))])), ["g5:SUPERSEDED", "a100:ACTIVE"]);
}

#[test]
fn plans_and_the_past_do_not_change_what_holds_now() {
    let mut kg = Kg { facts: vec![] };
    assert_eq!(kg.add("s1", None, json!([gpu("g4dn", json!({ "state": "past" }))])), ["g4dn:HISTORICAL"]);
    assert_eq!(kg.add("s2", None, json!([gpu("g5", json!({ "state": "current" }))])), ["g4dn:HISTORICAL", "g5:ACTIVE"]);
    // Even a plan worded as a change ("will move to").
    let planned = json!([gpu("g6e", json!({ "state": "planned", "change": true }))]);
    assert_eq!(kg.add("s3", None, planned), ["g4dn:HISTORICAL", "g5:ACTIVE", "g6e:PLANNED"]);
    // Planning what already holds changes nothing.
    assert_eq!(kg.add("s4", None, json!([gpu("g5", json!({ "state": "planned" }))])), ["g4dn:HISTORICAL", "g5:ACTIVE", "g6e:PLANNED"]);
    // Once the plan is stated as true, it replaces the old value without having to say "moved".
    assert_eq!(kg.add("s5", None, json!([gpu("g6e", json!({}))])), ["g4dn:HISTORICAL", "g5:SUPERSEDED", "g6e:ACTIVE"]);
    // Learned later that a value belongs to an earlier stage.
    assert_eq!(kg.add("s6", None, json!([gpu("g6e", json!({ "state": "past" }))])), ["g4dn:HISTORICAL", "g5:SUPERSEDED", "g6e:HISTORICAL"]);
}

#[test]
fn a_dropped_plan_becomes_history() {
    let mut kg = Kg { facts: vec![] };
    kg.add("s1", None, json!([gpu("g6e", json!({ "state": "planned" }))]));
    assert_eq!(kg.add("s2", Some("s1"), json!([])), ["g6e:HISTORICAL"]);
}
