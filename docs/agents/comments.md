# Comments

Names, types and small functions carry what the code does. Add a comment only for a fact the code cannot express, with a URL, a `docs/` path or an ADR reference, a `// SAFETY:` note, or a `# Errors` / `# Panics` doc section. `scripts/comment-lint` rejects other added comments and rejects every doc comment on test functions.

## Examples

### 1. Field restating its name

Rejected:

```rust
/// The field carries the `multiline` content hint.
multiline: bool,
```

Accepted:

```rust
multiline: bool,
```

### 2. Type restating its name

Rejected:

```rust
/// How unmatched speech typed into the focused window ends.
enum DictationEnd {
```

Accepted:

```rust
enum DictationEnd {
```

### 3. Function restating its signature

Rejected:

```rust
/// Whether the focused text field lacks the `multiline` content hint and is not a terminal.
pub(crate) const fn set_single_line_field(&mut self, single_line: bool)
```

Accepted:

```rust
pub(crate) const fn set_single_line_field(&mut self, single_line: bool)
```

### 4. Doc comment on a test or test helper

Rejected:

```rust
/// Dictates "photos." into a single-line field and returns what the client received.
fn dictate_single_line() -> String
```

Accepted:

```rust
fn dictate_single_line() -> String
```
