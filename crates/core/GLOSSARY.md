# Core glossary

| Term | Meaning |
| --- | --- |
| Step | The pure function `step(state, event) -> (state, actions)`. It performs no I/O; time, plugin replies and effect outcomes arrive as events. The test seam of the core. |
| Dispatch | The pure function `dispatch::step(state, input) -> (state, effects)` that fixes the order of routing work for one tick, button, speech or focus input. It calls the step, the plugin step and the speech step. |
| Effect | Work dispatch asks the compositor to carry out. A query effect waits for its reply input before dispatch continues. |
| Layer | One stage of input routing. The escape chord runs first, then the columns level for shoulders, triggers and stick clicks, the global layer, held keys, the active context and the fallback; consumption stops routing. |
| Global layer | The fixed mapping that applies in every application. Confirm sends an Enter tap by default; an active context mapping of that button replaces it. |
| Tap hold | Timed synthetic key synthesis with caller-supplied monotonic time, shared modifier deadlines, re-tap gaps and focus generations. A context may set the hold time with `key_hold_ms` (1 to 1000 ms, default 40). |
| Held key | A key a `hold = true` button mapping keeps down from the button's press to its release, or until focus, a disconnect or an overlay releases it. |
| Audio source | Anything Tehuti can take audio from for speech: a Microphone or a Stream, with a key and a Presence. Sorted by where the sound comes from, not by how PipeWire lists it. |
| Microphone | An Audio source that is a local device picking up sound in the room: built-in, USB, Bluetooth or a pad headset. |
| Stream | An Audio source whose sound originates elsewhere: a phone through the relay player, a monitor or loopback of the machine's own output, a test clip or a recorded command. A loopback Stream can hear Tehuti itself, so the Input page warns before speech listens to it. |
| Presence | The lifecycle shared by Audio sources and pads: Connecting (seen, not yet usable), Present (usable now), Gone (vanished, or known only from saved settings). |
| Pad | One controller as Tehuti sees it: a Pad id, a label, a model, an Origin and a Presence. Runtime facts only; what the user chose per pad lives in settings. The OS owns pairing. |
| Pad id | The name of a Pad that stays the same across reconnects: the device's unique id when it has one, else its physical path, else its name and an index. |
| Pads | All the Pads Tehuti has seen, in first-seen order with late arrivals at the end. It gives each sighting its Pad id and tracks who is present. |
| Pad settings | What the user chose for one Pad id: on or off, and its push-to-talk button. A Pad id with none uses the defaults: on, no own button. |
| Origin | Where a Pad comes from: USB cable, Bluetooth, wireless dongle, streamed, another app's virtual device, Tehuti's own virtual pad, or unknown. The tile shows it. |
| Tile | One equal square of a settings page row (controller, microphone, resolution, refresh rate, scale, font). Rows fill from the left like windows in the columns layout; moving focus never changes a setting, confirm applies the focused tile, and a tile that arrives late joins the row end without moving focus. |
| Consumed | An event handled by a layer, with or without an action. Later layers never see it. |
| Context | A set of input mappings for one application id, optionally narrowed to one exact window title. |
| Active context | The context selected for the focused window's application id, or its nearest launcher ancestor with a context when it has none of its own. |
| Global context | The context with application id `*`. Its mapped buttons and phrases apply wherever the active context maps none; a phrase it maps beats the active context's `unmatched_speech` typing. |
| Fallback | The final routing layer, which discards input that earlier layers do not consume. |
| Pad role | A button’s interaction meaning: Confirm accepts, Back cancels or returns, and Keyboard opens text entry unless configuration chooses another button. |
| Pad family | The role positions and printed button glyphs shared by a group of controllers. |
| Overlay stack | The fixed order in which overlays take the pad and appear above lower controls. Opening an interactive overlay releases held input below it. |
| Tool word | A spoken word that opens or toggles a built-in tool (keyboard, mouse mode, what can I say). Matched in every context, passthrough included, before any plugin sees the speech; the single list is `tool_words::TOOL_WORDS`. While a tool the word opened is up, it keeps the pad even in a passthrough context. |
| Mapping ticker | An opt-in scrolling line on the bar listing the focused context's button and phrase mappings as coloured pad symbols, keycaps and icons for recognisable actions. Time moves it only while it is shown. A context can label buttons display-only with `[ticker.buttons]`; passthrough contexts never show inherited global buttons. |
| Tick | Internal clock data carrying elapsed time into the core. It must never cross the plugin wire. |
| Quit | The action that asks the compositor to release input and stop its event loop. |
| Escape chord | Holding Guide and Start together for three seconds to emit one Quit. It consumes all Guide presses and releases before routing; an early release cancels the hold. |
| Level | What shoulders, triggers and stick clicks drive. The app level (the start state) routes them to the focused app like other buttons; columns focuses columns on LB/RB, switches workspaces on LT/RT, toggles full width on LS and toggles full screen on RS. A Guide tap shorter than half a second, with Start untouched, toggles the level; the bar lists open window titles at columns level and the focused context at app level. A passthrough context gives the application the pad only at app level. Focus changes keep it. |
| Focus gap | Focus resting on no window while a passthrough window keeps the pad. For up to `FOCUS_GAP_GRACE` (half a second) the pad stays passed through; focus returning to the same window ends the gap unseen. Focus on another window, the takeback, the menu or the window closing end it at once; outlasting the grace gives the desktop the pad, and buttons held then release into nothing. |
| Virtual pad | A passthrough mode where Tehuti keeps the physical pad and copies its input to a virtual one, except presses that match a plugin's overrides; those go to the plugin. A context opts in with `virtual = true`. |
| Capture session | A core-owned speech start paired with exactly one stop, independently of sidecar I/O. |
| Secret destination | One focused surface during one focus generation; returning to the same surface creates a different destination. |
| Secret confirmation | A one-use controller approval bound to a named reference and secret destination, with a short expiry. |
| Guide preview | The Guide chord set drawn as a diamond of the four face buttons from the Guide press until `GUIDE_PREVIEW_WINDOW` (1.5 s) after its release. A face button in that time runs its chord without Guide held and closes it; after a Guide tap the chord also switches the level back, so the tap counts as the chord's Guide. A long hold opens the system menu instead, and any other button or the window running out closes it with no action. |
| Choice | A question for the pad: its entries, a kind (confirm, fixed or named) and an optional layout hint. One overlay shows every choice and ends in a pick, a cancel or, for a timed choice, an expiry. |
| Layout rule | How a Choice picks its layout when the hint does not fit: confirm is a diamond, a fixed set of up to four is a diamond, up to eight a double diamond, a named or longer set a list. |
| Slot | One button an entry of a diamond sits on. Entries fill South, East, West, North, then the d-pad down, right, left, up; a placed Choice names its slots instead. Empty slots render dim. |
| Confirmation | A yes/no Choice: yes on the Confirm button, no on Back, the other face buttons empty. Every pad confirmation uses it. |
| Quick info | An on-screen notice for time, date or battery. Voice jumps to a unit by its displayed name (`what time is it`, `date`, `battery`); context phrases override these core phrases. The `quick_info = "cycle"` pad action steps through them, and Back dismisses the notice. |

The system menu opens after holding Guide for half a second. A shorter tap
keeps switching the focus level. The menu consumes controller input before the
keyboard, mouse mode, contexts and plugins. Back or Guide closes it. Session and
power commands require confirmation with a second Confirm press.

The help overlay lists focused and global voice phrases and pad controls from the
mapping ticker data. “What can I say” is reserved for the core; no context can
override it. Confirm runs the selected runnable entry directly, and Back closes
the overlay.
