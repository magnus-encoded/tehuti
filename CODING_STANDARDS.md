# Coding standards

Reviewers apply these. Lints, `scripts/prose-lint` and `scripts/comment-lint` enforce the mechanical rules; this file holds the judgement calls.

## Where meaning lives

| Kind of knowledge | Home |
| --- | --- |
| What the code does | The code: names, types, small functions |
| Why a design was chosen | An ADR in `docs/adr/` or `crates/<context>/docs/adr/` |
| How it behaves | Tests, named for the behaviour they pin |
| How it changed | Git history |

- Names carry the semantics. A long, exact name beats a short name plus a comment.
- Comments are rare and short: a fact the code cannot express, such as an external constraint, with a link to its source. See [docs/agents/comments.md](docs/agents/comments.md).
- Every text in the repo describes the present. Change history stays in git.
- Domain terms match the context's `GLOSSARY.md`.

## Prose

Applies to code, docs, issues, commits and PRs.

- Plain, direct sentences. State the claim itself.
- Commas, colons or parentheses for asides.
- Concrete verbs and nouns over business vocabulary.

## Issues

One concrete desired change per issue: the observable behaviour after the change, and how to check it is done.

Acceptance tests drive the entry point a user or client meets (pad button, speech transcript, key, protocol message or driver command) and observe the result there. Tests that feed the changed module directly may exist, but never count as acceptance checks.

## Pull requests

`Closes #N`, then one to three sentences on how the change answers that issue. CI caps the body at 120 words; run `scripts/pr-body <body-file>` (and `scripts/prose-lint <body-file>`) before opening or editing a PR.

In a FoundryKit run, the `summary` the agent returns becomes the PR's `## What changed & why` section, so it follows the same one-to-three-sentence rule.

The `long-pr-body` label lifts the word and sentence limits for one PR, such as a FoundryKit draft whose summary ran long. The issue reference and prose-lint still apply.

Every ADR change needs owner signoff. The owner applies the `adr-accepted` label to the PR after deciding; CI checks the label and verifies the owner applied it. ADR-only PRs may omit an issue reference when this signoff is present. PRs that also change other files still need an issue reference.

## Robustness of the core

The core keeps running whatever plugins, clients, devices or input do.

- Every fallible operation returns a `Result` and the caller decides. Panics are a bug.
- Input from outside the process (plugin messages, Wayland clients, devices, config files) is validated at the boundary into types that cannot hold invalid states.
- Failures in one plugin, client or device are contained to it, logged, and recovered from.
- `unsafe` needs an ADR and a `// SAFETY:` comment per block.
- Lint exceptions are `#[expect(lint, reason = "...")]` at the narrowest scope.

## Tests

A test states a rule about behaviour. It never computes its expected value by copying the implementation's logic.

- A property asserts a law over generated inputs, such as "a consumed event never reaches a later layer". A state-machine test may compare against a small reference model that is simpler than the code; a copy of the code is not a model.
- A test of a script or workflow step runs the step on inputs that pass and inputs that fail. Asserting the step's source text is a copy of the implementation.
- Properties of the core step generate the configuration as well as the events, so they hold for every context, mapping or plugin set, not one fixture.
- Tests go through public seams. They never reach into private state, mock internal modules or assert on call order between internal functions.
- Every documented promise has an automated test, except where a spec or ADR says it is checked by hand.
- No test needs a real device, uinput, display or microphone. Core tests drive the pure step with generated events; compositor tests use the synthetic pad.
- CI checks that a PR's new or edited tests fail without its source change: `scripts/check-red-test` restores the base version of the changed `crates/*/src` files (keeping the PR's inline test modules) and runs those tests; at least one must fail. A base that does not build counts as red when every compiler error (read from cargo's JSON diagnostics) is a missing-item code such as E0432, E0433, E0425, E0599, E0609, E0559, E0560, E0412 or E0061 and points into a test file or inline test module the PR changed; any other build error is inconclusive and fails the job unless the PR has the `red-test-build-ok` label (the manual override) and the body gives the reason. A fix only in a newly added source file also fails the job. Label a PR `no-red-test` to skip the job (docs, refactors).
- An existing test stays, with every assertion it has. `scripts/check-kept-tests` fails a change that removes, ignores or thins one, unless a commit message has the line `Changed-test: NAME: REASON`. The reviewer judges each reason, and reads each edited test the check lists.
- Mutation testing measures this: a surviving mutant is a missing test.

## Separable concerns

Tehuti is built so that a part can be swapped out: another window manager or compositor, such as niri, in place of ours, or another shell, input method or speech engine.

- When a change touches a function, ask whether it belongs to a different concern than the file it sits in: display and compositing, window management, interaction policy, desktop shell, text entry, or session integration.
- If it does and the move is small, make it in the same PR as its own commit. If it is large, open an issue and leave the code where it is.
- A concern depends on another only through a named interface: a type or a protocol message, never a shared field or a call into its internals.
- Do not refactor for its own sake, and do not move code in an unrelated PR beyond what the touched function needs.

## UI and settings

- Settings pages are realtime: a page draws at once from state Tehuti already holds. Anything from an outside source (network peers, PipeWire, AudioRelay, Tailscale, slow device probes) arrives later as an added tile at the end of its row, never as a wait, a spinner or a moved focus.

## Review findings

- A finding about a leak, a stale entry or an invalid state must name the structure that makes it unrepresentable: an owner with the same lifetime, a weak back-reference, or a type that cannot hold the bad combination. Pruning or cleanup code is the fallback only.
