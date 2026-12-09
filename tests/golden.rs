//! Parity with the TypeScript engine this crate replaced: tests/fixtures/golden.json holds its outputs
//! over a deterministic corpus (regenerate with tests/fixtures/golden.cjs against the old build).

use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use xgmem_engine::extract::{self, Chunk};
use xgmem_engine::rank::{self, RankInput, TimelineItem};
use xgmem_engine::reconcile::{
    self, ChunkRef, EntityCandidate, ExistingClaim, ExistingFact, Extraction, PlanInput, SourceInfo, Thresholds,
};
use xgmem_engine::text;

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
        if !same(&got, &want) {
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
