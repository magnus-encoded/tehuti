# Protocol glossary

| Term | Meaning |
| --- | --- |
| Event | Input that reaches the core, such as `button` (name, pressed or released) and `focus` (application id and title). |
| Action | What the core asks its edges to do, such as `key` (a key tap to the focused client). |
| Button name | A controller button named by position: South, East, North, West for the face buttons. South is A on an Xbox pad. LeftTrigger and RightTrigger are the analogue triggers, pressed past a threshold. Paddle1 to Paddle4 are back paddles, written `paddle_1` to `paddle_4`; only some pads have them. |
| Context | A set of input mappings for one application id, optionally narrowed to one exact window title. |
| Active context | The context selected for the focused window's application id, or none when no context matches. |
| Fallback | The final routing layer, which discards input that earlier layers do not consume. |
| Global layer | The fixed first routing layer, which consumes South presses and sends Enter in every application, unless the active context maps South. |
| Held key | A key a `hold = true` button mapping keeps down until the button's release, sent as the core-only `key_down` and `key_up` actions. |
| Tick | Internal clock data carrying elapsed time into the core. It must never cross the plugin wire. |
| Quit | The action that asks the compositor to release input and stop its event loop. |
| Escape chord | Holding Guide and Start together for three seconds to emit one Quit. It consumes all Guide presses and releases before routing; releasing either button early cancels the hold. A Guide tap under 500 ms switches the focus level; holding Guide for 500 ms opens the system menu. |
| Speech | Validated transcription text routed to the focused context or subscribed plugin. |
| Record | The Share button, KEY_RECORD, the default push-to-talk button. An app can choose other buttons with `push_to_talk`. Its `pad.record_action` requires `force = true` and an explicit alternative without Record; Record then taps the action once per press. The press keeps its owner across focus changes. |
| Notice | A core action displaying unmatched speech feedback without changing focus. |
| Unmatched speech | A transcript with no phrase mapping. A context may opt into typing it with a trailing space through `unmatched_speech = "type"`; a focused single-line text field that is not a terminal gets it without the space and final punctuation. |
| Fuzzy speech match | An opt-in match by a folded Norwegian spelling key when no exact phrase matches, with a unique action above the similarity threshold. |
| Folded phrase match | A match tried once no exact phrase matches anywhere: numbers 0 to 20 written as digits count as their words (not with a leading zero), digits glued to letters split off, and word breaks and hyphens drop, so "bay-3", "bay3" and "Bay three" agree. |
| Plural phrase match | A match tried after every folded match: a trailing plural "s" on the last word of the transcript is added or removed, when that word's shorter form has at least four letters and every word before it is equal after folding. |
| Folds alike | Two distinct phrases in one context with the same folded form. The context still loads; both keep their exact forms, neither is reachable folded, and the load logs one warning naming both. |
