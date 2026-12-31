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

## Kinds

An issue with `ready-for-agent` has exactly one kind. `scripts/check-issue-kind` takes `ready-for-agent` off an issue that breaks a rule here, and comments with the reason.

| Kind | Meaning | The issue also needs |
| --- | --- | --- |
| `feature` | The user can do something new. | Room in the feature share. |
| `feature-repair` | Repairs a feature that is less than 14 days old. | `found-by-factory` or `found-by-user`, and a "Repro" section. |
| `repair` | Repairs anything older. | `found-by-factory` or `found-by-user`, and a "Repro" section. |
| `prevention` | A check or a type that stops a kind of bug. | The number of a bug or issue, or a link to a run, that shows the kind. |

`feature` and `feature-repair` together are at most 10 of the last 50 issues that are finished or ready. Finished or ready issues that say "Part of" the same issue count once. An issue closed as not planned does not count, and one with a feature kind and another kind counts as a feature.
