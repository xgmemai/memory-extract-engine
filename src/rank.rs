//! Retrieval math: query analysis, the ranking function and timeline ordering.

use std::collections::HashMap;
use std::sync::LazyLock;

use indexmap::IndexSet;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::extract::{chunks_of, lexical_mentions};
use crate::js::{self, len16};
use crate::text::normalize_name;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct QueryNames {
    pub names: Vec<String>,
    pub identifiers: Vec<String>,
}

static NAME_SPLIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}_./\-]+").unwrap());

/// Candidate names in the query: identifiers, and every 1-4 word n-gram (normalized).
pub fn query_names(text: &str) -> QueryNames {
    let identifiers: Vec<String> = lexical_mentions("", &chunks_of(text)).iter().map(|m| normalize_name(&m.name)).collect();
    let normalized = normalize_name(text);
    let words: Vec<&str> = NAME_SPLIT.split(&normalized).filter(|w| !w.is_empty()).collect();
    let mut grams: IndexSet<String> = identifiers.iter().cloned().collect();
    for n in 1..=4 {
        for w in words.windows(n) {
            grams.insert(w.join(" "));
        }
    }
    grams.insert(normalized.clone());
    QueryNames { names: grams.into_iter().filter(|g| len16(g) > 1).take(200).collect(), identifiers }
}

pub fn status_weight(status: &str) -> f64 {
    match status {
        "ACTIVE" => 1.0,
        "UNVERIFIED" => 0.7,
        "DISPUTED" => 0.6,
        "PLANNED" => 0.5,
        "HISTORICAL" => 0.25,
        "SUPERSEDED" => 0.2,
        _ => 0.0,
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RankInput {
    pub similarity: f64,
    pub graph: f64,
    pub confidence: f64,
    pub support_count: f64,
    pub importance: f64,
    pub status: String,
    pub observed_at: Option<String>,
    /// Epoch milliseconds.
    pub now: f64,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[allow(non_snake_case)]
pub struct Ranked {
    pub score: f64,
    pub S: f64,
    pub G: f64,
    pub C: f64,
    pub I: f64,
    pub T: f64,
}

/// R = 0.45 S + 0.20 G + 0.15 C + 0.10 I + 0.10 T, and its parts (each 0..1).
pub fn rank(x: &RankInput) -> Ranked {
    let s = x.similarity.clamp(0.0, 1.0);
    let g = x.graph.clamp(0.0, 1.0);
    // More independent sources -> stronger evidence: 0.6 for one, 0.8 for two, 0.9 for three ...
    let c = x.confidence.clamp(0.0, 1.0) * (0.6 + 0.4 * (1.0 - 0.5f64.powf((x.support_count - 1.0).max(0.0))));
    let i = (x.importance / 10.0).clamp(0.0, 1.0);
    let age_days = match x.observed_at.as_deref().filter(|s| !s.is_empty()) {
        Some(at) => js::parse_date(at).map_or(f64::NAN, |ms| ((x.now - ms as f64) / 86_400_000.0).max(0.0)),
        None => 365.0,
    };
    let t = status_weight(&x.status) * (0.5 + 0.5 * 2f64.powf(-age_days / 365.0));
    Ranked { score: 0.45 * s + 0.2 * g + 0.15 * c + 0.1 * i + 0.1 * t, S: s, G: g, C: c, I: i, T: t }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TimelineItem {
    pub claim_id: String,
    #[serde(default)]
    pub supersedes: Vec<String>,
    pub valid_from: Option<String>,
    pub observed_at: Option<String>,
}

/// Oldest value first, as indices into `claims`. SUPERSEDES edges decide the order (a value without
/// a stated date that was replaced still comes before its replacement); dates, then ids, break ties.
pub fn timeline_order(claims: &[TimelineItem]) -> Vec<usize> {
    let key = |i: usize| {
        let c = &claims[i];
        let date = c.valid_from.as_deref().or(c.observed_at.as_deref()).unwrap_or("");
        (date.to_string(), c.claim_id.clone())
    };
    let pos: HashMap<&str, usize> = claims.iter().enumerate().map(|(i, c)| (c.claim_id.as_str(), i)).collect();
    let mut before = vec![0usize; claims.len()]; // how many older values each one waits for
    let mut after: Vec<Vec<usize>> = vec![vec![]; claims.len()]; // older -> newer ones
    for (i, c) in claims.iter().enumerate() {
        let olders: IndexSet<&str> = c.supersedes.iter().map(String::as_str).collect();
        for o in olders {
            if let Some(&j) = pos.get(o) {
                if j != i && o != c.claim_id {
                    before[i] += 1;
                    after[j].push(i);
                }
            }
        }
    }
    let mut ready: Vec<usize> = (0..claims.len()).filter(|&i| before[i] == 0).collect();
    let mut out = Vec::with_capacity(claims.len());
    let mut done = vec![false; claims.len()];
    while !ready.is_empty() {
        ready.sort_by_key(|&i| key(i));
        let i = ready.remove(0);
        out.push(i);
        done[i] = true;
        for &n in &after[i] {
            before[n] -= 1;
            if before[n] == 0 {
                ready.push(n);
            }
        }
    }
    // a cycle (should not happen) keeps the rest in date order rather than dropping it
    let mut rest: Vec<usize> = (0..claims.len()).filter(|&i| !done[i]).collect();
    rest.sort_by_key(|&i| key(i));
    out.extend(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_follows_supersession_then_dates() {
        let at = "2026-12-09T10:00:00.000Z";
        let c = |id: &str, sup: &[&str], vf: Option<&str>, obs: &str| TimelineItem {
            claim_id: id.into(),
            supersedes: sup.iter().map(|s| s.to_string()).collect(),
            valid_from: vf.map(String::from),
            observed_at: Some(obs.into()),
        };
        let items =
            [c("a100", &["g6e"], Some("2026-12-01T00:00:00Z"), at), c("h100", &[], None, at), c("g6e", &[], None, "2026-12-09T00:00:00Z")];
        let order: Vec<&str> = timeline_order(&items).into_iter().map(|i| items[i].claim_id.as_str()).collect();
        assert_eq!(order, ["g6e", "a100", "h100"]);
    }

    #[test]
    fn ranking_formula() {
        let base = RankInput {
            similarity: 1.0,
            graph: 1.0,
            confidence: 1.0,
            support_count: 1.0,
            importance: 10.0,
            status: "ACTIVE".into(),
            observed_at: Some("2026-12-09T10:00:00.000Z".into()),
            now: 1_796_810_400_000.0,
        };
        let r = rank(&base);
        assert!((r.score - (0.45 + 0.2 + 0.15 * 0.6 + 0.1 + 0.1)).abs() < 1e-9);
        assert!(rank(&RankInput { support_count: 3.0, ..base.clone() }).C > r.C);
        let n = query_names("What does `FLASHMEMORY_MIN_SIMILARITY` do in the Payments Service?");
        assert!(n.identifiers.contains(&"flashmemory_min_similarity".to_string()));
        assert!(n.names.contains(&"payments service".to_string()));
    }
}
