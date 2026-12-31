# Declarative contexts

Start with `tehuti <context-directory> <application> [arguments...]`.
The login session uses `~/.config/tehuti` as the context directory and starts
with no application. A first context is
`~/.config/tehuti/<app>/context.toml`; `README.md` has a walk-through. Check
files without starting Tehuti using `tehuti --check-config` (see "Checking a
config").
The directory can contain a `context.toml` and child directories with their own
`context.toml`. Files load in path order. The first exact application-id match
selects the active context; a matching `title` refines it. When no context matches the window, it inherits the
nearest matching launcher context: XDG parent windows first, then parent
processes, using their window application ids or executable names. Missing or
inaccessible ancestry leaves the global context's mappings available. Invalid
files are logged and skipped.

Live layout: one folder per context, each holding a `context.toml`. Plugin
manifests load from `<config>/plugins` only, never from a context folder. The
session log is `~/.local/state/tehuti/session.log`.

```toml
app_id = "org.example.App"

[buttons.east]
key = "tab"

[buttons.dpad_up]
key = "up"
```

Button names use snake case: `south`, `east`, `north`, `west`, `left_bumper`,
`right_bumper`, `left_trigger`, `right_trigger`, `select`, `record`, `start`,
`guide`, `left_stick`, `right_stick`, `dpad_up`, `dpad_down`, `dpad_left`,
`dpad_right` and `paddle_1` to `paddle_4`. The face buttons also accept the
Xbox letters `A`, `B`, `Y` and `X` for `south`, `east`, `north` and `west`.
The analogue triggers are `left_trigger` and `right_trigger`; each presses at 40 percent of its travel and releases below 20 percent.
Key names and accepted aliases are listed below. This table is checked against
the protocol parser by the key-name tests. Names are case-sensitive.

<!-- key-names:start -->
| Key name | Aliases |
| --- | --- |
| `escape` | `Escape` |
| `enter` | `Enter` |
| `space` | `Space` |
| `tab` | `Tab` |
| `backspace` | `Backspace` |
| `up` | `Up` |
| `down` | `Down` |
| `left` | `Left` |
| `right` | `Right` |
| `a` | `A` |
| `b` | `B` |
| `c` | `C` |
| `d` | `D` |
| `e` | `E` |
| `f` | `F` |
| `g` | `G` |
| `h` | `H` |
| `i` | `I` |
| `j` | `J` |
| `k` | `K` |
| `l` | `L` |
| `m` | `M` |
| `n` | `N` |
| `o` | `O` |
| `p` | `P` |
| `q` | `Q` |
| `r` | `R` |
| `s` | `S` |
| `t` | `T` |
| `u` | `U` |
| `v` | `V` |
| `w` | `W` |
| `x` | `X` |
| `y` | `Y` |
| `z` | `Z` |
| `0` | `Digit0` |
| `1` | `Digit1` |
| `2` | `Digit2` |
| `3` | `Digit3` |
| `4` | `Digit4` |
| `5` | `Digit5` |
| `6` | `Digit6` |
| `7` | `Digit7` |
| `8` | `Digit8` |
| `9` | `Digit9` |
| `minus` | `Minus`, `-` |
| `equal` | `Equal`, `=` |
| `left_bracket` | `LeftBracket`, `[`, `bracketleft` |
| `right_bracket` | `RightBracket`, `]`, `bracketright` |
| `semicolon` | `Semicolon`, `;` |
| `apostrophe` | `Apostrophe`, `'` |
| `grave` | `Grave`, `` ` `` |
| `comma` | `Comma`, `,` |
| `period` | `Period`, `.` |
| `slash` | `Slash`, `/` |
| `backslash` | `Backslash`, `\` |
| `f1` | `F1` |
| `f2` | `F2` |
| `f3` | `F3` |
| `f4` | `F4` |
| `f5` | `F5` |
| `f6` | `F6` |
| `f7` | `F7` |
| `f8` | `F8` |
| `f9` | `F9` |
| `f10` | `F10` |
| `f11` | `F11` |
| `f12` | `F12` |
| `home` | `Home` |
| `end` | `End` |
| `page_up` | `PageUp` |
| `page_down` | `PageDown` |
| `insert` | `Insert` |
| `delete` | `Delete` |
| `keypad_add` | `KeypadAdd` |
| `keypad_subtract` | `KeypadSubtract` |
<!-- key-names:end -->

A mapping sends a complete
key tap on button press. Releases send
nothing. Key names are lowercase; the CamelCase spelling (`Tab`, `PageUp`)
is accepted too, in contexts and plugin actions alike, and single letters may
be `a` or `A`. Other casings such as `TAB` are rejected. Unknown fields,
buttons and keys are rejected. The `[buttons]` table is optional: a context
may hold only `[speech]`. Application ids must contain a non-whitespace
character.

An optional top-level `title = "Editor"` narrows a context to windows whose
title equals it exactly. A `*` matches any run of characters, including an empty
run; nothing else is special. For example, `title = "* - Nvim"` matches
`notes.md (~/docs) - Nvim`. Matching is case-sensitive and covers the whole title.
Among contexts for the focused application id, an exact title wins over a
pattern, and a pattern wins over a context without a title. Among matches of
the same kind, the first loaded context wins. An untitled context stays the
fallback for the application's other windows. Titled contexts are not inherited
by child windows. Title changes re-select the context while the window has focus.
Titles must contain a non-whitespace character; the `*` context cannot have
one. Two contexts with the same application id and title make `--check-config`
warn.

An optional top-level `label = "Emulator"` names the application's windows on
the voice bar. At Columns level it replaces the window title; on the focus
chip it replaces the application id. Agent launcher titles keep their agent
or project name on the focus chip. Labels are trimmed and must contain a
non-whitespace character; NUL is rejected. The first context
for an application id decides its label. The `*` context's label is ignored.
Reloading contexts updates the label without another focus change.
A titled context with its own `label` names its windows on the
bar, in the launcher and for voice, so a launcher and a game sharing one application id can read
differently. A titled context without a `label` falls back to the application's
untitled label, then to the desktop entry name, then to the application id.

The global layer consumes South presses and sends Enter, unless the active
context maps South; then its mapping, tap or hold, replaces Enter. A South
mapping in the `*` global context keeps Enter. The active context handles
other mapped presses. The fallback discards events that neither handles.
Focus changes select the window's own context or its launcher context.
Without an explicit phrase mapping, saying “Close.” closes the focused window,
even without any context files.

The escape chord consumes every Guide press and release before context routing.
A context mapping on Guide never fires. Holding Guide for 500 ms opens the
system menu. Holding Guide+Start for three seconds emits Quit once; releasing
either button before then cancels the hold.

Double tapping View (Select) within 300 ms toggles mouse mode. A single
press sends its normal mapping on release. Left stick moves the pointer with
more speed at larger deflections; right stick scrolls. South (A) holds the left
mouse button for dragging, East (B) holds the right button. Other controller
buttons are consumed in mouse mode. Clicks focus the window under the pointer.
A cursor and “MOUSE MODE” notice show the mode. Exiting mouse mode or losing
the controller releases held mouse buttons. Holding Guide+Start for three seconds
still quits in mouse mode.

Speech phrases map to the same key or text actions, and also to `launch`, `close`,
`notify`, `restart`, `layout`, `ticker`, `undo_dictation` and `secret` (see
"Mapping values" below and the [protocol](protocol/README.md)):

```toml
[speech]
confirm = { key = "enter" }
"insert greeting" = { text = "Hello" }
```

`hotwords = ["..."]` in `[speech]` lists words that prime recognition while the context is focused,
together with the `*` context's. It is not a phrase.

Phrase matching ignores case, surrounding whitespace and trailing punctuation
(plugin `app_ids` and button names, by contrast, are case sensitive).
When no phrase matches exactly, numbers 0 to 20 match their words and hyphens and
word breaks are ignored ("bay-3" and "bay3" match "Bay three"); then a plain plural
or singular of a last word of four or more letters matches. A phrase matched by
fold or plural takes the utterance before spoken keys do, as exact phrases already do.
The first initialized plugin subscribed to speech whose `app_ids` contain the focused application id replaces these mappings; it need not subscribe to buttons.

Say “pause” or “pause the music” to pause the MPRIS player that started
playing most recently. Other players keep playing. Say “play” or “play the music”
to resume the most recent player. If none has played since Tehuti started,
“play” chooses the first paused player by bus name. A focused or global
context can map any of these phrases itself. Longer sentences still go to
dictation. If no player can make the change, Tehuti shows “NO MEDIA PLAYER”.

Set top-level `unmatched_speech = "type"` (the only accepted value) before any TOML table to type unmatched
speech into the focused window. Mapped phrases still win.
A field that reports its surrounding text gets no trailing space, and a leading
space when the cursor sits right after a non-space character. A field that
reports no surrounding text gets one trailing space unless it is single-line.
After a key Tehuti types,
such as Enter or a Backspace, the field counts as reporting no surrounding text
until it reports again; undoing a phrase restores the spacing from before it.
The transcript keeps its original casing and punctuation, except that a field
known to be single-line drops the phrase's final punctuation. A field is
single-line when it reports a known content purpose without the `multiline`
content hint, or when the context sets `single_line = true` in
`[keyboard]`. A field with the `multiline` content hint keeps its punctuation
whatever the context says. A terminal field, or a window whose own context has
`terminal = true` in `[keyboard]`, takes the transcript with its punctuation and
one trailing space. Empty or whitespace-only
transcripts do nothing. The option applies only to the focused window's context.
Without the option, unmatched speech shows “No speech mapping” for three
seconds above the client without changing focus. Record (Share) controls push-to-talk
by default. Configured push-to-talk buttons never reach context mappings.
A press shorter than 300 ms records no speech and shows “Hold to talk”.
When View is the alternative to an app's Record action, a double tap on it
toggles mouse mode, and the notice appears 300 ms after a single tap.
`[buttons] record` is rejected. Record is reserved so an app cannot take it away from push-to-talk without explicit opt-in and a valid alternative (#1009). An app may instead set `[pad] record_action`
with `force = true` and an explicit valid `[pad] push_to_talk` alternative
that contains no Record. Missing opt-in or an invalid alternative rejects the
context. Record then taps the action once on press, with nothing on release;
the alternative talks even when the saved controller talk binding is Record.
The [Record opt-in schema](protocol/context.schema.json) describes these fields.
The saved binding stays unchanged. Each press keeps its owner across focus
changes. Passthrough, overlays and Columns keep their usual bindings.

For codex-desktop, this example uses a placeholder alternative. The owner must
pick the real alternative for their controller; Tehuti never picks one:

```toml
app_id = "codex-desktop"
[pad]
record_action = { keys = "ctrl+shift+d", force = true }
push_to_talk = ["paddle_1"] # Placeholder; choose an available alternative.
```

Check the app's mappings as well as these default and example-global conflicts:

| Alternative | Binding conflicts |
| --- | --- |
| Select alone | View's delayed single tap mapping and double-tap mouse mode; its hold takes the pad back in passthrough. |
| Any paddle alone | No built-in or example-global binding; free when exposed by the controller and unmapped in the app. |
| A supported chord containing LB/RB | Example-global Shift+Tab/Tab; Columns uses them for column focus. |
| A chord containing face buttons | Confirm sends Enter; the keyboard button opens the keyboard in a text field. Overlays use confirm and back; Guide+face opens tools. |
| A chord containing D-pad | App mappings, overlay navigation and Guide+D-pad layout chords. |
| A chord containing triggers | No ordinary app or example-global default; Columns uses them for workspace focus. |
| A chord containing stick clicks | No ordinary app or example-global default; Columns uses them for column width and fullscreen. |

Prefer an unmapped paddle. Without paddles, LT+RT or LS+RS are supported
chords with no ordinary app or example-global defaults; check the app's own
mappings before choosing. The opt-in leaves Columns and overlays unchanged.
Guide and Start are invalid app alternatives. Keyboard keys are not supported
by the existing `[pad] push_to_talk` list.

## Mapping values

A button, stick direction or phrase takes exactly one of these values. Unknown
fields are rejected.

| Value | Effect |
| --- | --- |
| `{ key = "tab", mods = ["ctrl"], hold = true }` | Taps a key. `mods` lists `ctrl`, `alt`, `shift` or `super`. `hold` keeps the key down while the button is held (buttons only; no `mods`). |
| `{ key = "delete", confirm = true }` | Asks before running a button, stick or phrase mapping. Use `confirm = true` with `key` without `hold`, or with `sequence`, `text`, `launch`, `close` or `restart`. Omit the flag to skip the question. Other actions and `confirm = false` are errors. |
| `{ sequence = [{ key = "b", mods = ["ctrl"] }, { key = "n" }] }` | Sends 1 to 32 key or text steps in order, releasing each step's keys and modifiers before the next (for prefix chords such as tmux). |
| `{ text = "Hello" }` | Types Unicode text. |
| `{ launch = "org.example.App.desktop" }` | Launches an installed desktop entry. |
| `{ close = "focused" }` | Closes the focused window. |
| `{ restart = true }` | Restarts the compositor in its session. `false` is rejected. |
| `{ notify = "Ready" }` | Shows a notice. |
| `{ layout = "focus-column-left" }` | Runs a tiling action, written in kebab case: `focus-column-left`, `focus-column-right`, `focus-window-up`, `focus-window-down`, `move-column-left`, `move-column-right`, `switch-preset-column-width`, `switch-preset-column-width-back`, `focus-workspace-down`, `focus-workspace-up`, `move-column-to-workspace-down`, `move-column-to-workspace-up`, `toggle-fullscreen`, `maximize-column`, or a numbered workspace table `{ focus-workspace = 2 }`, `{ move-column-to-workspace = 2 }`, `{ move-column-to-workspace-stay = 2 }`. |
| `{ ticker = "toggle" }` | Shows or hides the mapping ticker. |
| `{ quick_info = "cycle" }` | Cycles the quick info notice through time, date and battery (buttons and sticks only). Core phrases `what time is it`, `date` and `battery` show each item directly; context phrases override them. |
| `{ undo_dictation = true }` | Deletes the last dictated phrase. `false` is rejected. |
| `{ secret = { entry = "mail" } }` | Asks for confirmation, then delivers the named secret entry. |

The question shows the phrase, the button label or the action followed by `?`.
Tehuti takes the pad even in passthrough mode. A fresh press of Confirm runs
the action. Back cancels it. A stick asks once per deflection.
A focus change, a new phrase or ten seconds without an answer cancels the action.
The new phrase routes as usual.

A phrase may also carry `icon = "..."` beside its value (see the ticker).

### Key chords and sequences

A key action takes a `key` from the key-name table above (verified against the
protocol parser) and an optional `mods` array holding any combination of
`"ctrl"`, `"alt"`, `"shift"` and `"super"` in lowercase. `hold = true` works
only on plain button keys without `mods`.

A `sequence` action lists 1 to 32 steps that run in order. Each step is either
`{ key = "...", mods = [...] }` (with `mods` optional) or `{ text = "..." }`.
Tehuti releases each step's key and modifiers before starting the next step.

For example, a phrase can focus an application's location field, type a fixed
path and press Enter:

```toml
app_id = "org.example.Files"

[speech]
"Go to drafts" = { sequence = [{ key = "l", mods = ["ctrl"] }, { text = "/home/example/drafts" }, { key = "enter" }] }
```

A separate key action works the same way. Dictated text that arrives while a
key tap such as Ctrl+L is still down waits until its key and modifiers come up,
then reaches the newly focused field through text input, or as plain key presses
when the field has no text input. Keys that follow the waiting text wait behind
it. When focus moves to another window first, Tehuti drops the waiting text and
keys, and undoing dictation then has no phrase to delete.

## Shared sections

Contexts reuse a section without copying it. A shared section is a TOML file at
`~/.config/tehuti/shared/<name>.toml` that belongs to no application. Nothing in
it applies until a context opts in with a top-level `include`, unlike the `*`
global context, which applies to everything.

Name a shared section after the key convention it carries, not after an app. A
name is one word or `folder/word` (letters, digits, `-` and `_`; at most one
folder; `context` is reserved). Kitty and alacritty both take tab switching on
the shoulder buttons from `shared/tabs/ctrl-tab.toml`; a browser that switches
tabs with Ctrl+PageUp would include `tabs/ctrl-pageup`.

```toml
# shared/tabs/ctrl-tab.toml
[buttons.left_bumper]
key = "tab"
mods = ["ctrl", "shift"]

[buttons.right_bumper]
key = "tab"
mods = ["ctrl"]
```

```toml
# kitty/context.toml (alacritty/context.toml says the same)
app_id = "kitty"
include = ["tabs/ctrl-tab"]
```

An included file holds what a context would: top-level keys and tables. The
context's own entries merge over it field by field: a field the context writes
replaces the shared one, and every field it leaves out comes from the shared
section. Tables merge field by field at every depth; arrays and scalars (a
`mods` list, a `key`, a number) are replaced whole, never combined. If the
context above also had `[buttons.left_bumper]` with
`key = "t"`, that button would send Ctrl+Shift+T. `tehuti --check-config` lists
each overridden field as a warning. Earlier includes win over later ones.
Shared sections cannot include other shared sections. An include naming a
section that does not exist is an error and skips that context; `--check-config`
then lists the shared sections that exist. Editing a shared file reloads the
contexts like editing a context does.

`tehuti config commands` prints the built-in speech commands, their phrases, match rules, reservation status and display surfaces.

`tehuti config share <context> <section>... [--as <name>]` moves one or more
sections out of `<context>/context.toml` into one shared file and puts the
include in their place. Each `<section>` is a dotted path such as
`buttons.left_bumper`. With one path the name defaults to its last part; with
several, `--as` is required. `--as tabs/ctrl-tab` writes
`shared/tabs/ctrl-tab.toml`. The command refuses when that file exists and asks
for another name; it never overwrites. The context file is edited in place, so
its comments stay, and the previous file is kept as `context.toml.bak` (then
`.bak.2`, and so on).

Say “test speech” or “test tale” (Norwegian) to open **Test Speech**.
The last tile under **Input → Speech engine** opens the same page.
The page previews a phrase against the focused application without sending it
to the application or a plugin. B returns to live speech.

### Type prefix

`"type" = { text_after = true }` in `[speech]` makes a phrase that starts with
"type" type the rest of the phrase, with its own case and punctuation and one
trailing space, as `unmatched_speech = "type"` does. The key itself is never
typed, and a bare "type" does nothing. A whole-phrase mapping such as
"type slash" wins over the prefix rule. The rule works in the global context
and in application contexts; a context's own rule overrides the global one,
and `"type" = { none = true }` switches an inherited rule off for that context.

## Legacy favourites key

The global context may still contain a top-level `favourites` list. Tehuti
accepts the key so existing config files load, and ignores it: there are no
desktop icons to draw or select with the D-pad. Speech launch mappings still launch
their configured applications. `tehuti --check-config` warns when the key
is present.

## Invoke verb

Speech that begins with "invoke" types a slash command in any window: "invoke
usage report" types `/usage-report ` with a trailing space for arguments. A
top-level `invoke` list names the slash-command words a context knows, as lowercase letters and digits joined by
hyphens:

```toml
app_id = "*"
invoke = ["usage", "plugin-reply"]
```

The words after the verb snap to the closest word in the focused and global
contexts' lists, so "invoke plugin replay" still types `/plugin-reply `; with
no close word they are typed as heard, lowercased and joined by hyphens. The
verb comes after Tehuti's own phrases and before plugin verbs and context
phrases. It overrides every context phrase that starts with "invoke", fixed
phrases such as `Invoke help` and templates such as `Invoke <name>` alike, so
there is one way to invoke; `tehuti --check-config` warns about each such
phrase. A lone "invoke" with nothing after it reaches context phrases as usual.

## Checking a config

`tehuti ctl context check [PATH]` checks a context file or a directory through
the running session. Relative paths start at the caller's working directory.
Without a path, it checks the session's context directory.

`tehuti --check-config [directory]` parses every `context.toml` and the
`menu.toml` in the directory, `~/.config/tehuti` by default, with the parsers
Tehuti uses. It prints each parse error, unknown fields included, and warns
about mappings that never take effect: a `[buttons]` entry for Guide (the
escape chord takes it), for South in the global context unless it sends plain
Enter (the global layer sends Enter for South wherever the focused context does
not map it; a focused context's own South mapping replaces that Enter), or for
a push-to-talk button, and a context whose `app_id` an earlier file already
claims. Modal screens such as the on-screen keyboard, mouse mode and the
settings pages take buttons only while open and are not reported. It exits 1 when any file has an error, and 0
when only warnings remain. It never starts a session.

### Number phrases

A trailing `<number>` slot captures an unsigned 32-bit decimal integer or a
spoken number from zero to twenty. It substitutes decimal digits for `{number}`
in a text action or the text steps of a sequence. Exact phrases take priority.
The slot belongs to the phrase; sequence steps remain `{ key, mods }` or `{ text }`.

```toml
[speech]
"Window <number>" = { sequence = [{ key = "b", mods = ["ctrl"] }, { text = "{number}" }] }
```

### Fuzzy speech matching

Whisper often spells a phrase loosely, such as "Open Pokeman Red" for
"Open Pokémon Red". Fuzzy matching, off by default, gives such a transcript
the action of the one phrase it is close to:

```toml
[speech_matching]
fuzzy = true
```

`fuzzy = true` selects a similarity threshold of 0.8; `false` turns it off.
A numeric value between 0 and 1 sets the threshold; 0 turns it off. A context's
value overrides the global `*` context's. It applies only when no phrase of
the focused or global context matches exactly, and before `unmatched_speech`
types the text. Both phrases are folded into a rough Norwegian sound key:
case, punctuation and accents go, æ ø å become e o a, `hv`, `hj` and `gj`
at a word start become `v` and `j`, c, q, w, z and x become k, k, v, s and ks,
doubled letters merge, and the endings `-ene`, `-et`, `-en`, `-er`, `-e`
and `-t` are dropped from words of four letters or more. Similarity is one
less the Damerau-Levenshtein distance per character of the longer key.

Spaces are also ignored without stripping endings, so "Super Tux" matches
"SuperTux". A bare one-word name can match one word or two joined words
inside a sentence, such as "It is supertux"; that score is capped at 0.9.

A phrase also needs:

- five letters or more in both keys, so "Ned" or "Hva" never match loosely;
- with two words or more on both sides, first words that are close, at the
  threshold or within one edit; comparison with spaces also requires close
  remaining words, so "Open the hood" cannot ride on "Open";
- a lead of 0.05 over every phrase with another action, so a transcript
  between two phrases matches neither;
- a similarity of 0.9 or more when it closes a window, quits, or launches an
  entry whose name contains `to-xfce`, `power`, `shutdown`, `reboot`,
  `logout`, `suspend` or `menu`.

Each fuzzy match is logged as `speech fuzzy matched` with the transcript, the
phrase and the score, for review.

## Reload

Tehuti watches the context directory and its child directories. Saving any
`context.toml` reloads every context once edits pause for 300 ms; no restart is
needed. A successful reload shows “Contexts reloaded”. If any file fails to read
or parse, Tehuti shows a notice naming the file and the start of the error, and the
last good version of that file stays active until the file is fixed; the full
error goes to the log. A speech phrase that normalizes to nothing or to the same
text as an earlier phrase in the file is dropped alone, with a notice naming the file and
phrase, with a count when several were dropped; the rest of the file loads.
`tehuti --check-config` reports each dropped phrase as an error. A reload leaves held
buttons and a speech session in progress untouched. Plugins are not reloaded;
they restart as processes.

## Voice bar

Every output has a 32 logical pixel bar along its bottom edge. Client windows,
including fullscreen windows, stay above it. The compositor draws it without
creating a focusable surface. The left chip names the focused application id,
or Desktop when no window has focus. A listening chip appears while Record is
held; interim text replaces it as transcription previews arrive. Release shows
Transcribing, then the routed action becomes a result chip. Results and errors
clear after three seconds. Focus changes cancel capture and clear voice feedback.

Context, live text, results and errors use different dark backgrounds with
chevron edges. Text and bar height follow the output scale. Existing notices
keep their overlay and focus behaviour.

The right corner shows the clock by default. In Settings, open Display and
move down past the font row. Confirm adds or removes the focused item. The
bumpers move a selected item earlier or later. Each selected tile shows its
position.

The same choice lives in `$XDG_CONFIG_HOME/tehuti/bar-corner.json` (under
`~/.config/tehuti` by default). For example, `["date", "battery"]` shows the
date followed by the battery charge. The list accepts `clock`, `date`,
`battery`, `sound`, `mic` and `brightness`. Sound and mic show their own mute
states. Brightness can come from a backlight or a DDC/CI monitor.

Edits take effect live. The bar skips unavailable readings and keeps the first
occurrence of each item. Settings saves the list without repeats. Use `[]` to
show no readings. The phrases “what time is it”, “date” and “battery” still
work with any list.

## Mapping ticker

The bar can scroll one line listing what the focused window's context maps:
pad buttons, push-to-talk and speech phrases. It sits between the chips and
the right corner in small text. It is off by default; the global `*` context or an
application's context turns it on, and the application's choice wins.

```toml
[ticker]
enabled = true
speech = "icons"
```

`speech` is `"all"` (the default), `"icons"` for phrases with an icon only,
`"own"` for the context's own phrases without the global ones, or `"none"`. Buttons resolve as routing does: the context's mapping, then the
global context's, then Enter on South. Each entry is a row of symbols drawn
in colour, `trigger → result`. Buttons look as they do on the pad in use: on
a symbol pad a blue cross, red circle, pink square and green triangle on dark
discs, and `L1`, `R1`, `L3`, `Share` and `Options` chips; elsewhere the
lettered discs A (green), B (red), X (blue) and Y (yellow), `LB` and `RB`
chips, and the View and Menu symbols. The D-pad is a small cross with the
pressed arm lit. Keys show as keycaps, such as a boxed `Z`; Enter shows ⏎,
Backspace ⌫ and the arrow keys ←↑→↓, and a chord shows `Ctrl` + `O`. A
`hold = true` key adds a dim `hold`. Push-to-talk buttons show a microphone,
and a passthrough context shows `Pad → app` with its push-to-talk chord.
Phrases with the same action share one entry, such as
`"Save" / "Save game" → 💾`; entries with icons come first.

A context can say what its keys do in the application, taken from the
application's own settings. `[ticker.names]` maps a Tehuti key name, as in
`key = "..."` mappings, to a short name; a chord is written with its
modifiers, such as `"ctrl+s"` (modifier order does not matter). A pad button
mapped to a named key or chord shows the name as text instead of the keycap,
with the dim `hold` when `hold = true`. Keys without a name keep their keycap,
and speech entries are unaffected. Names must be non-empty, trimmed, at most
24 characters and without control characters; unknown key or modifier names
and duplicates make the file fail to load. A named chord replaces its built-in
icon. The table is empty by default and applies only to its own context (the
global context's names apply to buttons resolved through it).

```toml
# SuperTux: South jumps, West runs and shoots, East pauses.
[buttons]
south = { key = "enter", hold = true }
west = { key = "backspace", hold = true }
east = { key = "escape" }

[ticker.names]
enter = "Jump"
backspace = "Action"
escape = "Pause"
```

`[ticker.buttons]` labels pad buttons with what they do in the application,
such as `south = "Primary"` or `left_bumper = "Wings"`, using the button names
of `[buttons]`. A label shows as `Ⓐ Primary` and sends nothing; it replaces
what the ticker would show for that button. Labels are checked like names
(non-empty, trimmed, at most 24 characters). An unknown button name does not
stop the file loading: `tehuti --check-config` warns and the label is ignored.
A passthrough context never shows buttons inherited from the global context,
only its own mappings and labels, so labels are the way to describe the game.

```toml
[ticker.buttons]
south = "Primary"
east = "Secondary"
left_bumper = "Wings"
```

A phrase can name its icon:

```toml
[speech]
"Save game." = { key = "f1", mods = ["shift"], icon = "💾" }
```

Without one, closing gets ❌, `toggle-fullscreen` ⛶, launchers whose desktop
entry contains `volume-up`, `volume-down` or `mute` get 🔊, 🔉 or 🔇, Ctrl+S 💾,
Ctrl+O 📂 and Ctrl+P ⏯. The bar draws a bitmap font with pictograms for these
icons and for 📥, ⏸, 🔄 and 🎤, some in their own colour. An icon it cannot
draw shows as a word, such as Save, or as the action, such as `Shift` + `F1`
keycaps.

`{ ticker = "toggle" }` on a button or phrase hides the ticker or shows it
again; hiding lasts across focus changes. The ticker is drawn once per entry
list into a strip, and each step copies a window of it, so scrolling costs
one copy of the ticker's area. It moves 6 pixels every quarter second and
redraws only the bar. Text that fits stays still. While
it is off or hidden, time causes no redraws. Focus changes and context
reloads rebuild the entries and start the scroll from the beginning.

## Stick actions

`[sticks]` maps stick directions to actions, written like `[buttons]`. Keys
are `<stick>.<direction>`: the stick is `left` or `right`, the direction one
of `up`, `down`, `left`, `right`, or a diagonal `up-right`, `down-right`,
`down-left` or `up-left`. Each direction covers 45°. An unmapped diagonal
falls back to the nearer of its two cardinal directions, so most contexts map
only the four cardinals.

A direction fires once the stick passes half its travel. With `repeat = true`
(the default) it repeats while held, after 400 ms, faster the deeper the
push; `repeat = false` fires once per push. Held keys (`hold = true`) are not
allowed.

`with = "north"` gates an entry on a held face button (`south`, `east`,
`west` or `north`). While a modifier is held only its entries apply; with
none held only entries without `with` apply. A face button named in `with`
fires its own action on release, and only when no stick moved while it was
held. To map one direction in several layers, give a list:

```toml
[sticks]
left.left = { key = "left" }
left.up = [{ key = "up" }, { key = "page_up", with = "north" }]
right.up = { key = "0", with = "east" }
```

Contexts without `[sticks]` keep mouse mode. A stick with any mapping leaves
mouse mode, pointer and scrolling, while its context is focused; only the
focused context's `[sticks]` apply. The mapping ticker lists the stick
entries of the held modifier, such as `Y + L↓ → [Pg↑]`, or the unmodified
ones when none is held.

## Keyboard layout

Set `layout = "us"` in an application's `[keyboard]` section to use the US
layout while its window has focus. Use XKB names. For example, German
without dead keys uses both settings.

```toml
[keyboard]
layout = "de"
variant = "nodeadkeys"
```

`variant` requires `layout`. Omitting it selects the layout's default variant.
The session's model and options still apply. Saving the file updates the
focused window immediately. Tehuti releases held keys before switching
layouts, including when it returns to the session layout.

The global context (`app_id = "*"`) cannot set a layout. The system layout
already covers other windows. If XKB cannot build a layout, Tehuti uses the
session layout and names the context in a warning. Run `tehuti --check-config`
to see the warning.

## Keyboard intent

The keyboard opens only from its button (Y unless `button` says otherwise) or the spoken word "keyboard". Entering app
level or columns level and enabling a text field keep it closed.

In `[keyboard]`, `on_text_field = "button"` (the default) lets Y open
while a text field is active or in a terminal. Without either, Y follows normal
application routing. `"open"` lets Y open even without a text field, and
`"off"` passes Y to the application. These options never open the keyboard
automatically. A context with `app_id = "*"` supplies defaults; the active
context overrides options it supplies. Saying "keyboard" opens in every
application regardless of these options. While the keyboard is open, a Y tap
types a space and holding Y for 300 ms dictates into the draft until release;
password fields keep the space. B closes it; Menu types the draft, presses Enter and keeps it open.
With an empty draft Menu presses only Enter. Closing drops the draft by
default; `keep_draft = true` in `[keyboard]` keeps it between openings.
A different text field still clears it.
A gentle left-stick push steps one word. A push deeper than `word_repeat_from`
(800 of 1000) keeps picking after `word_repeat_delay_ms` (350), from
`word_min_rate` words a second (2) up to `word_max_rate` (10) at a full push.
These are `[keyboard]` options with no settings slider, and edits reload
without a restart.
Holding a D-pad direction moves the highlight after `repeat_delay_ms` (300),
then at `repeat_rate` keys a second (12), speeding up to `repeat_max_rate`
(30) over `repeat_ramp_ms` (2000). All four are `[keyboard]` options with no
settings slider, and edits reload without a restart.
The draft row sits below the keys, beside the powerline, and shows a window
of text around the caret or picked word.
`button` names the pad button that opens the keyboard at the app level, when
`on_text_field` allows it (default: the pad's Y button; never `guide` or
`record`). At the columns level the pad's own Y button always opens it.
`open_on_app_level` is a legacy option, accepted and ignored.
`repeat_rate`, `repeat_max_rate`, `word_min_rate` and `word_max_rate` take 1 to
1000, `repeat_ramp_ms` at least 1, and `word_repeat_from` 500 to 1000.
See `examples/global/context.toml`.

A terminal reports the terminal field purpose or has `terminal = true` in its
own context. An application started from a terminal does not inherit the mark.
Its layout adds Esc, Tab, Ctrl, Alt, arrows, paging keys and shell symbols.
Strip keys send the draft then tap the key. Ctrl and Alt latch for the next
key. Menu and send also press Enter and keep the keyboard open. Dictation
into a terminal drops commas and full stops that end a word.

## Level dimming

At the app level, other visible application windows and their popups dim. The
columns level leaves every window bright. One visible window stays bright.
The powerline, notices, launcher, settings and keyboard stay bright.

The global `*` context supplies defaults; each application's context can override
individual values. Context reload applies these values without restarting.

```toml
[dim]
enabled = true
strength = 0.67
fade_ms = 100
```

`strength` is the retained colour fraction, between 0 and 1, rounded to
thousandths. `fade_ms` is the time to full dimming in milliseconds (0 to 65535).
The defaults shown above apply when the values are absent. Unknown keys are rejected.

The global context accepts `push_to_talk = ['start']` before `[buttons]` to use Menu for push-to-talk. The default is `['record']`; `[]` disables controller push-to-talk. Listed buttons replace their context bindings; Guide+Start still escapes.

## Pointer and launcher settings

`[pointer] physical = true` lets a physical mouse move the pointer while the
context is focused. It defaults to false, and the global `*` context does not
supply it.

`[launcher]` tunes the destination launcher. `auto_pick` (default true) picks
the single clear match by itself after `delay_ms` milliseconds (default 5000;
at least 1). `jev` (default false) is accepted; when it is on, the launcher only logs
"launcher Jev request skipped: no client" and ranks locally as usual. The active
context's value wins over the global `*` context's.

```toml
[launcher]
auto_pick = true
delay_ms = 3000
```

## Key tap length

A context can set how long each key tap stays down, in milliseconds:

```toml
app_id = "steam_app_12345"
key_hold_ms = 120
buttons = {}
```

`key_hold_ms` sits at the top level, before any table. It applies to every key
tap sent while the context is focused, and falls back to the global `*` context
when the application's context leaves it out. Unset, taps last 40 ms. Older
games and emulators that read input slowly may need a longer hold. Values
under 1 or over 1000 are rejected, and `--check-config` reports them.

## Opening windows fullscreen

A matching application context can open its windows fullscreen:

```toml
app_id = "steam_app_12345"
buttons = {}

[window]
open_fullscreen = true
```

The option defaults to false. The matching application context or its inherited
launcher context decides it; the global `*` context does not supply a default. Tehuti applies it on the
first surface commit, before the initial configure, with the fullscreen client
size. This lets applications that choose their drawing area at startup use
the full available area. Context reloads affect newly opened windows.

## Opening window sizes

A matching context can set the opening width and window height:

```toml
app_id = "org.example.Reader"
buttons = {}

[window]
width = "2/3"
height = 0.75
```

`width` is a fraction of the screen, written as an exact string: `"1/2"`,
`"2/3"`, `"1"`. Fractions are the canonical form because screen sizes change
and people judge what they see as parts of the screen. `column_width` is an equivalent name
for the same key. A named preset (`"one-third"`, `"one-half"`,
`"two-thirds"`, `"full"`) is also accepted.

Pixels (`width = 1280`) and decimals (`width = 0.667`) are accepted as input.
When a window first opens with one, Tehuti converts it against the screen in
front of it and rewrites the line to the nearest simple fraction (denominator
1 to 6), keeping the original as a comment:

```toml
[window]
width = "2/3"  # was 1280 px on 1920 px
```

The rest of the file is kept byte for byte. If the file is not writable the
converted value is still used. A value that does not parse, a zero
denominator, or a value outside 0 to 1 after conversion is a config error:
`tehuti --check-config` reports it. `height` takes a decimal greater than 0
and at most 1 or a preset; it does not accept `"2/3"` strings. Fractions refer to the available working area, with
layout gaps and borders applied. Omit `height` to fill the column vertically;
omit `width` to use the layout default. Fullscreen takes precedence.

Saying "width" or "height" opens a stepper for the focused window over 1/3,
1/2, 2/3 and 1 of the screen: the pad steps, South keeps and East restores.
The focus border marks the steps.

The first exact application-id match supplies the opening rules. Without one,
the nearest matching launcher context supplies them, through XDG parents then
parent processes. The global `*` context does not supply opening rules.
Reloads affect newly opened windows.

Every window receives its layout size in the first configure, before drawing
its first frame. A client that commits a smaller window geometry is centred
inside its slot. The focus outline follows that geometry. Tehuti does not
inspect the surface content for letterboxing.

## Deleting dictation

`{ undo_dictation = true }` on a button or phrase deletes exactly the text of
the last phrase Tehuti typed from speech, when nothing else was typed since.
Later presses, and a press with no dictation to undo, send one Backspace each,
so a terminal can bind it where Backspace was. Holding the button repeats
Backspace like a held key, at the `[keyboard]` repeat speeds.

```toml
[buttons]
north = { undo_dictation = true }
```

Saying "Scratch that." does the same in every context; core claims it before
context phrases, at the app level only, and `--check-config` warns about a
context phrase it shadows. With a plugin active the phrase goes to the plugin
instead. Plugins cannot emit `undo_dictation`. A key chord deletes by word: `{ key = "backspace", mods = ["ctrl"] }`.

## Column widths

Saying "width" opens the width adjuster, which the stick moves. The preset
cycle stays available to buttons, `layout = "switch-preset-column-width"` and
`layout = "switch-preset-column-width-back"`, but no shipped phrase maps it:
voice names whole units, and the controller does the increments. A phrase
that maps an action no button reaches draws a `--check-config` warning.

New columns default to one-third of the available width, the narrowest preset.
`LayoutConfig.default_column_width` and per-window rules can override it.

## Zoom

An application context can declare the chords that zoom it in a `[zoom]` table:

```toml
app_id = "org.example.Reader"

[zoom]
in = { key = "keypad_add", mods = ["ctrl"] }
out = { key = "keypad_subtract", mods = ["ctrl"] }
```

The keypad keys work on every keyboard layout. `equal` works only where the
layout types it without Shift.

`in` and `out` each take a key chord without `hold`, or a `sequence`. Text,
launch, close and other actions are rejected. Only the focused application's
context supplies zoom chords; a `[zoom]` table in the global `*` context is a
configuration error.

Saying "zoom" (or picking Zoom in the launcher) opens the zoom adjuster for the
focused application without sending a key. D-pad up and right send `in`, and
D-pad down and left send `out`; holding a step repeats after 350 ms and every
120 ms until release. If only one of `in` and `out` is set, the adjuster opens
and stepping the other way does nothing. Confirm, Back or a focus change closes
it, and it closes by itself 1.5 s after the last step. The adjuster shows no value, because applications do not report their zoom
level. In a context with no zoom chords, saying "zoom" opens nothing, sends no
key and shows a notice that zoom is not supported. Spoken steps such as
"zoom in" and "zoom out" are not built-in phrases (ADR 0008).

## Clipboard

Saying "copy", "cut", "paste" or "select all" runs the clipboard action on the
focused application (ADR 0008). Tehuti owns these four whole phrases: a context
cannot map them to another action, and `tehuti --check-config` warns about a
context that tries. Longer sentences such as "copy the file to the desktop"
dictate as usual. All four phrases appear in the "what can I say" overlay.

An application context can declare its own chords in a `[clipboard]` table:

```toml
app_id = "kitty"

[keyboard]
terminal = true

[clipboard]
copy = { key = "c", mods = ["ctrl", "shift"] }
paste = { key = "v", mods = ["ctrl", "shift"] }
```

`copy`, `cut`, `paste` and `select_all` each take a key chord without `hold`,
or a `sequence`, with the same rules as `[zoom]`. Text, launch, close and other
actions are rejected. Only the focused window's own context supplies
`[clipboard]` and `terminal = true` for clipboard defaults; launcher ancestors
do not supply them, and a `[clipboard]` table in the global `*` context is a
configuration error.

Without a `[clipboard]` entry, an ordinary application gets Ctrl+C for copy,
Ctrl+X for cut, Ctrl+V for paste and Ctrl+A for select all. A terminal (one
that reports the terminal field purpose or sets `terminal = true` in
`[keyboard]`) gets Ctrl+Shift+C for copy, Ctrl+Shift+V for paste and nothing
for cut and select all, so Ctrl+C is never sent to a terminal by default. A
context that sets some of the four keys keeps the defaults for the others.

A verb with no keys sends nothing and shows a notice, such as
`CUT NOT SUPPORTED`. With no focused window, nothing is sent and no notice is
shown.

## Layout phrases and chords

Without an explicit phrase mapping, voice names whole layout destinations and states
even with no context files (ADR 0008). Relative steps never go on voice.

| Phrase | Action |
| --- | --- |
| `"Workspace two"` (1 to 20 as words, or any positive number) | Focuses that workspace |
| `"Send to workspace two"` | Moves the focused column to that workspace and follows focus to it |
| `"Send to workspace two and stay"` (or `"Send and stay workspace two"`, `"Send and stay two"`) | Moves the focused column to that workspace and stays on the current workspace |
| `"Full screen"` | Toggles fullscreen on the focused window |
| `"Full width"` | Maximizes the focused column to full width |
| `"Move left"` / `"Move right"` | Moves the focused column one slot left or right |

Phrase mappings in the focused or global context override these defaults, including
folded, plural, prefix and enabled fuzzy matches. Defaults precede unmatched dictation;
the existing core escape phrases remain reserved.
Every unit shows the name voice uses for it: unnamed workspaces show as `Workspace 1`,
`Workspace 2` on the bar and in workspace feedback, and the bar and ticker label these
actions `Workspace N`, `Send to workspace N`, `Send to workspace N and stay`,
`Full screen`, `Full width`, `Move left` and `Move right`.

The controller steps relatively and never needs a workspace name. Default chords:

| Control | Level | Action |
| --- | --- | --- |
| `LB` / `RB` | Columns | Focuses the column to the left or right |
| `LT` / `RT` | Columns | Focuses the previous or next workspace |
| `LS` | Columns | Cycles the column width (`switch-preset-column-width`) |
| `RS` | Columns | Toggles full screen (`toggle-fullscreen`) |
| `Guide + D-pad` | App | Focuses the neighbouring column (left/right) or workspace (up/down) |
| `Guide + D-pad` | Columns | Moves the focused column left/right or to the workspace above/below |

At the columns level (toggled with a short Guide tap), the mapping ticker lists these
defaults and the `Guide + D-pad` chords using the connected pad's button names.

## Pad passthrough

A context with `[pad] passthrough = true` lets the focused application read the
pad directly at the app level. The columns level takes the pad back, so a Guide
tap gives every button its normal mapping, such as the right stick toggling
fullscreen, and another tap returns the pad. Hold View (Select) alone for
500 ms to take the pad back for normal keyboard, window focus and mouse
handling. Release keeps that mode;
another solo hold gives the pad back. Any other button cancels the pending
hold. Changing focused windows restores the context's configured mode, even
between windows with the same application id. Title updates keep the mode.

A short View press still reaches the passthrough application directly.
In normal handling, short presses retain View's single and double tap actions.
In a passthrough context with `virtual = true`, `[pad] guide` chooses who receives
Guide. The default, `"tehuti"`, keeps Guide with Tehuti: a tap changes the level
and the application never sees it. `"both"` is for stream clients: at the app
level a Guide tap reaches the stream and Tehuti acts on it too, and at the
columns level Guide is never forwarded. Four taps then walk the (local, remote)
levels: (app, app), (columns, columns), (app, columns), (columns, app), then
(app, app) again. `"app"` gives Guide only to the application while that window
has focus, and Tehuti ignores it. Guide+Start held for three seconds always
belongs to Tehuti and quits, in every mode; Start is never forwarded in that
chord. When a window whose context sets `guide = "app"` gains focus, a notice says
that Guide goes to the app and names Guide+Start as the way out.
Menu and View pressed together send a Guide press to the stream, held as long
as the chord is held, so holding the chord for 3 s opens the stream's system
menu. The button that completes the chord stays out of the stream; Menu or View
alone are forwarded as usual. The chord is built in; contexts cannot change it.
Guide stays reserved for Tehuti: hold it for 500 ms to open the system menu;
Guide+Start held for three seconds quits.

The pad's `push_to_talk` list defines a chord in passthrough mode. While such a context is focused, its list replaces the global `push_to_talk` list: the global buttons pass to the application like any other button. Contexts without the list keep the global one. A chord
containing View cancels the solo hold and records while the complete chord is
held. If View is the only push-to-talk button, capture starts and stops only
on a release before 500 ms. A solo hold never starts capture.

With `virtual = true` beside `passthrough = true`, Tehuti keeps the physical
pad and presents a virtual one, named `Tehuti virtual pad`, to the application.
Plugins for the context can keep chosen button presses from the application
ahead of time; see `pad_overrides` in the [plugin protocol](protocol/README.md).
If the virtual pad cannot be created, the physical pad passes through as before.

## App level tabs

At app level, the global example maps LB to Shift+Tab and RB to Tab.
Its commented Ctrl+PageUp and Ctrl+PageDown mappings offer another choice.
An application context's button mapping overrides the global mapping.
Tab often moves focus within a page; choose the application's tab shortcuts
in its context when needed.

“Tab left” and “tab right” use the same LB and RB mappings at app level,
including application overrides. While the keyboard is open, these phrases
are dictation. “Left” and “right” in the global example move column focus
at either level. At columns level, LB and RB move column focus.

For applications that read the pad directly, use `[pad] passthrough = true`.
The global example includes this option as commented lines. An application
context overrides the global pad policy; its default is normal handling.
In passthrough mode, app level shoulders stay with the application and the
tab phrases send no keys.

## Destinations

`destinations.toml` lives beside the top-level `context.toml`. The destination
table includes installed desktop entries, projects offered by `Work on <project>`
mappings, and open windows under their titles and bar chip names. Startup and
context reload rebuild the table; window changes refresh its live routes.
Each entry records its source. Each route has one or more steps with icons.

Custom names replace generated names, ignoring ASCII case. Extra names offer
other spellings to speech recognition. For example, one destination can offer
a native application and a browser route:

```toml
[[destinations]]
name = "Library"
extra_names = ["Books"]

[[destinations.routes]]
steps = [{ icon = "reader", target = { kind = "desktop", value = "reader.desktop" } }]

[[destinations.routes]]
steps = [{ icon = "web-browser", target = { kind = "url", value = "https://example.org" } }]
```

Saying “Save this as Library” saves an application route from the focused
window's application id. The route survives window closure and session restart;
it identifies the application rather than its current document. Missing focus,
invalid configuration and write failures produce notices.

A route can set `context = "terminal"` to limit its vocabulary to that application
context. Generated project routes use their mapping's context. Destination names
and extra names join the speech vocabulary; the sidecar keeps its 64-token prompt
limit. The table does not open destinations or remember route choices.

## Window size log

Enable size diagnostics for a context with:

```toml
[log]
window_size = true
```

The default is off. Each changed size writes the application id, old and new
logical pixel sizes, and source to `~/.local/state/tehuti/session.log`.
Sources are `compositor configure`, `client commit`, and `client request`
(xdg window geometry, including X11 windows through xwayland-satellite).
Layout configures cover column widths, window heights and fullscreen.
The log contains no window titles or content.

## Back paddles

Some pads have back paddles, which the kernel reports as BTN_GRIPL, BTN_GRIPR,
BTN_GRIPL2 and BTN_GRIPR2. They are named `paddle_1` to `paddle_4` and work in
`[buttons]` and in `push_to_talk`, like any other button. Most pads have none;
a context that names a paddle still loads there.

## Per-controller push-to-talk

Pop the hood → Input lists Controller, Push to talk, Microphone, Speech engine
and Speech location when remote languages are available. Left and
right browse controllers; Confirm applies the selection. Back cancels browsing.
Push to talk edits the selected controller, or the last pad used when Controller
is Auto. Choose Share, Menu or Context default. The saved button works in every
context, including passthrough. Guide+Menu still escapes.

With Context default, an explicit `[pad] push_to_talk` chord applies when the
active pad has every button in it. If any member is missing, Tehuti tries Share,
Menu, View, then the south face button. When the context names a button the pad
lacks, Tehuti names the button that talks once for that application. Switching pads
updates the binding even while the same window has focus. An empty list
disables push-to-talk. A custom Record action still needs a nonempty alternative
and only runs when the pad has that alternative.

`controller-talk.json` in the Tehuti config directory stores an object mapping
kernel controller names to `"record"` (Share) or `"start"` (Menu). Missing entries
use the context settings. Pads with the same kernel name share a binding.

## Controller discovery

Starting without a controller logs a warning. Discovery continues every 250 ms and on input directory changes until a controller can be grabbed.
