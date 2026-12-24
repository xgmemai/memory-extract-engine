// The engine through its Node API, as the server calls it. Build first: npm run build.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import test from "node:test";

const require = createRequire(import.meta.url);
const E = require("../index.js");

const AT = "2026-12-09T10:00:00.000Z";
const source = (id, o = {}) => ({ sourceId: id, observedAt: AT, supersedesId: null, ...o });
const claim = (o = {}) => ({
  subject: "Dental AI", predicate: "uses_gpu_instance", object: "G6e", objectIsEntity: false, scope: "production", cardinality: "one",
  validFrom: null, change: false, confidence: 0.9, importance: 8, evidence: null, chunk: 0, ...o,
});
const extraction = (claims, entities = [{ name: "Dental AI", type: "PROJECT", aliases: [] }], mentions = []) => ({ entities, claims, mentions });
const chunks = (sid) => [{ chunkId: E.chunkId(sid, 0), idx: 0 }];
const existingFact = (claims) => [{ factId: "fct_1", entityId: "ent_1", predicate: "uses_gpu_instance", scopeKey: "production", cardinality: "one", claims }];
const cand = [{ entityId: "ent_1", canonicalName: "Dental AI", normalizedName: "dental ai", entityType: "PROJECT", aliases: ["dentai"] }];
const old = (o = {}) => ({ claimId: "clm_old", valueText: "G6e", valueNorm: "g6e", status: "ACTIVE", validFrom: null, confidence: 0.9, sourceIds: ["s0"], ...o });
const statusOf = (p, id) => p.statuses.find((s) => s.claimId === id)?.status;
const run = (claims, o = {}) =>
  E.plan({ source: source("s1", o.source), chunks: chunks("s1"), extraction: extraction(claims, o.entities), candidates: o.candidates ?? cand, facts: o.facts ?? [], revisedClaims: o.revised });

test("text: normalization, ids, safe full-text queries", () => {
  assert.equal(E.normalizeName("  The “Payments  Service”. "), "payments service");
  assert.equal(E.stableId("ent", ["a", "b"]), E.stableId("ent", ["a", "b"]));
  assert.notEqual(E.stableId("ent", ["a", "b"]), E.stableId("ent", ["ab", ""]));
  assert.deepEqual(E.terms("What is the floor_value?"), ["floor_value"]);
  assert.equal(E.jaccard(["a", "b"], ["b", "c"]), 1 / 3);
  assert.equal(E.fulltextQuery(`what is the "floor" (@xy | yy*) -z?`), "floor | xy | yy");
  assert.equal(E.fulltextQuery("the of and"), null);
});

test("extractor: chunks, identifiers and prompts", () => {
  const content = "The floor is FLASHMEMORY_MIN_SIMILARITY in src/memories.ts; see `embedMemory` and memory_chunks. Not a password_hash_value… nor `two words`.";
  const p = E.prepare({ title: "Search floor", content, knownPredicates: ["uses_database", "Not A Predicate"] });
  assert.equal(p.version, E.extractionVersion());
  assert.deepEqual(p.chunks, [{ idx: 0, text: content }]);
  const by = Object.fromEntries(p.mentions.map((x) => [x.name, x.type]));
  assert.equal(by["FLASHMEMORY_MIN_SIMILARITY"], "CONFIG");
  assert.equal(by["src/memories.ts"], "FILE");
  assert.equal(by["embedMemory"], "CODE");
  assert.equal(by["memory_chunks"], "CODE");
  assert.ok(!("two words" in by));
  assert.equal(p.prompts.length, 1);
  assert.ok(p.prompts[0].system.endsWith("(reuse one when it fits): uses_database"));
  assert.ok(p.prompts[0].user.includes(content));
  assert.deepEqual(E.prepare({ title: "t", content, llm: false }).prompts, []);
  const long = Array.from({ length: 60 }, (_, i) => `Line ${i} says something specific about module_${i}.`).join("\n");
  assert.ok(E.prepare({ title: "t", content: long }).chunks.length > 1);
  assert.equal(E.prepare({ title: "t", content: "x".repeat(65_000) }).prompts.length, 3, "one call per 30k window");
});

