<!-- Title: a Conventional Commit, `type(scope): summary`. Maintainers squash-merge, and release-please reads the title. -->

Bead: <id>
Issue: Fixes #<n>
Spec: <number and name>

<!-- Keep the lines you have. Delete the rest. -->

## Summary

<!-- What changed and why. -->

## Checks

<!-- Commands you ran and their exit codes. Name unrelated failures that were already there separately. -->

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo nextest run` on the touched crates
- [ ] `pnpm typecheck`, `pnpm lint` and `pnpm test` in `apps/desktop-ui`
- [ ] Docs only: no code analyzers claimed

## Screenshots

<!-- UI changes: before and after, light and dark. -->

## Spec and journeys

- [ ] Spec, interaction entries and journeys updated, or no behavior changed

## Exact-head review gates

Record evidence for the final base and head commits. A new push requires renewed head-specific assessment.

- [ ] Independent code review completed; verdict and remaining findings linked.
- [ ] Sniff completed on the same head/base range; report, analyzer coverage, and challenged findings linked.
- [ ] Focused behavioral proof and integrated repository verification passed.
- [ ] Running-product validation evidence linked where behavior changed.
- [ ] Required CI and repository-configured automated reviewers passed on this head.
- [ ] No tests, verification assets, or thresholds were weakened to pass checks.

Missing coverage needs an explicit human exception naming this head, the omitted check, and its risk.

<!-- Contributions need a signed CLA. CLA Assistant comments on your first PR. See CONTRIBUTING.md. -->
