// Records the TypeScript engine's outputs over a deterministic corpus, as fixtures for the Rust port.
const path = require("node:path");
const D = path.resolve(process.argv[2]);
const T = require(path.join(D, "knowledge/text.js"));
const X = require(path.join(D, "knowledge/extract.js"));
const R = require(path.join(D, "knowledge/reconcile.js"));
const Q = require(path.join(D, "knowledge/retrieve.js"));
const { chunk } = require(path.join(D, "embed.js"));

let seed = 12345;
const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
const pick = (a) => a[Math.floor(rnd() * a.length)];
const PIECES = [
  "The", "the", "Payments Service", "payments-service", "Postgres 17", "PostgreSQL", "G6e", "g6e.", "eu-west-1", " ", "  ", "\n", "\t",
  "src/knowledge/extract.ts", "./deploy/nginx.conf", "memories.ts", "docker-compose.yml", "XGMEM_MIN_SIMILARITY", "DATABASE_URL",
  "memory_chunks", "xg_spaces", "embedMemory", "NodeStreamableHTTPServerTransport", "`embedMemory`", "`two words`", "`a.b/c.rs`",
  "café", "Ünïcödé", "naïve", "ﬁle", "Ⅻ", "東京", "😀", "(x)", "[y]", "{z}", "<w>", "-", ".", ",", ";", ":", "!", "?", "“quoted”",
  "‘single’", "\"dq\"", "'sq'", "`bt`", "1st", "42", "a", "of", "and", "is", "uses_gpu_instance", "Uses GPU Instance!", "foo/bar/",
  "v1.2.3", "@scope/pkg/index.js", "a,b ; c : d", "x y", "﻿bom", "ΣΑΣ", "İstanbul", "ß", "x_", "_y", "A_B_", "fooBar", "FooBar",
  "Foo", "ABC", "aB", "file.TS", "README.md", "k8s", "...", "--", "the the", "THE ", "Dental AI", "DentAI", "dental-ai",
];
const randText = (n) => Array.from({ length: n }, () => pick(PIECES)).join(pick(["", " ", " ", " ", "\n", ", "]));
const strings = [
  "", " ", "The", "the ", "  The “Payments  Service”. ", "Uses GPU Instance!", "G6e.", "a , b;c :d", "what is the \"floor\" (@xy | yy*) -z?",
  "the of and", "ﬁle Ⅻ café", "ΣΑΣ ΟΔΟΣ", "x  y﻿", "--the thing--", "(the)", "the", "The The",
];
for (let i = 0; i < 400; i++) strings.push(randText(1 + Math.floor(rnd() * 12)));

const out = { text: [], pairs: [], chunk: [], lexical: [], queryNames: [], parse: [], plan: [], rank: [], timeline: [], compare: [], match: [], resolve: [] };

for (const s of strings)
  out.text.push({
    s,
    normalizeName: T.normalizeName(s),
    normalizePredicate: T.normalizePredicate(s),
    normalizeValue: T.normalizeValue(s),
    slug: T.slug(s),
    terms: T.terms(s),
    fulltextQuery: T.fulltextQuery(s),
    fulltextQuery3: T.fulltextQuery(s, 3),
    stableId: T.stableId("ent", s, "x"),
    sha256: T.sha256(s),
  });
for (let i = 0; i < 400; i++) {
  const a = pick(strings), b = rnd() < 0.3 ? a.toUpperCase() : pick(strings);
  out.pairs.push({ a, b, nameSimilarity: T.nameSimilarity(a, b), jaccard: T.jaccard(T.terms(a), T.terms(b)) });
}

// chunking and lexical mentions, with long documents
const docs = [];
for (let i = 0; i < 60; i++) docs.push({ title: randText(3), content: randText(Math.floor(rnd() * (i < 40 ? 60 : 900))) });
docs.push({ title: "t", content: Array.from({ length: 60 }, (_, i) => `Line ${i} says something specific about module_${i}.`).join("\n") });
docs.push({ title: "Search floor", content: "The floor is XGMEM_MIN_SIMILARITY in src/memories.ts; see `embedMemory` and memory_chunks. Not a password_hash_value… nor `two words`." });
for (const d of docs) {
  out.chunk.push({ content: d.content, chunks: chunk(d.content) });
  out.lexical.push({ ...d, mentions: X.lexicalMentions(d, X.chunkSource(d)) });
}
for (const s of strings.slice(0, 200)) out.queryNames.push({ s, ...Q.queryNames(s) });

