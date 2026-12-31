# The life of a spoken phrase

The diagram shows what happens to one phrase from the press of the talk button to its end. An event that has no arrow from a state changes nothing there.

It holds for a session with the language model switched on, the on-screen keyboard closed and no password field. It follows the state, the line in the activity log and the notice, not where words are typed.

```mermaid
stateDiagram-v2
    [*] --> recording: talk button pressed
    recording --> too_short: released within 300 ms
    recording --> writing: released
    recording --> dropped: focus moves
    recording --> dropped: controller disconnects
    writing --> ran: text is a command
    writing --> held: text is no command
    writing --> failed: writing failed
    writing --> dropped: talk button pressed
    writing --> dropped: focus moves
    writing --> dropped: controller disconnects
    held --> ran: model picks a command
    held --> unmatched: model is unsure
    held --> unmatched: model declines
    held --> unmatched: model does not answer in time
    held --> unmatched: a newer phrase comes in
    held --> unmatched: talk button pressed
    held --> unmatched: focus moves
    held --> unmatched: controller disconnects
    held --> unmatched: session ends
    ran --> [*]
    unmatched --> [*]
    too_short --> [*]
    failed --> [*]
    dropped --> [*]
```

- `held`: the text names no command and waits for the language model.
- `unmatched`: the text goes on as plain speech, not as a command.
- `model is unsure`: the model names a command, but is less sure than `run_from` in `crates/core/src/speech/resolver.rs`.
- `ran` and `unmatched` each write one line in the activity log. The other ends write none.
- `too_short` and `failed` show a notice. The table plays `failed` with the notice SPEECH FAILED. The speech program can also report MIC SILENT, NO MICROPHONE or RECORDER FAILED at that point.

The table behind the diagram is `TABLE` in `crates/compositor/tests/phrase_life.rs`. The tests there play random orders of these events on the real desktop and compare every step with the table. They also fail when the diagram differs from it.

Not in the table: a tap of the View button that turns the pointer on, the speech test page, a speech program that stops, a failure report while the talk button is still down, and a password field or an opened menu that cancels a phrase.
