# Who has the pad

The diagram shows who has the pad while one window is a game whose context sets `passthrough = true` and `virtual = true`, and another window is an ordinary application. An event that has no arrow from a state changes nothing there, except for the events named below the diagram.

| State | Who gets a button |
| --- | --- |
| `game`, `focus_gap` | the game |
| `taken_back`, `other_window`, and the columns level with a window in focus | Tehuti, by the context of the focused window |
| `no_window`, `no_window_columns`, `menu`, `command_list` | nobody but Tehuti itself |

```mermaid
stateDiagram-v2
    [*] --> game
    game --> other_window: other window gets focus
    game --> focus_gap: focus leaves every window
    game --> taken_back: View held
    game --> game_columns: Guide tapped
    game --> menu: Guide held
    game --> command_list: command list asked for
    game --> other_window: game window goes
    taken_back --> other_window: other window gets focus
    taken_back --> no_window: focus leaves every window
    taken_back --> game: View held
    taken_back --> taken_back_columns: Guide tapped
    taken_back --> game: controller disconnects
    taken_back --> other_window: game window goes
    focus_gap --> game: game gets focus
    focus_gap --> other_window: other window gets focus
    focus_gap --> no_window: half a second passes
    focus_gap --> no_window: View held
    focus_gap --> no_window_columns: Guide tapped
    focus_gap --> no_window: game window goes
    other_window --> game: game gets focus
    other_window --> no_window: focus leaves every window
    other_window --> other_columns: Guide tapped
    no_window --> game: game gets focus
    no_window --> other_window: other window gets focus
    no_window --> no_window_columns: Guide tapped
    game_columns --> other_columns: other window gets focus
    game_columns --> no_window_columns: focus leaves every window
    game_columns --> taken_back_columns: View held
    game_columns --> game: Guide tapped
    game_columns --> other_columns: game window goes
    taken_back_columns --> other_columns: other window gets focus
    taken_back_columns --> no_window_columns: focus leaves every window
    taken_back_columns --> game_columns: View held
    taken_back_columns --> taken_back: Guide tapped
    taken_back_columns --> game_columns: controller disconnects
    taken_back_columns --> other_columns: game window goes
    other_columns --> game_columns: game gets focus
    other_columns --> no_window_columns: focus leaves every window
    other_columns --> other_window: Guide tapped
    no_window_columns --> game_columns: game gets focus
    no_window_columns --> other_columns: other window gets focus
    no_window_columns --> no_window: Guide tapped
    menu --> game: Guide tapped
    menu --> game: Guide held
    menu --> game: B pressed
    menu --> game: controller disconnects
    command_list --> game: B pressed
    command_list --> game_columns: Guide tapped
    command_list --> menu: Guide held
```

The states that end in `columns` are the columns level. The diagram leaves out three things: the system menu and the command list opened over anything but the game, changes of focus and the end of the game while one of them is open, and the mouse mode that two quick taps on View start outside the game. Guide itself never gets to the game. In `focus_gap` the game keeps the pad for half a second. A hold on View takes that half second, and a tap on Guide counts here with the four seconds in which a second button can follow it, so after either of them no window has the pad.

The table behind the diagram is in `crates/compositor/tests/pad_handover/mod.rs`. Its tests play random orders of the events against the compositor and compare every step.
