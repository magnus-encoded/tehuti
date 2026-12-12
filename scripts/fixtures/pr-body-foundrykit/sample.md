🤖 Written by an agent for @owner

> [!CAUTION]
> Draft · acceptance 2/4 · 2 open Important · needs a person

## What changed & why

Spoken phrases that match no command were typed with a trailing space and their final punctuation, so a file manager's search field searched for "photos. " and found nothing. Now, when the focused text field is single-line (the app does not mark it multiline), dictation types just the words, without the surrounding space and the final full stop, comma, question mark or similar. Multiline fields, terminals (by field purpose or a context's `terminal = true`) and windows with no active text field keep today's trailing space and punctuation.

## Review focus

- This run changed or deleted 1 existing test file, listed under Acceptance. Check that no test got weaker.

## How FoundryKit checked it

Issue: #1, body sha256:708291828848, main 3bac50c

Closes #1

`foundrykit run` built this from #1's body as it read it at the start, in attempt 1 of 3. It changes 10 files. Each run check passes on a fresh checkout of the head, `57a3362`, and fails on `main` with the head's tests copied in. The review of `57a3362` found 2 Important findings. After 0 fix rounds, 2 stay open.

## Intended behaviour

Each rests on the words of the issue's body at sha256:708291828848, as the run froze it. FoundryKit checks which words each cites, not who wrote them or whether the change respects them. The agent's words and the body's are in code spans.

<details><summary>Claims: 1 change</summary>

- Changes: `Unmatched speech typed into a focused text field that lacks the multiline content hint, outside a terminal, drops its trailing space and final punctuation ("photos." types "photos"); terminals and multiline fields keep the space and punctuation`. Basis: `Dictation into a single-line search or location field should drop the trailing space and final punctuation`

</details>

## Needs a person

1. AC3 is a manual check: run it, and record its result under Acceptance. The run left it open.
2. AC4 is a manual check: run it, and record its result under Acceptance. The run left it open.

## Open Important findings

1. `crates/core/src/dispatch/mod.rs:1271` (bug): ``Any active text field that is not a terminal and does not send the text-input `multiline` content hint now gets trimmed dictation, with no trailing space and no final punctuation. GTK's `GtkInputHints` has no multiline flag, so GTK 3 and 4 text input never sends `ContentHint::Multiline`. That covers browser textareas, plain-text editors and GTK chat composers. Dictating "Hello there." and then "How are you?" into a browser textarea typed "Hello there. How are you? " before this change; it now types "Hello thereHow are you". The shipped `dist/contexts/browser/context.toml:2` turns on `unmatched_speech = "type"`, so this hits a default setup.``
2. `crates/core/src/lib.rs:1241` (bug): `` `fit_dictation_to_field` decides that an action is unmatched speech by checking whether it equals `unmatched_speech_action(phrase)`, i.e. `Text("{phrase} ")`. A mapped, folded, plural or fuzzy mapping whose action happens to type exactly the phrase plus a space is therefore trimmed too. The PR's own decision says only `unmatched_speech = "type"` output is trimmed (`pr/description.md:141`). The same equality check already existed in `speech_falls_through` (`lib.rs:981`). ``

## Advisory review findings

From the last finished review, of `57a3362`. None blocks this draft. Fix a Nit you agree with, and decide on a Pre-existing finding apart from this change.

1. `docs/contexts.md:199` (Nit, `docs`): ``The edited paragraph says unmatched speech is typed "followed by one space" (`docs/contexts.md:193`) and then adds an exception that hinges on the multiline hint, without saying that many toolkits (GTK, browser) never send that hint. Line 199 also runs far past the paragraph's wrap width. The PR's follow-up already flags the nearby on-screen-keyboard punctuation claim as possibly stale.``
2. `crates/core/src/lib.rs:70` (Nit, `other`): `` `dictation_ending` in core `State` keeps a second copy of field state that dispatch already holds in `state.text_field` and `state.terminal_field` (`dispatch/mod.rs:1287-1288`). It is set from a separate expression at `dispatch/mod.rs:1269-1271`, and any `TextField` path that bypasses `apply_text_field` would leave it stale. A window focus change does not reset it either: only `Event::Focus` clears `dictated` (`lib.rs:106`), and the reset of `dictation_ending` relies on the compositor also sending an inactive `TextField` (`state.rs:5356`). ``
3. `crates/compositor/tests/synthetic_pad.rs:5108` (Nit, `test`): ``No test checks that `Enable` resets the multiline hint (`text_input.rs:258`) or that `focus` resets it (`text_input.rs:127-128`). If a client commits a multiline field and then enables a new field without `set_content_type`, it should go back to single-line. A regression in either reset would go unnoticed. The end-to-end test only builds a fresh client per hint.``
4. `crates/core/src/dispatch/mod.rs:126` (Nit, `rule`): ``New doc comments restate the code and link no external source, against CODING_STANDARDS.md's rule that a comment states a fact the code cannot express, with a link to its source. Examples: `/// The field's content hint allows more than one line.` (`dispatch/mod.rs:126`), the `DictationEnding` variant docs (`lib.rs:75-82`), `/// Records whether the focused text field takes one line and is no terminal's.` (`lib.rs:498`) and `/// Trims unmatched speech ...` (`lib.rs:1238`). The fact worth stating, that the hint is zwp_text_input_v3's `content_hint.multiline`, has no link to the protocol.``

## Follow-ups

