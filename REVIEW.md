# Review instructions

## What Important means here

Also count as broken behaviour, data loss or a security problem: a reachable panic in the core, outside input used before validation, and a failure in one plugin, client or device that escapes to the rest. Style, naming, docs and refactoring are Nits.

## Rules that must hold

Each rule's source, with its reason, is [CODING_STANDARDS.md](CODING_STANDARDS.md) unless the rule names another.

- When code in the core can fail, it returns a `Result` and lets the caller decide.
- When input comes from outside the process, it is validated at the boundary into types that cannot hold invalid states.
- When a change adds an `unsafe` block, an ADR covers it and the block has a `// SAFETY:` comment.
- When a change adds a test, it goes through public seams and needs no real device, uinput, display or microphone.
- When a change adds a comment, it states a fact the code cannot express and links its source; a comment that restates code the change touches gets deleted. Source: [docs/agents/comments.md](docs/agents/comments.md).
- When a change adds or edits text, it describes the present and uses the terms of the context's `GLOSSARY.md`.
- When a change touches `docs/adr/` or `crates/*/docs/adr/`, flag it: only the owner writes ADRs. Source: [AGENTS.md](AGENTS.md).

## Rule files

- `AGENTS.md`
- `CODING_STANDARDS.md`
- `docs/adr/0001-correctness-first.md`

## Do not report

- Anything `scripts/check` enforces: rustfmt, clippy, failing tests, prose-lint and comment-lint
- `Cargo.lock` files and the `target/` folder

## Run single tests

CI runs the whole test suite on every pull request. To check a claim, run the one test that covers it, by package, file and name. Leave full workspace, package and lint runs to CI.

## Cap the nits

Report at most 20 Nits per review.

## Cite and word each finding

Back every claim with a `file:line`. A finding about a rule names the rule and links its home.

Word each finding to the Prose rules of [CODING_STANDARDS.md](CODING_STANDARDS.md): the PR body quotes it.
