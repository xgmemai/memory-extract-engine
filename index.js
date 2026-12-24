// The FlashMemory engine for Node: loads the compiled addon for this platform
// (flashmemory-engine.<platform>-<arch>[-gnu|-musl].node, or FLASHMEMORY_ENGINE) and gives it an object API.
const path = require("node:path");

function libc() {
  if (process.platform !== "linux") return "";
  try {
    return process.report.getReport().header.glibcVersionRuntime ? "-gnu" : "-musl";
  } catch {
    return "-gnu";
  }
}
const native = require(process.env.FLASHMEMORY_ENGINE || process.env.XGMEM_ENGINE || path.join(__dirname, `flashmemory-engine.${process.platform}-${process.arch}${libc()}.node`));
const call = (f) => (x) => JSON.parse(f(JSON.stringify(x)));
const rankMany = call(native.rankJson);

module.exports = {
  extractionVersion: native.extractionVersion,
  /** { title, content, knownPredicates?, llm? } -> { version, chunks, mentions, prompts: [{ system, user }] } */
  prepare: call(native.prepareJson),
  /** { replies, chunks } -> { entities, claims } */
  parse: call(native.parseJson),
  lookupNames: (extraction) => native.lookupNamesJson(JSON.stringify(extraction)),
  resolveEntities: call(native.resolveEntitiesJson),
  /** { source, chunks: [{ chunkId, idx }], extraction, candidates, facts, revisedClaims?, thresholds? } -> plan */
  plan: call(native.planJson),
  chunkId: native.chunkId,
  stableId: native.stableId,
  normalizeName: native.normalizeName,
  terms: native.terms,
  jaccard: native.jaccard,
  fulltextQuery: (s, max) => native.fulltextQuery(s, max) ?? null,
  queryNames: (text) => JSON.parse(native.queryNamesJson(text)),
  rank: (x) => rankMany([x])[0],
  rankMany,
  timelineOrder: (items) => native.timelineOrderJson(JSON.stringify(items)),
};