test("extractor: model output is validated against the source", () => {
  const { chunks: cs } = E.prepare({ title: "t", content: "Dental AI runs on G6e instances in production since 2026-12-01.", llm: false });
  const reply = `Here you go: ${JSON.stringify({
    entities: [{ name: "Dental AI", type: "project", aliases: ["DentAI", "Dental AI"] }, { name: "G6e", type: "weird-type" }, { name: "" }],
    claims: [
      { subject: "Dental AI", predicate: "Uses GPU instance", object: "G6e", object_is_entity: "true", scope: "Production", valid_from: "2026-12-01", change: "false", confidence: "0.9", importance: 9.4, evidence: "runs on G6e instances" },
      { subject: "Dental AI", predicate: "region", object: "eu-west-1", confidence: 0.9, evidence: "this quote is not in the source" },
      { subject: "Unknown thing", predicate: "x", object: "y" },
      { subject: "Dental AI", predicate: "when", object: "x", valid_from: "next tuesday-ish" },
    ],
  })} hope that helps`;
  const r = E.parse({ replies: [reply], chunks: cs });
  assert.deepEqual(r.entities.map((e) => [e.name, e.type]), [["Dental AI", "PROJECT"], ["G6e", "OTHER"]]);
  assert.deepEqual(r.entities[0].aliases, ["DentAI"]);
  assert.equal(r.claims.length, 3, "claim about an unlisted subject is dropped");
  const [a, b, c] = r.claims;
  assert.equal(a.predicate, "uses_gpu_instance");
  assert.equal(a.scope, "production");
  assert.equal(a.objectIsEntity, true);
  assert.equal(a.change, false, '"false" is false');
  assert.equal(a.validFrom, "2026-12-01T00:00:00.000Z");
  assert.equal(a.importance, 9);
  assert.equal(a.evidence, "runs on G6e instances");
  assert.equal(b.evidence, null, "invented quote dropped");
  assert.equal(b.confidence, 0.72, "and confidence lowered");
  assert.equal(c.validFrom, null, "unparseable date dropped");
  assert.deepEqual(E.parse({ replies: ["no json"], chunks: cs }), { entities: [], claims: [] });
  // several windows merge: entities by name, aliases unioned
  const two = E.parse({ replies: [JSON.stringify({ entities: [{ name: "A", type: "SERVICE", aliases: ["x"] }] }), JSON.stringify({ entities: [{ name: "a", type: "CODE", aliases: ["y"] }] })], chunks: cs });
  assert.deepEqual(two.entities, [{ name: "A", type: "SERVICE", aliases: ["x", "y"] }]);
});

test("reconcile: entity resolution is exact first, fuzzy only when unambiguous", () => {
  const cands = [
    { entityId: "e1", canonicalName: "Payments Service", normalizedName: "payments service", entityType: "SERVICE", aliases: ["payments-svc"] },
    { entityId: "e2", canonicalName: "Billing Service", normalizedName: "billing service", entityType: "SERVICE", aliases: [] },
    { entityId: "e3", canonicalName: "memory_chunks", normalizedName: "memory_chunks", entityType: "CODE", aliases: [] },
  ];
  const resolve = (entities, mentions = []) => E.resolveEntities({ extraction: extraction([], entities, mentions), candidates: cands });
  const one = (e, m) => resolve(e ? [e] : [], m ? [m] : [])[0];
  assert.equal(one({ name: "payments-svc", type: "SERVICE", aliases: [] }).entityId, "e1");
  const fuzzy = one({ name: "Payment Service", type: "SERVICE", aliases: [] });
  assert.equal(fuzzy.entityId, "e1");
  assert.equal(fuzzy.how, "fuzzy");
  assert.ok(fuzzy.aliases.includes("payment service"), "a learned alias is written back");
  assert.ok(one({ name: "Search Service", type: "SERVICE", aliases: [] }).isNew);
  assert.equal(one(null, { name: "memory_chunks", type: "CODE", chunks: [0] }).entityId, "e3");
  assert.ok(one(null, { name: "memory_chunk", type: "CODE", chunks: [0] }).isNew, "identifiers never fuzzy-match");
  assert.deepEqual(E.lookupNames(extraction([], [{ name: "The A", type: "CODE", aliases: ["b", ""] }], [{ name: "c_d", type: "CODE", chunks: [0] }])), ["a", "b", "c_d"]);
});

