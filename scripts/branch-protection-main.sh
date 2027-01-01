#!/usr/bin/env bash
# Apply / inspect the required status checks of `main`'s ruleset.
#
# One layer gates `main`: the repository ruleset RULESET_ID (default 29349839,
# "main"). Classic branch protection is retired (2026-12-19): two layers drifted
# apart in other repositories, so `verify-live` fails while a classic layer exists.
#
# NOT APPLIED AUTOMATICALLY. The config lives in
# `scripts/branch-protection-main.json` so the required contexts are reviewable
# in a PR rather than living only in GitHub's UI, and so re-applying after a
# job rename is a one-liner instead of a click-path.
#
# The JSON holds the live set of required checks (reconciled in #1617), so `apply`
# is a no-op unless the file changed in review. `apply` replaces only the
# ruleset's required_status_checks rule; the other rules (merge queue, pull
# request, history) are edited by hand. Why each setting:
#
#   strict: false         Branches need not be up to date with main before
#                         merging. The merge queue re-runs the required
#                         contexts on the queued merge result (ci.yml,
#                         e2e.yml and release-gate.yml trigger on merge_group), so forcing a
#                         rebase per PR would only add churn.
#
# Required contexts, and the job that publishes each:
#   ci-gate / verdict                            ci.yml `verdict`, which needs
#                                                `changes`, every Linux gate
#                                                job, the heavy tier, the
#                                                release scripts and the shared
#                                                supply-chain audit, and always
#                                                runs, so it is published for
#                                                idle lanes too. It replaced
#                                                "Detect changes (CI)", "Unit +
#                                                integration (L1+L2) —
#                                                ubuntu-latest", "UI mock-mode
#                                                (Playwright)" and "Supply chain
#                                                (cargo-deny)" (2026-12-23). Their
#                                                jobs still run, as `changes`,
#                                                the Linux gates, `heavy` and
#                                                `supply-chain-audit`; the
#                                                verdict fails when one fails.
#   Real-UI smoke (L3) — ubuntu-latest           e2e.yml `e2e-smoke-gate-ubuntu`
#                                                (a separate workflow: a job
#                                                cannot `needs` another
#                                                workflow's job, and e2e.yml is
#                                                also a reusable workflow with
#                                                its own triggers)
#   Release Gate                                 release-gate.yml `release-gate-result`
#                                                (passes at once unless the PR is
#                                                a release PR; docs/release/release-candidates.md)
#   license/cla                                  the CLA app (app 128106), a commit
#                                                status, not a workflow job. The
#                                                file pins it by app id, and
#                                                `verify` and `apply` refuse a file
#                                                that drops it.
#
# `required_status_checks.checks` carries an app id per context (15368 = GitHub
# Actions, 128106 = the CLA app, -1 = any app). The ruleset stores the app id as
# `integration_id`, and stores -1 as no `integration_id`.
# `verify` checks the file shape offline; `verify-live` (read only) compares the
# file with the ruleset and fails while a classic protection layer exists.
#
# Required contexts are the GATE jobs, never the workers they depend on: a gate
# already depends on its shards, so requiring the shards as well would add
# nothing and would break whenever the shard count changes. A required name must
# also be published by exactly ONE job — branch protection matches contexts by
# exact name, and an evaluator that settles on the wrong same-named check run
# (a merge queue entry that reads the worker's `skipped`) deadlocks. Worker names
# therefore differ from their gate's: "Real-UI smoke (L3) subset — ubuntu-latest"
# vs the required "Real-UI smoke (L3) — ubuntu-latest".
#
# Excluded on purpose:
#   Real-UI journeys (L3) — <os>           the full matrix runs only in a
#                                          release candidate's release suite
#                                          (docs/release/release-candidates.md)
#                                          and on dispatch, never on
#                                          pull_request or merge_group, so it
#                                          publishes nothing to require on a PR.
#                                          PRs are gated by the smoke context
#                                          instead (two-tier strategy in
#                                          e2e.yml's header). The macos-latest
#                                          leg runs only on a `suite: macos`
#                                          dispatch: blocked upstream, see issue
#                                          #489 (tauri-plugin-webdriver).
#   Real-UI smoke (L3) — windows-latest    no windows smoke job exists; windows
#                                          L3 runs only in the release suite.
#   Unit + integration (L1+L2) — windows-latest / macos-latest
#                                          Windows and macOS run before a
#                                          release only, in platform-tests.yml,
#                                          which release-candidate.yml calls
#                                          (owner ruling 2026-12-17). They were
#                                          required here until then, and
#                                          queue entries waited on a 33 min
#                                          Windows leg and a 61 min macOS leg.
#
# Every required context has to be published under its exact name on every PR.
# The Linux aggregate is a plain job under `always()`, so it never depends on a
# matrix expanding. The other gates do
# not rely on a `skipped` conclusion either: `verdict` (ci.yml) and
# `e2e-smoke-gate-ubuntu` (e2e.yml) run under `always()` and decide inside
# their step whether there was work, so they always publish a definitive
# result (see the comments on those jobs). Keep required gates in that shape;
# do not move their condition back to a job-level `if:`. The shared
# supply-chain audit skips at job level when `changes` did not succeed (a
# draft) and on push to main; `verdict` reads that as idle only on a push and
# fails it on a pull request or a merge group.
#
# Usage:
#   scripts/branch-protection-main.sh show            # the ruleset's required checks
#   scripts/branch-protection-main.sh apply           # write the file's checks into the ruleset
#   scripts/branch-protection-main.sh remove-classic  # DELETE a leftover classic layer
#   scripts/branch-protection-main.sh verify          # apply-time sanity checks only
#   scripts/branch-protection-main.sh verify-live     # compare the file with the ruleset
set -euo pipefail

