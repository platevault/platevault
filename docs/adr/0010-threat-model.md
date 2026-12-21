---
title: Threat model, honest mistakes and not deliberate local races
status: accepted
date: 2026-12-21
---

# Threat model, honest mistakes and not deliberate local races

## Status

Accepted by user decision on 2026-12-21.

## Context

PlateVault moves, copies and trashes the user's own capture files on the user's own machine. Over time the code grew protections against a local actor who races an operation on purpose. That actor swaps a folder for a link between a check and an open. The actor also reuses an inode or substitutes an archive or app bundle after its check. About 57 tests simulate this actor. The held-handle, no-follow and pin code behind them is much larger than the tests.

## Decision

The threat model covers honest mistakes, crashes, bugs and ordinary concurrent edits. Examples: NINA or PixInsight writes a file. The user renames or edits a file while PlateVault runs. The power fails during an operation.

Deliberate attempts by a local actor to race an operation are out of scope. Three cases show what that means:

- A folder swapped for a link or junction in the microseconds between two steps of one operation.
- A swapped inode.
- An archive or app bundle substituted after its check.

PlateVault adds no protection or test against these. It removes the ones whose only purpose is to defeat them.

Five protections stay, because they cover honest cases:

- Comparing a file's stat or digest with what the user reviewed, before acting on it.
- Root containment, and the existing traversal checks on user-named paths.
- The opt-in for following symlinks and junctions during scans, including a link the user made before the operation started.
- Crash recovery and its journals.
- Signature verification of a downloaded update.

## Rationale

A test hook controls timing. It does not show whether the change it makes is hostile. A hook that renames a folder in the middle of an operation can model an honest user as well as an attacker. So the maintainers keep a test when an honest actor can cause its scenario. They remove it when only a deliberate race can.

## Alternatives

Keeping every race protection was not chosen. It puts descriptor handling and test hooks into production code for an actor the product does not face. Each protection is costly to keep correct on three operating systems.

Dropping all checks between review and action was not chosen. The user's own files change while an operation runs, so the comparison with the reviewed state stays.

## Consequences

- A test that needs a hook to swap something mid-operation goes only if its sole purpose is the excluded race. Coverage of ordinary concurrent edits stays.
- New code does not hold descriptors across a walk to defeat a racing link.
- A report about a local actor winning such a race is outside this model. Any independent failure in an in-scope scenario remains reportable.