- [ ] ``The `"type" = { text_after = true }` prefix rule still types its phrase with a trailing space in single-line fields; whether it should follow the same trimming needs a decision.``
- [ ] ``docs/contexts.md says on-screen-keyboard dictation into a terminal drops commas and full stops that end a word, while the keyboard test `dictation_keeps_punctuation_in_every_application` suggests punctuation is kept; the doc line may be stale (not verified).``

<details><summary>Acceptance: 2 pass · 2 open · 0 n/a</summary>

| Check | Test | `main` | `main` with the head's tests | Head | Result |
|---|---|---|---|---|---|
| AC1 | `dictation_into_a_single_line_field_drops_the_trailing_space_and_final_punctuation` | exit 1 | exit 1 | exit 0 | pass |
| AC2 | `dictation_into_a_multiline_field_keeps_the_trailing_space` | exit 1 | exit 1 | exit 0 | pass |
| AC3 | manual | | | | open: manual, for a person |
| AC4 | manual | | | | open: manual, for a person |

- [ ] AC1 `rust dictation_into_a_single_line_field_drops_the_trailing_space_and_final_punctuation`: with a focused text field that lacks the multiline content hint, the dictated phrase "photos." types "photos".

<details><summary>AC1's command: passes on the head</summary>

```text
command -v cargo >/dev/null || exit 127; out=$(XDG_RUNTIME_DIR=/tmp XKB_DEFAULT_LAYOUT=us cargo test --workspace --locked -- --exact "dictation_into_a_single_line_field_drops_the_trailing_space_and_final_punctuation" --test-threads=1 2>&1 | tee /dev/stderr); printf "%s\n" "$out" | grep -q -F -- "test dictation_into_a_single_line_field_drops_the_trailing_space_and_final_punctuation ... ok"
```

</details>

- [ ] AC2 `rust dictation_into_a_multiline_field_keeps_the_trailing_space`: with a focused multiline field, dictation still ends with a space, so the next phrase starts a new word.

<details><summary>AC2's command: passes on the head</summary>

```text
command -v cargo >/dev/null || exit 127; out=$(XDG_RUNTIME_DIR=/tmp XKB_DEFAULT_LAYOUT=us cargo test --workspace --locked -- --exact "dictation_into_a_multiline_field_keeps_the_trailing_space" --test-threads=1 2>&1 | tee /dev/stderr); printf "%s\n" "$out" | grep -q -F -- "test dictation_into_a_multiline_field_keeps_the_trailing_space ... ok"
```

</details>

- [ ] AC3 manual: dictating "photos" into a file manager's search field finds the Photos folder.

- [ ] AC4 manual: dictating "echo hello" then "world" into terminal A and into terminal B types `echo hello world`, with the space between the phrases.

The end of AC1's output on the head:

```text

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

   Doc-tests tehuti

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests tehuti_core

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests tehuti_protocol

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

The end of AC2's output on the head:

```text

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

   Doc-tests tehuti

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests tehuti_core

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests tehuti_protocol

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

Test files copied into `main`'s worktree, or deleted there, for the checks against it: `crates/compositor/tests/synthetic_pad.rs` and `crates/core/tests/single_line_dictation.rs`.
Existing test files this run changed or deleted: `crates/compositor/tests/synthetic_pad.rs` (changed).
Manual checks still open: AC3 and AC4.

</details>

<details><summary>New files: 0 outside test_files</summary>

This run adds no file outside `test_files`.

</details>

<details><summary>Decisions: 5 recorded</summary>

- ``Carry the text-input `multiline` content hint from the compositor into the core as a new `multiline` field on `dispatch::Input::TextField`, and let the core shape the text``, rejected: `Trimming the text in the compositor at delivery time, which cannot tell dictated text from a mapped text action`
- ``Trim only the action that `unmatched_speech = "type"` produces; mapped text actions and other routes pass unchanged``, rejected: `Trimming every Text action typed from speech into a single-line field`
- ``Final punctuation is any run of `.` `,` `!` `?` `;` `:` `…` at the end, and leading/trailing whitespace is trimmed too; a phrase left empty types nothing``, rejected: ``Stripping all ASCII punctuation, which would cut endings like `C++`, `50%` or a closing parenthesis``
- `With no active text-input field (key-tap delivery), keep the trailing space as today`, rejected: `Treating an absent field as single-line, which would change typing into apps that never report a field`
- ``Put the AC tests at the root of a new core test file with `#![cfg(test)]` so `--exact` finds them by bare name, and add a separate end-to-end Wayland client test in synthetic_pad.rs for the hint plumbing``, rejected: ``Wrapping them in a module as other test files do, which the AC's `--exact` name match would never select``

</details>

<details><summary>Review: 0 rounds · 2 open Important</summary>

`foundrykit run` reviewed the draft with `foundrykit review`, given the issue. Each fix round ends with a full review of the head against the default branch, given the issue, as the first is. Each output is in the run folder's `review/`.

- The first review, of `57a3362`: 2 Important findings open, 4 Nits.

</details>

<details><summary>Docs: 2 pages · 0 design docs · AGENTS.md unchanged</summary>

Markdown files this run changed: `crates/protocol/GLOSSARY.md` and `docs/contexts.md`. `REVIEW.md` on `main` lists no design doc with a Paths line, so the run names none. No run may change `AGENTS.md` or another protected path.

</details>

FoundryKit-Settings: agent opus at medium, review claude-opus-5-5 at the model's default
FoundryKit-Run: 20261212T130823Z-57d95a