// model replies
const content = "Dental AI runs on G6e instances in production since 2026-12-01. The Payments Service uses Postgres 17; it moved from MySQL.";
const cs = X.chunkSource({ title: "t", content });
const vals = [true, false, "true", "TRUE ", "yes", "no", "false", 1, 0, null, "0.9", "", " 7 ", "abc", [], [3], {}, 9.4, 11, -1, 0.5, 1.5, "2026-12-01", "2026-12", "2026", "2026-12-01T10:20:30Z", "2026-12-01T10:20:30.5+02:00", "next tuesday", "1800-01-01", "Production", "  ", "x".repeat(70), "one", "many", "MANY", "project", "weird", "Service", ["a", "b"], ["a", ""], ["DentAI", "Dental AI"], Array(11).fill("q"), "runs on G6e instances", "RUNS   on g6e", "not in source", "it moved from MySQL", "Payments Service", "G6e", "Dental AI", "dental ai", undefined];
const ents = () => Array.from({ length: Math.floor(rnd() * 6) }, () => {
  const e = { name: pick(["Dental AI", "dental ai", "The Dental AI", "G6e", "Payments Service", "Postgres 17", "MySQL", "", "  ", 5, null, "x".repeat(130)]) };
  if (rnd() < 0.8) e.type = pick(vals);
  if (rnd() < 0.6) e.aliases = pick(vals);
  return e;
});
const keys = ["subject", "predicate", "object", "object_is_entity", "scope", "cardinality", "valid_from", "change", "confidence", "importance", "evidence"];
const cls = () => Array.from({ length: Math.floor(rnd() * 8) }, () => {
  const c = { subject: pick(["Dental AI", "dental ai", "G6e", "Payments Service", "Nothing", 3]), predicate: pick(["Uses GPU instance", "uses_database", "", "  x  ", "MOVED-FROM"]), object: pick(["G6e", "Postgres 17", "MySQL", "Payments Service", "", 7]) };
  for (const k of keys.slice(3)) if (rnd() < 0.7) c[k] = pick(vals);
  return c;
});
const replies = ["no json", "", "[]", "{}", "{\"entities\": 3}", "prefix {\"entities\":[{\"name\":\"A\"}],\"claims\":[{\"subject\":\"A\",\"predicate\":\"p\",\"object\":\"o\"}]} suffix", "{broken", "{\"a\":1}]"];
for (let i = 0; i < 250; i++) replies.push((rnd() < 0.5 ? "Here: " : "") + JSON.stringify({ entities: ents(), claims: cls() }) + (rnd() < 0.5 ? " done" : ""));
const big = { entities: Array.from({ length: 50 }, (_, i) => ({ name: `E${i % 45}`, type: "SERVICE", aliases: [`e${i}`] })), claims: Array.from({ length: 70 }, (_, i) => ({ subject: `E${i % 45}`, predicate: "p", object: `o${i}` })) };
replies.push(JSON.stringify(big));
for (const reply of replies) out.parse.push({ reply, chunks: cs, result: X.parseKnowledge(reply, cs) });