test("reconcile: first claim is created, active", () => {
  const p = run([claim()], { candidates: [] });
  assert.equal(p.claims.length, 1);
  assert.equal(p.decisions[0].action, "create");
  assert.equal(statusOf(p, p.claims[0].claimId), "ACTIVE");
  assert.equal(p.facts[0].scopeKey, "production");
});

test("reconcile: same value is reinforced, not duplicated", () => {
  const p = run([claim({ object: "g6e." })], { facts: existingFact([old()]) });
  assert.equal(p.claims[0].claimId, "clm_old");
  assert.equal(p.decisions[0].action, "reinforce");
  assert.equal(p.supports[0].sourceId, "s1");
  assert.equal(statusOf(p, "clm_old"), "ACTIVE");
});

test("reconcile: later valid time supersedes, history is kept", () => {
  const p = run([claim({ object: "A100", validFrom: "2026-12-01T00:00:00.000Z" })], { facts: existingFact([old({ validFrom: "2026-01-01T00:00:00.000Z" })]) });
  const neu = p.claims[0].claimId;
  assert.notEqual(neu, "clm_old");
  assert.equal(statusOf(p, neu), "ACTIVE");
  assert.equal(statusOf(p, "clm_old"), "SUPERSEDED");
  assert.equal(p.statuses.find((s) => s.claimId === "clm_old").validUntil, "2026-12-01T00:00:00.000Z");
  assert.deepEqual(p.supersedes, [{ from: neu, to: "clm_old" }]);
});

test("reconcile: an explicit change supersedes even without dates", () => {
  const p = run([claim({ object: "A100", change: true })], { facts: existingFact([old()]) });
  assert.equal(statusOf(p, "clm_old"), "SUPERSEDED");
  assert.equal(p.decisions[0].action, "supersede");
});

test("reconcile: incompatible values at the same time are both kept, disputed", () => {
  const p = run([claim({ object: "H100" })], { facts: existingFact([old()]) });
  const neu = p.claims[0].claimId;
  assert.equal(statusOf(p, neu), "DISPUTED");
  assert.equal(statusOf(p, "clm_old"), "DISPUTED");
  assert.deepEqual(p.contradicts, [{ a: neu, b: "clm_old" }]);
});

test("reconcile: an older valid time becomes history, not current", () => {
  const p = run([claim({ object: "P3", validFrom: "2025-01-01T00:00:00.000Z" })], { facts: existingFact([old({ validFrom: "2026-01-01T00:00:00.000Z" })]) });
  assert.equal(statusOf(p, p.claims[0].claimId), "HISTORICAL");
  assert.equal(statusOf(p, "clm_old"), undefined, "current claim untouched");
  assert.deepEqual(p.supersedes, [{ from: "clm_old", to: p.claims[0].claimId }]);
});

test("reconcile: different scope or cardinality many never conflicts", () => {
  const staging = run([claim({ object: "T4", scope: "staging" })], { facts: existingFact([old()]) });
  assert.equal(staging.facts[0].scopeKey, "staging");
  assert.equal(statusOf(staging, "clm_old"), undefined);
  const many = run([claim({ predicate: "depends_on", object: "Redis", cardinality: "many" })], {
    facts: [{ factId: "fct_d", entityId: "ent_1", predicate: "depends_on", scopeKey: "", cardinality: "many", claims: [old({ claimId: "clm_pg", valueText: "Postgres", valueNorm: "postgres" })] }],
  });
  assert.equal(statusOf(many, many.claims[0].claimId), "ACTIVE");
  assert.equal(statusOf(many, "clm_pg"), undefined);
});

