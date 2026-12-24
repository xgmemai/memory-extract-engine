# Contributing to the FlashMemory engine

Thanks for helping. You can report a bug, suggest an idea or send a change. By taking part you agree to
follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Report a bug or suggest an idea

[Open an issue](https://github.com/xgmemai/memory-extract-engine/issues/new). Search the
[existing ones](https://github.com/xgmemai/memory-extract-engine/issues) first.

For a bug, include:

- what you did, what you expected and what happened instead
- a short example text that shows the problem
- the engine version, your operating system and your Node.js or Rust version

Remove private data from examples: issues are public. Never post passwords, keys or real customer text.

**Security problems:** don't describe them in a public issue. Open an issue that only asks for a private
contact, without details, and a maintainer will reply.

Problems with the server, dashboard or plugins belong in the
[FlashMemory repository](https://github.com/meetdhanani17/xgmem/issues).

## Send a change

For anything bigger than a small fix, open an issue first so we can agree on the approach.

1. Fork the repository and create a branch from `main`.
2. Set up and check that everything passes before you start:

   ```bash
   sh scripts/setup.sh
   ```

3. Make the change. Add or update a test that fails without it.
4. Run what CI runs:

   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo clippy --all-targets --features node -- -D warnings
   npm test
   ```

5. Open a pull request to `main`. Say what changed and why, and link the issue. Keep it to one topic.

The [README](README.md) explains the modules, the build and the releases.

## Good to know

- **Same input, same output.** The server rebuilds graphs by replaying stored extractions, so
  reconciliation must not depend on the current time, randomness or map order.
- **Model replies are untrusted.** Anything read from a model's reply must be checked against the source.
- **Extraction changes** (the prompt in `src/prompt.txt`, or what extraction outputs) need a higher
  `EXTRACTION_VERSION` in `src/extract.rs`.
- **Don't edit `tests/fixtures/golden.json` just to make a test pass.** If the expected output really
  changes, explain why in the pull request.
- Maintainers make the releases; please leave version numbers alone.