// reconciliation: random small worlds
const AT = "2026-12-09T10:00:00.000Z";
const statuses = ["ACTIVE", "SUPERSEDED", "DISPUTED", "RETRACTED", "HISTORICAL", "UNVERIFIED"];
const dates = [null, null, "2025-01-01T00:00:00.000Z", "2026-06-01T00:00:00.000Z", "2026-12-01T00:00:00.000Z"];
const names = ["Dental AI", "Dental A.I.", "Payments Service", "Payment Service", "Postgres", "memory_chunks", "memory_chunk", "G6e"];
const types = ["PROJECT", "SERVICE", "TECHNOLOGY", "CODE"];
const values = ["G6e", "g6e.", "G6E instances", "P5", "Postgres 17", "Postgres 16", "eu-west-1", "us-east-1", "MySQL", "Payments Service"];
for (let i = 0; i < 300; i++) {
  const candidates = Array.from({ length: Math.floor(rnd() * 4) }, (_, k) => {
    const n = pick(names);
    return { entityId: `ent_${k}`, canonicalName: n, normalizedName: T.normalizeName(n), entityType: pick(types), aliases: rnd() < 0.4 ? [T.normalizeName(pick(names))] : [] };
  });
  const facts = candidates.flatMap((c, k) =>
    rnd() < 0.7
      ? [{ factId: `fct_${k}`, entityId: c.entityId, predicate: pick(["uses_gpu_instance", "uses_database", "gpu_instance", "region"]), scopeKey: pick(["", "production", "staging"]), cardinality: pick(["one", "one", "many"]),
          claims: Array.from({ length: Math.floor(rnd() * 3) }, (_, j) => { const v = pick(values); return { claimId: `clm_${k}_${j}`, valueText: v, valueNorm: T.normalizeValue(v), status: pick(statuses), validFrom: pick(dates), confidence: pick([0.3, 0.6, 0.9]), sourceIds: [pick(["s0", "s9", "s1"])] }; }) }]
      : []
  );
  const entities = Array.from({ length: 1 + Math.floor(rnd() * 3) }, () => ({ name: pick(names), type: pick(types), aliases: rnd() < 0.3 ? [pick(names)] : [] }));
  const claims = Array.from({ length: Math.floor(rnd() * 5) }, () => ({
    subject: pick(entities).name, predicate: pick(["uses_gpu_instance", "uses_database", "gpu_instance", "region"]), object: pick(values),
    objectIsEntity: rnd() < 0.2, scope: pick([null, "production", "staging"]), cardinality: pick(["one", "many"]), validFrom: pick(dates),
    change: rnd() < 0.2, confidence: pick([0.3, 0.6, 0.9]), importance: pick([3, 7, 9]), evidence: pick([null, "quote"]), chunk: pick([0, 1, 5]),
  }));
  const mentions = Array.from({ length: Math.floor(rnd() * 3) }, () => ({ name: pick(names), type: "CODE", chunks: [pick([0, 1, 3])] }));
  const extraction = { version: 1, model: "m", entities, claims, mentions };
  const sourceId = pick(["s1", "s2"]);
  const source = { sourceId, memoryId: null, title: "t", kind: "note", context: null, origin: null, observedAt: AT, supersedesId: pick([null, "s0", "s9"]), contentHash: "h" };
  const chunks = [{ chunkId: R.chunkIdOf(sourceId, 0), idx: 0, text: "a", embedding: null }, { chunkId: R.chunkIdOf(sourceId, 1), idx: 1, text: "b", embedding: [0.1] }];
  const revisedClaims = rnd() < 0.5 ? facts.flatMap((f) => f.claims).filter(() => rnd() < 0.5) : [];
  const thresholds = { entityMatch: 0.9, factMatch: 0.75, valueMatch: 0.88, minConfidence: 0.5 };
  const args = { source, chunks, extraction, candidates, facts, revisedClaims, thresholds };
  out.plan.push({ args: JSON.parse(JSON.stringify(args)), lookupNames: R.lookupNames(extraction), plan: R.plan(args) });
  out.resolve.push({ extraction, candidates, result: R.resolveEntities(extraction, candidates, thresholds).entities });
}
for (let i = 0; i < 100; i++) {
  const inc = { validFrom: pick(dates), change: rnd() < 0.3 };
  const o = { claimId: "c", valueText: "v", valueNorm: "v", status: "ACTIVE", validFrom: pick(dates), confidence: 0.9, sourceIds: pick([[], ["s0"], ["s0", "s1"], ["s0", "s0"]]) };
  const rev = pick([null, "s0", "s1"]);
  out.compare.push({ inc, o, rev, result: R.compareClaims(inc, o, rev) });
  const m = [rnd(), rnd(), rnd(), rnd()];
  out.match.push({ m, result: R.matchScore(...m) });
}
const NOW = Date.parse("2026-12-09T10:00:00.000Z");
for (let i = 0; i < 200; i++) {
  const x = { similarity: rnd() * 1.4 - 0.2, graph: rnd() * 1.2, confidence: rnd(), supportCount: Math.floor(rnd() * 5), importance: Math.floor(rnd() * 11), status: pick(statuses), observedAt: pick([null, "2026-12-09T10:00:00.000Z", "2025-12-09T10:00:00.000Z", "2020-01-01T00:00:00.000Z", "2027-01-01T00:00:00.000Z"]), now: NOW };
  out.rank.push({ x, result: Q.rank(x) });
}
for (let i = 0; i < 100; i++) {
  const n = 1 + Math.floor(rnd() * 6);
  const claims = Array.from({ length: n }, (_, k) => ({ claimId: `c${Math.floor(rnd() * 100)}_${k}`, supersedes: [], validFrom: pick(dates), observedAt: pick([AT, "2026-01-01T00:00:00.000Z"]) }));
  for (const c of claims) if (rnd() < 0.5) c.supersedes.push(pick(claims).claimId);
  out.timeline.push({ claims, order: Q.timelineOrder(claims).map((c) => c.claimId) });
}
process.stdout.write(JSON.stringify(out));
