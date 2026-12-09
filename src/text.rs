//! Text helpers shared by extraction, reconciliation and retrieval. Pure and deterministic: the same
//! input always gives the same ids, so replaying an event is a no-op.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::js::{self, len16, slice16, OrderedSet};

pub fn sha256(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Stable node id: prefix + 24 hex chars of sha256 over the parts.
pub fn stable_id(prefix: &str, parts: &[&str]) -> String {
    format!("{prefix}_{}", &sha256(&parts.join("\u{241F}"))[..24])
}

fn edge_punct(c: char) -> bool {
    js::is_ws(c) || ".,;:!?()[]{}<>-".contains(c)
}

/// Lowercase, unicode-normalized (NFKC), collapsed whitespace, without surrounding punctuation or a leading "the".
pub fn normalize_name(s: &str) -> String {
    // NFKC is the identity on ASCII, and ASCII lowercasing is the full mapping there.
    let lower = if s.is_ascii() { s.to_ascii_lowercase() } else { s.nfkc().collect::<String>().to_lowercase() };
    let mut out = String::with_capacity(lower.len());
    let mut in_ws = false;
    for c in lower.chars() {
        if "\u{2018}\u{2019}\u{201C}\u{201D}\"'`".contains(c) {
            continue;
        }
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
    let core = out.trim_matches(edge_punct);
    core.strip_prefix("the ").unwrap_or(core).to_string()
}

static NON_ALNUM: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9]+").unwrap());

/// snake_case predicate: "Uses GPU instance" -> "uses_gpu_instance".
pub fn normalize_predicate(s: &str) -> String {
    let base = normalize_name(s);
    let n = NON_ALNUM.replace_all(&base, "_");
    let p = slice16(n.trim_matches('_'), 0, 80);
    if p.is_empty() {
        "related_to".into()
    } else {
        p
    }
}

static VALUE_SEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("[{ws}]*([,;:])[{ws}]*", ws = js::WS_CLASS)).unwrap());

/// Claim values compare after normalization, so "G6e." and "g6e" are the same value.
pub fn normalize_value(s: &str) -> String {
    VALUE_SEP.replace_all(&normalize_name(s), "${1} ").into_owned()
}

static NON_SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9._/-]+").unwrap());

pub fn slug(s: &str) -> String {
    let base = normalize_name(s);
    let n = NON_SLUG.replace_all(&base, "-");
    slice16(n.trim_matches('-'), 0, 120)
}

static STOP: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "a an and are as at be been but by can could did do does for from had has have how i if in into is it its me my no not of on or our should so that the their them then there these they this to too us was we were what when where which who why will with would you your"
        .split(' ')
        .collect()
});
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]+").unwrap());

/// Words for matching: lowercase letters/digits/underscores, minus stopwords. Identifiers stay whole.
pub fn terms(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    WORD.find_iter(&lower)
        .map(|m| m.as_str())
        .filter(|w| len16(w) > 1 && !STOP.contains(w))
        .map(String::from)
        .collect()
}

/// Jaccard similarity of two term sets, 0..1.
pub fn jaccard<S: AsRef<str>>(a: &[S], b: &[S]) -> f64 {
    let a: HashSet<&str> = a.iter().map(AsRef::as_ref).collect();
    let b: HashSet<&str> = b.iter().map(AsRef::as_ref).collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.iter().filter(|x| b.contains(*x)).count();
    inter as f64 / (a.len() + b.len() - inter) as f64
}

/// A name prepared for similarity: normalized UTF-16 units (capped at 200) and their terms.
#[derive(Clone, Debug)]
pub struct SimKey {
    units: Vec<u16>,
    terms: Vec<String>,
}

impl SimKey {
    pub fn new(s: &str) -> Self {
        let units: Vec<u16> = normalize_name(s).encode_utf16().take(200).collect();
        let terms = terms(&String::from_utf16_lossy(&units));
        Self { units, terms }
    }
}

