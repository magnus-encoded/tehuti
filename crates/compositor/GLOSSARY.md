# Compositor glossary

| Term | Meaning |
| --- | --- |
| Launcher session | Owns discovered destinations, selected routes, the empty-desktop invitation and pending launch children; returns launcher views and routes for the compositor. |
| Window placement | The surface-keyed table that owns layout identities, membership, early fullscreen requests and the layout trace, and returns tiles, helper positions and focus. |
| Nested | Running as a window inside the current desktop through Smithay's winit backend. |
| Input source | Anything that yields protocol events for the core step. The evdev pad and the synthetic pad are the two input sources. |
| Evdev pad | A kernel controller, grabbed exclusively so applications only receive what the core forwards. |
| Synthetic pad | An input source driven by code, for tests that run without devices. |
| Apply | Carry out an action from the core step, such as sending a key tap to the focused client. |
| Secret confirmation | The flow that binds a secret request to one focus lifetime, waits for a displayed notice and a fresh controller press, then checks provider results before delivery. |
| Secret confirmation notice | An overlay naming one secret reference and the focused application before a controller press can authorize lookup. |
| On-screen keyboard | The compositor's own keyboard overlay, docked low. One highlight moves over the keys with the D-pad, the way console keyboards work. |
| Draft | The one-row text buffer the keyboard edits, local or mirroring the application. Closing the keyboard discards the local draft unless its context keeps it between openings. |
| Synced | A draft that mirrors the application’s own text and edits it live. |
| Powerline | The bar along the bottom edge of every output. |
| Chip | One segment of the powerline. |
| Password mode | The on-screen keyboard for a field the application marks as a password: every character except the last one typed is hidden, and push-to-talk never dictates into it. |
| Keyboard intent | Permission to open the keyboard with Y in an active text field or terminal. A context can allow Y everywhere or pass it to the application. Saying keyboard opens it in any application. |
| Terminal layout | The on-screen keyboard in a terminal: a local draft with letters and shell symbols on the base layer. Esc, Tab, Ctrl combinations, arrows and paging keys go straight to the application and keep the draft. B closes it. Menu submits the draft with Enter and keeps it open. |
| Secret destination | One live Wayland surface during one focus generation; secret insertion checks it again after lookup. |
| Launch | One child process Tehuti starts for the user: program, arguments, label and the app id its window carries. A specialised launch, such as a terminal with its own class, gets its own context through that app id. |
| Launch owner | The single module (`launch`) that starts launches, tracks them until they exit or crash, and produces the notice when one closes right away. Tests use its fake spawner. |
| Modality log | A local JSON Lines file under the state directory recording which input kind (keyboard, pad, voice, pointer, on-screen keyboard) carried each action, with key class and app id only, never typed text or transcripts. On by default; the Local activity log tile in Input settings turns it off immediately and saves `off` in `~/.config/tehuti/modality-log`. Records are flat JSONL and stay on this machine by default. Writing a collector base URL (`http://` or `https://`) on the first line of `~/.config/tehuti/otlp-endpoint` opts into sending new records as OTLP JSON to `<base URL>/v1/logs`; turning the log off stops the export at once. |
| Key class | What a hardware key press did without naming the key: text entry, shortcut, navigation, editing or function. |
| Fallback | A keyboard action within ten seconds of a transcript that matched no command, with no matched transcript between. |
| Keyboard report | `tehuti --keyboard-report` ranks the app and key class pairs from the modality log where the keyboard was still used, with the dates and session hours it covers and each pair's rate per session hour. |
| Speech take log | A local JSON Lines file, `speech.jsonl` beside the modality log, holding each speech take with its context, its outcome, its transcript and the corrections that followed it. Only its owner can read it. It runs only while `~/.config/tehuti/modality-log` says `on`. A take said while a secret field has focus keeps a skip reason instead of its transcript. A transcript that arrives after its speech session was cancelled or replaced is no take. Takes older than `~/.config/tehuti/modality-log-retention-days` days, 7 by default, are removed at startup, when logging is turned on and hourly while takes are logged. |
| Speech take | One transcript as the take log records it: its number, its outcome (the matched phrase key for a verb, the plugin that took it, typed text, failed or dropped) and its context. A take said into a password field still records what it did. A recognition failure is a failed take with no transcript. The context holds the focused app id and context label, the pad layer and the buttons held when talk was released, how many hints and plugin verbs the model was offered, the backend (CPU or GPU) and the decode time. |
| Correction | Something within ten seconds of a take, for the same app id, that says the take was wrong: the same words said again, a spoken undo, Back that cancels the take, a close and reopen of a window with that app id while no other window of it stayed open, an on-screen keyboard character or picked-word edit, or a different verb chosen by pad. Each correction marks one take: the latest one still pending that it fits. A keyboard edit fits only a typed take and a pad verb only a take that ran another verb. Back counts only while no overlay is open. Escape forwarded to a client or acting on a shell overlay is no correction. A pad button counts as a different verb only when its action differs from the action the core resolved for the take at dispatch. An undo, cancel, reopen or pad verb settles its take, so the next one reaches the take before it. |
| Speech report | `tehuti --speech-report` ranks the takes with the most corrections within each app id and speech context of the speech take log. |
