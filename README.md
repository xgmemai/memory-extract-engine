# FlashMemory engine

The memory extractor and knowledge engine behind [FlashMemory](https://github.com/meetdhanani17/xgmem)'s
knowledge graph, in Rust. It turns text into facts, and decides which facts are new, confirmed, replaced
or in conflict. It makes no network calls and uses no database: the FlashMemory server does both.

Bugs, ideas and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md).

It is shipped to the server as a compiled Node.js addon (N-API, works on Node 20+ without rebuilding).

| Module | What it does |
| --- | --- |
| `extract` | Chunking, the lexical identifier pass, the LLM prompts (stored XOR-encoded in the binary), and validation of model replies against the source |
| `reconcile` | Entity resolution (exact, then unambiguous fuzzy), fact matching (M = .25E + .35C + .25R + .15T), claim lifecycle: reinforce, supersede, dispute, historical, source revision |
| `rank` | Query names, the ranking function R = .45S + .20G + .15C + .10I + .10T, timeline order |
| `text` | Normalization, content-derived ids, similarity, safe full-text queries |

The server makes the LLM calls itself (it owns the API key and the rate budget): `prepare` returns
the prompts, `parse` validates the replies.

## Getting started

### 1. Prerequisites

| | Linux | macOS | Windows |
| --- | --- | --- | --- |
| C toolchain (Rust's linker) | `sudo apt-get install -y build-essential` (Debian/Ubuntu) | `xcode-select --install` | Visual Studio Build Tools, "Desktop development with C++" |
| Rust 1.82+ | [rustup](https://rustup.rs) (`scripts/setup.sh` installs it) | same | `rustup-init.exe` from rustup.rs |
| Node.js 20+ | [nodejs.org](https://nodejs.org) or your package manager | same | same |

`rust-toolchain.toml` pins the stable channel with `rustfmt` and `clippy`; rustup installs them on
first use.

### 2. Set up, test, build (one command)

```bash
git clone https://github.com/xgmemai/memory-extract-engine
cd memory-extract-engine
sh scripts/setup.sh                       # installs Rust if missing, runs every test, builds
sh scripts/setup.sh --install ../xgmem    # same, then installs the build into a FlashMemory checkout
```

The result is `flashmemory-engine.<platform>-<arch>[-gnu|-musl].node`, e.g.
`flashmemory-engine.linux-x64-gnu.node`: the compiled library (a `.so`/`.dylib`/`.dll`) under the name
Node.js loads native addons by. Rust does not use Node; only `src/node.rs` (the `node` feature) adds
the N-API entry points.

### 3. Day to day

| Command | What it does |
| --- | --- |
| `cargo test` | Rust unit tests and parity tests (no Node needed) |
| `npm test` | `cargo test`, release build, then the Node API tests against the built addon |
| `npm run build` | Release build only: `cargo build --release --features node`, copied to the `.node` name |
| `node scripts/build.mjs <target>` | Build for another target after `rustup target add <target>`, e.g. `aarch64-unknown-linux-gnu` |
| `cargo fmt` / `cargo clippy --all-targets --features node -- -D warnings` | Format and lint, as CI checks them |

Edit the extraction prompt in `src/prompt.txt` (`build.rs` encodes it into the binary) and bump
`EXTRACTION_VERSION` in `src/extract.rs` when extraction output changes: the server then redoes
stored extractions instead of replaying them.

### 4. Build for the server's Docker image

The linux-x64-gnu build needs glibc 2.34+ (Debian 12 / Ubuntu 22.04 and newer). To build on the
same Debian release as the server image (`node:*-bookworm-slim`), from any OS with Docker:

```bash
docker build --output type=local,dest=out .                          # -> out/flashmemory-engine.linux-x64-gnu.node
docker build --platform linux/arm64 --output type=local,dest=out .   # -> out/flashmemory-engine.linux-arm64-gnu.node
```

### 5. Run it in FlashMemory

Put the `.node` file in `server/engine/` of the FlashMemory checkout, in one of these ways:

| | |
| --- | --- |
| Release build | `npm run engine:fetch` in `xgmem/server` (latest release, checksum verified; older checkouts also need `GITHUB_TOKEN=...`) |
| From this checkout | `sh scripts/setup.sh --install ../xgmem`, or `npm run engine:build` in `xgmem/server` |
| Docker build | `docker build --output type=local,dest=../xgmem/server/engine .` here |
| Anywhere | `FLASHMEMORY_ENGINE=/path/to/flashmemory-engine.linux-x64-gnu.node` in the server's environment |

Then start the server with `FLASHMEMORY_FALKORDB_URL` set; it logs `knowledge: building the knowledge
graph in FalkorDB`, or why the graph is off. `docker compose build` copies `server/engine/` into
the image, so put the file there first. Installing copies then renames, so a running server keeps
the file it loaded; restart it to pick up a new build.

## CI and releases

`.github/workflows/ci.yml` checks formatting (`cargo fmt --check`), lints (`cargo clippy -D warnings`,
with and without the `node` feature) and runs `npm test` on every push and pull request, then builds
the addon for linux x64/arm64 (glibc), macOS arm64/x64 and Windows x64, testing each native build.

To release, bump `version` in `Cargo.toml` and `package.json`, then tag:

```bash
git tag v0.3.0 && git push origin v0.3.0
```

The tag's workflow run publishes a GitHub release with every `.node` file and `SHA256SUMS`. Each file is also
published under its old name (`xgmem-engine.*`), which servers from before the rename download.

## Configuration

Without an engine the server runs with the knowledge graph off. The engine reads `FLASHMEMORY_KG_ENTITY_MATCH`, `FLASHMEMORY_KG_FACT_MATCH`, `FLASHMEMORY_KG_VALUE_MATCH` and
`FLASHMEMORY_KG_MIN_CONFIDENCE` from the server's environment. The old
`XGMEM_*` names still work.

`tests/fixtures/golden.json` holds the TypeScript engine's outputs (generated by
`tests/fixtures/golden.cjs`); `cargo test` checks the Rust engine against them. Known, intended
difference: V8's lenient date parser reads some non-dates as dates ("eu-west-1" -> 2001-01-01); the
engine rejects them.
