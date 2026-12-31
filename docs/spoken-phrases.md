# The life of a spoken phrase

The diagram shows what happens to one phrase from the press of the talk button to its end. An event that has no arrow from a state changes nothing there.

```mermaid
stateDiagram-v2
    [*] --> recording: talk button pressed
    recording --> too_short: released within 300 ms
    recording --> writing: released
    recording --> dropped: focus moves
    writing --> ran: text is a command
    writing --> held: text is no command
    writing --> failed: writing failed
    writing --> dropped: talk button pressed
    writing --> dropped: focus moves
    held --> ran: model picks a command
    held --> unmatched: model declines
    held --> unmatched: model does not answer in time
    held --> unmatched: a newer phrase comes in
    held --> unmatched: talk button pressed
    held --> unmatched: focus moves
    held --> unmatched: session ends
    ran --> [*]
    unmatched --> [*]
    too_short --> [*]
    failed --> [*]
    dropped --> [*]
```

- `held`: the text names no command and waits for the language model. Only a session with the model switched on holds a phrase; without it the phrase goes straight to `unmatched`.
- `ran` and `unmatched` each write one line in the activity log. The other ends write none.
- `too_short` and `failed` show a notice.
- A press ends the phrase before it and starts the next one.

The table behind the diagram is `TABLE` in `crates/compositor/tests/phrase_life.rs`. The tests there play random orders of these events on the real desktop and compare every step with the table. They also fail when the diagram differs from it.
