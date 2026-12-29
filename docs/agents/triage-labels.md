# Triage Labels

The skills speak in terms of five canonical triage roles. This file maps those roles to the actual label strings used in this repo's issue tracker.

| Label in mattpocock/skills | Label in our tracker | Meaning                                  |
| -------------------------- | -------------------- | ---------------------------------------- |
| `needs-triage`             | `needs-triage`       | Maintainer needs to evaluate this issue  |
| `needs-info`               | `needs-info`         | Waiting on reporter for more information |
| `ready-for-agent`          | `ready-for-agent`    | Fully specified, ready for an AFK agent  |
| `ready-for-human`          | `ready-for-human`    | Requires human implementation            |
| `wontfix`                  | `wontfix`            | Will not be actioned                     |

When a skill mentions a role (e.g. "apply the AFK-ready triage label"), use the corresponding label string from this table.

Edit the right-hand column to match whatever vocabulary you actually use.

## Issue text

The `issue-prose` workflow takes `ready-for-agent` off an issue whose text `scripts/prose-lint` rejects, and comments with the lines to reword.

## Deferred

`deferred` marks work we chose not to do yet. The issue is closed as not planned. Its body has a "Reopen when" section with a measurable condition, preferably checked by code that reopens the issue, and a "Then" section saying what to do. An ADR that defers an option links the deferred issue rather than describing it.