REPO="${REPO:-platevault/platevault}"
BRANCH="${BRANCH:-main}"
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
CONFIG="$here/branch-protection-main.json"

# Read the required checks once, and refuse to report on an empty list: a
# `while read` loop over an empty producer leaves every accumulator at 0, so
# both verify_* functions returned PASS having inspected nothing whenever
# python3 was missing, the config was unreadable, or the config carried no
# required_status_checks.checks.
#
# Prints one `context<TAB>app_id` line per check. The app id binds a context to the
# app that publishes it: 15368 is GitHub Actions, 128106 is the CLA app that
# publishes `license/cla` as a commit status, and -1 allows any app (the live
# ruleset reports that as null; `Real-UI smoke` has no app set). The file has no
# comments because it is the PUT body, so the ids are documented here.
read_checks() {
  if ! command -v python3 >/dev/null; then
    echo "ERROR: python3 is required to read $CONFIG." >&2
    return 2
  fi
  local out
  out=$(python3 -c '
import json,sys
checks = json.load(open(sys.argv[1]))["required_status_checks"]["checks"]
for c in checks:
    if not isinstance(c.get("app_id"), int):
        sys.exit("check %r has no integer app_id; GitHub would pick an app for it" % c.get("context"))
    print("%s\t%d" % (c["context"], c["app_id"]))' "$CONFIG") || {
    echo "ERROR: could not read required_status_checks.checks from $CONFIG." >&2
    return 2
  }
  if [ -z "${out//[[:space:]]/}" ]; then
    echo "ERROR: $CONFIG lists zero required_status_checks.checks; there is nothing to verify." >&2
    return 2
  fi
  printf '%s\n' "$out"
}

read_contexts() {
  local checks
  checks=$(read_checks) || return $?
  printf '%s\n' "$checks" | cut -f1
}

# The CLA app's check is not a workflow job, so no workflow can be searched for
# it; losing it from the file would drop it from protection on the next apply.
verify_external_checks() {
  local checks
  checks=$(read_checks) || return $?
  if ! printf '%s\n' "$checks" | grep -qxF $'license/cla\t128106'; then
    echo "  WARN: license/cla (app 128106) is missing from $CONFIG; apply would remove the CLA requirement" >&2
    return 1
  fi
}

# The context strings contain U+2014 EM DASH, not a hyphen. A hyphen produces a
# required context that never reports, which leaves every PR pending forever.
verify_contexts() {
  # Only the SEPARATOR matters. Hyphens inside a word are fine
  # ("UI mock-mode (Playwright)", "ubuntu-latest"); the failure mode is a
  # spaced hyphen " - " where the job name uses " — ".
  local bad=0 contexts
  contexts=$(read_contexts) || return $?
  while IFS= read -r ctx; do
    [ -n "$ctx" ] || continue
    case "$ctx" in
      *" - "*) echo "  WARN: '$ctx' uses ' - ' as a separator; job names use ' — ' (U+2014)" >&2; bad=1 ;;
    esac
  done <<< "$contexts"
  return $bad
}

