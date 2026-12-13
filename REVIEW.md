# Review instructions

## What Important means here

Also count as broken behaviour, data loss or a security problem a panic reachable in the core, outside input used before it is validated, and a failure in one plugin, client or device that escapes to the rest. Style, naming, docs and refactoring suggestions are Nits.

## Rules that must hold

- When code in the core can fail, it returns a `Result` and lets the caller decide. Reason: the core keeps running whatever plugins, clients, devices or input do. Source: [CODING_STANDARDS.md](CODING_STANDARDS.md).
- When input comes from outside the process (plugin messages, Wayland clients, devices, config files), it is validated at the boundary into types that cannot hold invalid states. Reason: invalid states must not reach the core. Source: [CODING_STANDARDS.md](CODING_STANDARDS.md).
- When a change adds an `unsafe` block, an ADR covers it and the block has a `// SAFETY:` comment. Reason: each unsafe block needs a recorded decision. Source: [CODING_STANDARDS.md](CODING_STANDARDS.md).
- When a change adds a test, it goes through public seams and needs no real device, uinput, display or microphone. Reason: tests must run anywhere and survive refactoring. Source: [CODING_STANDARDS.md](CODING_STANDARDS.md).
- When a change adds a comment or doc comment, it states a fact the code cannot express, such as an external constraint, with a link to its source; names and types carry what the code does. Reason: a comment that restates the code goes stale beside it. Source: [CODING_STANDARDS.md](CODING_STANDARDS.md), [docs/agents/comments.md](docs/agents/comments.md).
- When a change touches code holding a comment that restates the code, the change deletes it. Reason: clean up restating comments as touched code changes, without a repo-wide sweep. Source: [CODING_STANDARDS.md](CODING_STANDARDS.md), [docs/agents/comments.md](docs/agents/comments.md).
- When a change adds or edits text in the repo, the text describes the present and uses the terms of the context's `GLOSSARY.md`. Reason: change history stays in git, and one term per concept keeps code, docs and speech in step. Source: [CODING_STANDARDS.md](CODING_STANDARDS.md).
- When a change touches `docs/adr/` or `crates/*/docs/adr/`, flag it: only the owner writes ADRs. Reason: the owner accepts every hard-to-reverse decision. Source: [AGENTS.md](AGENTS.md).

## Rule files

- `AGENTS.md`
- `CODING_STANDARDS.md`
- `docs/adr/0001-correctness-first.md`

## Do not report

- Anything CI already enforces through `scripts/check`: rustfmt, clippy warnings, failing tests, prose-lint and comment-lint rules
- Any `Cargo.lock` file and the `target/` folder

## Cap the nits

Report at most 20 Nits per review.

## Word findings for the PR body

The draft quotes each finding and CI prose-lints it, so write it to the Prose rules of [CODING_STANDARDS.md](CODING_STANDARDS.md), about the code as it stands.

## Cite a file and line

Back every claim with a `file:line` in the source, not an inference from a name. A finding about a rule names the rule and links its home.