/// Normalized Levenshtein similarity (max with term Jaccard), 0..1; for short strings such as names
/// (each capped at 200 UTF-16 units).
pub fn name_similarity(a: &str, b: &str) -> f64 {
    similarity(&SimKey::new(a), &SimKey::new(b))
}

pub fn similarity(a: &SimKey, b: &SimKey) -> f64 {
    let (x, y) = (&a.units, &b.units);
    if x == y {
        return 1.0;
    }
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let mut prev: Vec<usize> = (0..=y.len()).collect();
    let mut cur = vec![0; y.len() + 1];
    for i in 1..=x.len() {
        cur[0] = i;
        for j in 1..=y.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(x[i - 1] != y[j - 1]));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let lev = 1.0 - prev[y.len()] as f64 / x.len().max(y.len()) as f64;
    lev.max(jaccard(&a.terms, &b.terms))
}

/// Memoized SimKeys: reconciliation compares the same names and values many times.
#[derive(Default)]
pub struct SimCache(std::collections::HashMap<String, SimKey>);

impl SimCache {
    pub fn sim(&mut self, a: &str, b: &str) -> f64 {
        if !self.0.contains_key(a) {
            self.0.insert(a.to_string(), SimKey::new(a));
        }
        if !self.0.contains_key(b) {
            self.0.insert(b.to_string(), SimKey::new(b));
        }
        similarity(&self.0[a], &self.0[b])
    }
}

/// A RediSearch-safe full-text query for FalkorDB: plain terms OR-ed, no operators from user text.
pub fn fulltext_query(s: &str, max: usize) -> Option<String> {
    let mut set = OrderedSet::default();
    for t in terms(s) {
        set.insert(t);
    }
    let t: Vec<String> = set.into_vec().into_iter().take(max).collect();
    if t.is_empty() {
        None
    } else {
        Some(t.join(" | "))
    }
}

pub const CHUNK_CHARS: usize = 1200;
pub const OVERLAP: usize = 200;

/// Splits long text into ~CHUNK_CHARS pieces that overlap by OVERLAP, cut at a newline or space
/// when one is in the last 40% (identical to the server's embedding chunker).
pub fn chunk(text: &str) -> Vec<String> {
    let u: Vec<u16> = text.encode_utf16().collect();
    if u.len() <= CHUNK_CHARS + OVERLAP {
        return vec![text.to_string()];
    }
    let last_index_of = |c: u16, from: usize| u[..=from.min(u.len() - 1)].iter().rposition(|&x| x == c);
    let min_cut = |start: usize| (start as f64) + CHUNK_CHARS as f64 * 0.6;
    let mut out = Vec::new();
    let mut start = 0;
    while start < u.len() {
        let mut end = (start + CHUNK_CHARS).min(u.len());
        if end < u.len() {
            let nl = last_index_of(u16::from(b'\n'), end);
            let sp = last_index_of(u16::from(b' '), end);
            end = match (nl, sp) {
                (Some(n), _) if n as f64 > min_cut(start) => n,
                (_, Some(s)) if s as f64 > min_cut(start) => s,
                _ => end,
            };
        }
        out.push(String::from_utf16_lossy(&u[start..end]));
        if end >= u.len() {
            break;
        }
        start = end.saturating_sub(OVERLAP).max(start + 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert_eq!(normalize_name("  The \u{201C}Payments  Service\u{201D}. "), "payments service");
        assert_eq!(normalize_predicate("Uses GPU Instance!"), "uses_gpu_instance");
        assert_eq!(normalize_value("G6e."), "g6e");
        assert_ne!(stable_id("ent", &["a", "b"]), stable_id("ent", &["ab", ""]));
        assert_eq!(name_similarity("Postgres 17", "postgres 17"), 1.0);
        assert!(name_similarity("Postgres 17", "PostgreSQL 17") > 0.8);
        assert!(name_similarity("Payments", "Dental AI") < 0.3);
        assert_eq!(fulltext_query(r#"what is the "floor" (@xy | yy*) -z?"#, 12).as_deref(), Some("floor | xy | yy"));
        assert_eq!(fulltext_query("the of and", 12), None);
    }
}