# Guard against protecting on names no workflow produces. Only checks published
# by GitHub Actions (app 15368, or -1 for any app) are looked up in the
# workflows; a check from another app, such as the CLA app's `license/cla`, has
# no workflow job and is covered by verify_external_checks instead.
verify_names_exist() {
  local missing=0
  local names checks
  checks=$(read_checks) || return $?
  names=$(grep -hoE "^    name: .*" "$here/../.github/workflows/ci.yml" \
                                    "$here/../.github/workflows/e2e.yml" \
                                    "$here/../.github/workflows/release-gate.yml" \
          | sed 's/^    name: //')
  if [ -z "${names//[[:space:]]/}" ]; then
    echo "ERROR: no job names parsed from ci.yml, e2e.yml and release-gate.yml; the name scan failed." >&2
    return 2
  fi
  local ctx app
  while IFS=$'\t' read -r ctx app; do
    [ -n "$ctx" ] || continue
    if [ "$app" != 15368 ] && [ "$app" != -1 ]; then
      continue
    fi
    # matrix jobs appear in source as `... — ${{ matrix.os }}`
    local stem="${ctx% — *}"
    if ! printf '%s\n' "$names" | grep -qF "$stem"; then
      echo "  WARN: no workflow job matches '$ctx' (stem '$stem')" >&2
      missing=1
    fi
  done <<< "$checks"
  return $missing
}

# The file holds one key, required_status_checks, with a boolean `strict` and a
# non-empty `checks` list. The classic-only keys (`contexts`, enforce_admins,
# required_pull_request_reviews, restrictions) are refused, so the file cannot be
# mistaken for a classic PUT body. Checked offline, before `apply` calls gh.
verify_put_shape() {
  python3 - "$CONFIG" <<'PY' || return 1
import json, sys

try:
    body = json.load(open(sys.argv[1]))
except (OSError, ValueError) as exc:
    sys.exit("  WARN: cannot read the config: %s" % exc)
problems = []
extra = sorted(set(body) - {"required_status_checks"})
if extra:
    problems.append("unexpected top-level keys %s (classic protection is retired)" % extra)
rsc = body.get("required_status_checks") or {}
if not isinstance(rsc.get("strict"), bool):
    problems.append("required_status_checks.strict must be a boolean")
if "contexts" in rsc:
    problems.append("required_status_checks.contexts is classic-only; checks carries the app bindings")
if not isinstance(rsc.get("checks"), list) or not rsc.get("checks"):
    problems.append("required_status_checks.checks must be a non-empty list")
for problem in problems:
    print("  WARN: " + problem, file=sys.stderr)
sys.exit(1 if problems else 0)
PY
}

# The ruleset is the one layer that gates a merge to main. Read only. verify-live
# reads the rules that apply to the branch (GET rules/branches), not the ruleset by
# id: a disabled ruleset, or one whose conditions no longer match the branch, still
# lists its checks but gates nothing. The required-checks rule from RULESET_ID is
# compared with the file as context + app id (no integration_id reads as -1), and
# on `strict`. A classic protection layer is drift: GitHub requires a check to pass
# in every layer that names it, so a second layer changes what gates a merge.
RULESET_ID="${RULESET_ID:-29349839}"
verify_live() {
  local want want_strict live got got_strict classic rc=0
  want=$(read_checks | sort -u) || return $?
  want_strict=$(jq -r '.required_status_checks.strict' "$CONFIG") || return 2
  live=$(gh api "repos/$REPO/rules/branches/$BRANCH") || {
    echo "  WARN: could not read the rules that apply to $REPO@$BRANCH" >&2
    return 2
  }
  live=$(jq --argjson id "$RULESET_ID" '[.[] | select(.type == "required_status_checks" and .ruleset_id == $id)]' <<<"$live") || return 2
  if [ "$(jq length <<<"$live")" -eq 0 ]; then
    echo "  WARN: ruleset $RULESET_ID requires no status check on $REPO@$BRANCH (missing rule, disabled ruleset, or conditions that miss the branch)" >&2
    return 1
  fi
  got=$(jq -r '.[].parameters.required_status_checks[] | "\(.context)\t\(.integration_id // -1)"' <<<"$live" | sort -u) || return 2
  got_strict=$(jq -r '.[0].parameters.strict_required_status_checks_policy | tostring' <<<"$live") || return 2
  if [ "$got_strict" != "$want_strict" ]; then
    echo "  WARN: ruleset strict is $got_strict, the file says $want_strict" >&2
    rc=1
  fi
  if [ "$got" = "$want" ]; then
    echo "  ruleset: matches the file ($(printf '%s\n' "$want" | grep -c .) checks)"
  else
    echo "  WARN: ruleset differs from the file" >&2
    comm -13 <(printf '%s\n' "$got") <(printf '%s\n' "$want") | sed 's/^/    missing live: /' >&2
    comm -23 <(printf '%s\n' "$got") <(printf '%s\n' "$want") | sed 's/^/    extra live:   /' >&2
    rc=1
  fi
  if classic=$(gh api "repos/$REPO/branches/$BRANCH/protection" 2>&1); then
    echo "  WARN: classic protection is set on $REPO@$BRANCH; remove it: $0 remove-classic" >&2
    rc=1
  elif [[ "$classic" == *"Branch not protected"* ]]; then
    echo "  classic: none"
  else
    echo "  WARN: could not read the classic protection of $REPO@$BRANCH" >&2
    return 2
  fi
  return $rc
}