test("reconcile: low confidence is unverified", () => {
  const p = run([claim({ confidence: 0.3 })], { candidates: [] });
  assert.equal(statusOf(p, p.claims[0].claimId), "UNVERIFIED");
});

test("reconcile: thresholds come from the environment", () => {
  // XGMEM_* is the name before the rename; it still works, and the new name wins when both are set
  for (const env of [{ FLASHMEMORY_KG_MIN_CONFIDENCE: "0.95" }, { XGMEM_KG_MIN_CONFIDENCE: "0.95" }, { FLASHMEMORY_KG_MIN_CONFIDENCE: "0.95", XGMEM_KG_MIN_CONFIDENCE: "0.1" }]) {
    Object.assign(process.env, env);
    try {
      const p = run([claim({ confidence: 0.9 })], { candidates: [] });
      assert.equal(statusOf(p, p.claims[0].claimId), "UNVERIFIED");
    } finally {
      for (const k of Object.keys(env)) delete process.env[k];
    }
  }
});

test("reconcile: an edited memory supersedes what only its previous version said", () => {
  const facts = existingFact([old({ sourceIds: ["v1"] })]);
  const revised = [old({ sourceIds: ["v1"] }), old({ claimId: "clm_dropped", valueText: "x", valueNorm: "x", sourceIds: ["v1"] }), old({ claimId: "clm_shared", sourceIds: ["v1", "other"] })];
  const p = run([claim({ object: "A100" })], { facts, revised, source: { supersedesId: "v1" } });
  assert.equal(statusOf(p, "clm_old"), "SUPERSEDED", "the edit changed the value: newer, no dispute");
  assert.equal(statusOf(p, "clm_dropped"), "HISTORICAL", "the edit removed it");
  assert.equal(statusOf(p, "clm_shared"), undefined, "another source still says it");
});

test("reconcile: planning is deterministic (replay-safe)", () => {
  const a = run([claim({ object: "H100" })], { facts: existingFact([old()]) });
  const b = run([claim({ object: "H100" })], { facts: existingFact([old()]) });
  assert.deepEqual(a, b);
});

test("reconcile: bad input is an error, not a crash", () => {
  assert.throws(() => E.plan({}), /invalid plan input/);
});

test("retrieve: ranking formula, status weights, query names", () => {
  const now = Date.parse(AT);
  const base = { similarity: 1, graph: 1, confidence: 1, supportCount: 1, importance: 10, status: "ACTIVE", observedAt: AT, now };
  const r = E.rank(base);
  assert.ok(Math.abs(r.score - (0.45 + 0.2 + 0.15 * 0.6 + 0.1 + 0.1)) < 1e-9);
  assert.ok(E.rank({ ...base, supportCount: 3 }).C > r.C, "more sources, more evidence");
  assert.ok(E.rank({ ...base, status: "SUPERSEDED" }).score < E.rank({ ...base, status: "DISPUTED" }).score);
  assert.ok(E.rank({ ...base, observedAt: "2020-01-01T00:00:00Z" }).T < r.T, "older is less fresh");
  const n = E.queryNames("What does `FLASHMEMORY_MIN_SIMILARITY` do in the Payments Service?");
  assert.ok(n.identifiers.includes("flashmemory_min_similarity"));
  assert.ok(n.names.includes("payments service"));
});

test("retrieve: history follows supersession, then dates", () => {
  const c = (claimId, supersedes, validFrom, observedAt = AT) => ({ claimId, supersedes, validFrom, observedAt });
  // G6e had no date and was observed late; A100 (valid from Dec 1) replaced it: G6e still comes first.
  const items = [c("a100", ["g6e"], "2026-12-01T00:00:00Z"), c("h100", [], null), c("g6e", [], null, "2026-12-09T00:00:00Z")];
  assert.deepEqual(E.timelineOrder(items).map((i) => items[i].claimId), ["g6e", "a100", "h100"]);
});
