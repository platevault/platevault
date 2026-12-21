---
title: Threat model, honest mistakes and not deliberate local attackers
status: accepted
date: 2026-12-21
---

# Threat model, honest mistakes and not deliberate local attackers

## Status

Accepted by user decision on 2026-12-21.

## Context

PlateVault moves, copies and trashes the user's own capture files on the user's own machine. Over time the code grew protections against a local attacker who races an operation. That attacker swaps a folder for a link between a check and an open. The attacker also reuses an inode or substitutes an archive or app bundle after its check. About 57 tests simulate this actor. The held-handle, no-follow and pin code behind them is much larger than the tests.

## Decision

The threat model covers honest mistakes, crashes, bugs and ordinary concurrent edits. Examples: NINA or PixInsight writes a file. The user renames or edits a file while PlateVault runs. The power fails during an operation.

A deliberate local attacker is out of scope. Three cases show what that means:

- A folder swapped for a link or junction in the microseconds between two steps of one operation.
- A swapped inode.
- An archive or app bundle substituted after its check.

PlateVault adds no protection or test against these. It removes the ones that exist only for them.

Five protections stay, because they cover honest cases:

- Comparing a file's stat or digest with what the user reviewed, before acting on it.
- Root containment, and refusal of `..` in user-named paths.
- The opt-in for following symlinks and junctions during scans, including a link the user made before the operation started.
- Crash recovery and its journals.
- Signature verification of a downloaded update.

## Consequences

- A test that needs a hook to swap something in the middle of an operation is a candidate for deletion. The protection it exercises goes with it.
- New code does not hold descriptors across a walk to defeat a racing link.
- A report about a local attacker winning such a race is outside this model. It counts only if it also loses user data through an honest path.
