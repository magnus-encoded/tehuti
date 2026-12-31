# The close of a window

The diagram shows what happens to one window from the close request to its end. An event that has no arrow from a state changes nothing there. While Tehuti offers an answer, the buttons of the pad pick one, so a second close and a press in the window cannot happen.

It assumes that no other question is on the screen. "Window is used" means that a press of a button reached the window. "Program known" means that Tehuti found the process behind the window, so it can offer "Force quit". A question from the application is a dialog of the window that was not open when the close was asked for.

```mermaid
stateDiagram-v2
    [*] --> open
    open --> closing: close asked for
    open --> gone: window goes
    closing --> gone: window goes
    closing --> asking: application asks a question
    closing --> open: window is used
    closing --> offer_force_quit: ten seconds pass, program known
    closing --> offer_wait: ten seconds pass, program not known
    asking --> open: question goes
    asking --> open: window is used
    asking --> gone: window goes
    offer_force_quit --> closing: Wait picked
    offer_force_quit --> gone: Force quit picked
    offer_force_quit --> asking: application asks a question
    offer_force_quit --> gone: window goes
    offer_wait --> open: Wait picked
    offer_wait --> asking: application asks a question
    offer_wait --> gone: window goes
    gone --> [*]
```

A press of "Force quit" within half a second of its appearance does nothing but show the question afresh, so a button that was on its way to the application does not end it.

The table behind the diagram is in `crates/compositor/tests/window_closing/mod.rs`. Its tests play random orders of the events against the compositor and compare every step.