# Write the file's checks and `strict` into the ruleset's required_status_checks
# rule, keeping the rule's other parameters (do_not_enforce_on_create), every other
# rule, the conditions and the bypass list as they are live. A ruleset without the
# rule gets one, with do_not_enforce_on_create false.
put_ruleset_checks() {
  local live
  live=$(gh api "repos/$REPO/rulesets/$RULESET_ID") || return 2
  jq --slurpfile cfg "$CONFIG" '
    ($cfg[0].required_status_checks) as $rsc
    | {strict_required_status_checks_policy: $rsc.strict,
       required_status_checks: ($rsc.checks | map(
         if .app_id == -1 then {context} else {context, integration_id: .app_id} end))} as $declared
    | {name, target, enforcement, conditions, bypass_actors,
       rules: (if any(.rules[]; .type == "required_status_checks") then
                 .rules | map(if .type == "required_status_checks" then .parameters += $declared else . end)
               else
                 .rules + [{type: "required_status_checks",
                            parameters: ({do_not_enforce_on_create: false} + $declared)}]
               end)}' <<<"$live" |
    gh api -X PUT "repos/$REPO/rulesets/$RULESET_ID" --input - >/dev/null
}

case "${1:-show}" in
  show)
    gh api "repos/$REPO/rulesets/$RULESET_ID" \
      --jq '.rules[] | select(.type == "required_status_checks") | .parameters'
    ;;
  verify)
    echo "Checking $CONFIG"
    verify_rc=0
    verify_put_shape && echo "  config: holds strict and the checks only" || verify_rc=1
    verify_contexts && echo "  contexts: em dash OK" || verify_rc=1
    verify_external_checks && echo "  contexts: license/cla keeps its app binding" || verify_rc=1
    verify_names_exist && echo "  contexts: all Actions checks match a workflow job name" || verify_rc=1
    exit "$verify_rc"
    ;;
  verify-live)
    verify_live
    ;;
  apply)
    verify_put_shape || { echo "refusing to apply: the config is not a required_status_checks object" >&2; exit 1; }
    verify_contexts || { echo "refusing to apply: hyphen/em-dash problem" >&2; exit 1; }
    verify_external_checks || { echo "refusing to apply: an external required check would be dropped" >&2; exit 1; }
    # Refuse, as verify_contexts does. This used to warn and continue, which
    # made the check advisory against the very outcome it exists to prevent:
    # protecting on a context no workflow emits leaves every PR waiting forever
    # for a check that can never arrive. PR #1313 hit that shape from the other
    # direction — a skipped matrix job never published its expanded names — and
    # sat unmergeable until it was admin-merged.
    # rc 2 means the check could not run; ALLOW_MISSING_NAMES waives a known
    # missing name, never a scan that inspected nothing.
    names_rc=0
    verify_names_exist || names_rc=$?
    if [ "$names_rc" -eq 2 ]; then
      echo "refusing to apply: the required-context check could not run." >&2
      exit 2
    fi
    if [ "$names_rc" -ne 0 ]; then
      if [ "${ALLOW_MISSING_NAMES:-}" = "1" ]; then
        echo "  (continuing: ALLOW_MISSING_NAMES=1)" >&2
      else
        echo "refusing to apply: a required context matches no workflow job name." >&2
        echo "  Applying this would leave PRs permanently pending on that check." >&2
        echo "  If the workflow lands separately, re-run with ALLOW_MISSING_NAMES=1." >&2
        exit 1
      fi
    fi
    put_ruleset_checks || { echo "apply failed: could not write ruleset $RULESET_ID" >&2; exit 1; }
    verify_live
    ;;
  remove-classic)
    gh api -X DELETE "repos/$REPO/branches/$BRANCH/protection"
    ;;
  *)
    echo "usage: $0 {show|verify|verify-live|apply|remove-classic}" >&2
    exit 2
    ;;
esac
