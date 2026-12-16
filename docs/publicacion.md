# Publication review and preparation — 2026-11-08

**Verdict: NO GO for production.** This prepares the source for publication,
without a push or new remote. Green CI and a clean credential scan do not close
the pending native acceptance. Supported functional findings now have executed
regressions and [five parent-owned repairs](bug-audit-2026-11-09.md).

## Requested review

Skill `code-review`, **bundled** workflow, `high` level, read-only.
Run `run-1794173825598-155757fe64bd4db699f810e83a6e8c67`.
Reviewed source: `d8807d7ba8d18f84791101723a4eca9f424c1d9b`.
Target: empty Git tree `4b825dc642cb6eb9a060e54bf8d69288fbee4904..HEAD`,
to include all versioned application files, not only pending changes. The three
local untracked examples and generated directories were not included.

Events confirmed the requested `gpt-6-luna` model: one low-effort scope agent,
fixed by the bundled workflow, and three high-effort reviewers (correctness,
security, and tests). The panel opened according to the MCP response; the result
was received in this turn through `workflow_wait`. This does not prove window
focus or automatic delivery to an idle session.

| Coverage and cost | Observed result |
|---|---|
| Engine status | `completed` |
| Review status | `incomplete` |
| Logical agent attempts | 13 |
| Completed / failed processes | 4 / 0 |
| Checks prevented by budget | 9 |
| Rounds / stop reason | 1 / `budget` |
| Requested budget | 600,000 tokens, soft |
| Known usage | 3,837,227 tokens: 3,817,105 input, 20,122 output |
| Unknown usage / retained worktrees | 0 / none |

Active agents exceeded the budget before the checks could start. The budget was
not automatically increased and the review was not relaunched. A Windows
breakaway warning also indicates the runner may end when its host closes. This
perspective-based review does not establish that every function was read: the
scope agent returned a representative list and reported truncated output. It is
not presented as a completed exhaustive audit.

## Findings and later cross-check

The workflow's labels are preserved. No finding received votes, and all three
are **UNVERIFIED** in the original result; later observations do not become
votes or `CONFIRMED` findings.

| Case | Evidence and status |
|---|---|
| Git hooks, high | `crates/wf-codex/src/worktree.rs:164` creates worktrees with `git worktree add --detach`, without disabling hooks. A local reproduction in a temporary repository ran a harmless `post-checkout` hook with that command, without launching Codex. This supports the risk of host code running before the sandbox; it is not an E2E exploit. **Open; production blocker with untrusted repositories.** |
| Tokens on resume, medium | `crates/wf-engine/src/reuse.rs:107` reconstructs usage only from `AgentFinished`. The journal does not store incremental usage, and `runner.rs` loads this policy without reconciling token events from an interrupted agent. Static cross-check: the scenario is consistent. **Open, without a crash reproduction or fix in this task.** |
| Cron with `*/2`, medium | `crates/wf-watch/src/cron.rs:63`. **Refuted for the specific example** `0 0 */2 * mon`: Cronie/Vixie marks DOM_STAR when the field starts with `*` and uses AND between day fields when that marker is present. The behavior reported matches that semantics. No equivalence is inferred for all expressions, and cron was not changed. |

Primary sources for the cron cross-check: [Cronie parser](https://github.com/cronie-crond/cronie/blob/master/src/entry.c)
and [DOM/DOW selection](https://github.com/cronie-crond/cronie/blob/master/src/cron.c).

The review skill did not apply fixes. The later parent-owned task reproduced
and repaired the Git-hook and interrupted-usage cases, plus three further bugs.
The **Open** labels in the table above describe the original review checkpoint;
current source status is in the [repair report](bug-audit-2026-11-09.md). Package
and installation verification remain separate from source validation.

## Secrets and publishable information

Gitleaks **8.30.1**, downloaded from the official project and verified against
its published checksum, was used. SHA-256 of the Windows ZIP:
`d29144deff3a68aa93ced33dddf84b7fdc26070add4aa0f4513094c8332afc4e`.
The 78 initially reachable commits were scanned with `--all --full-history`,
along with a copy of current publishable files, including non-ignored untracked
files. Private reports use 100% redaction; values and lines of possible secrets
are not published.

The first pass without exceptions found nine historical and nine current
matches: JSON fields named `key` containing SHA-256 content identifiers in
three fixtures. These were checked against `AgentKey` and `agent_key` in
`wf-core/src/key.rs`; they are not credentials. `.gitleaks.toml` keeps the
default rules and excepts only those exact values in their exact path. It does
not exclude test directories.

`scripts/check-secrets.py` checks three conditions: known fixtures are clean,
a new synthetic key inside a fixture is detected, and an allowed value in
another file is detected. It failed first with default rules, then passed. With
the exceptions, the scan reports **zero unjustified matches**. This cannot
prove the absolute absence of secrets or query external services.

The `Secrets` CI job downloads a Linux scanner pinned by SHA-256, fetches full
history, and runs those regression checks and both scans. It does not upload
reports containing source data. New `.gitignore` rules help prevent accidental
addition of Codex homes, auth, `.env`, and common key files; they do not change
history.

## Public repository preparation

- [x] Verify the original 141 commit trees after rewriting author and committer emails.
- [x] Add status badges, CodeQL, Linux coverage, Dependabot, issue forms and PR checks.
- [x] Update serde_json, serde, serde_core, serde_derive and pin-project-lite in Cargo.lock.
- [x] Verify Windows CI (589 passed, 12 ignored), publication tests and workflow linting.
- [ ] Confirm the first hosted runs and enable main branch rules after the initial push.
- [ ] Verify native acceptance before promoting a production release.

### Maintainer setup after the first push

Check that CodeQL finishes for all four languages on `main`. Enable private
vulnerability reporting in GitHub and confirm the private form works before
linking it from SECURITY.md. Check for existing rulesets before creating one.
The [main ruleset](../.github/main-ruleset.json) requires pull requests, resolved
discussions and CodeQL checks, and blocks force pushes and deletion.
It takes effect only after a repository administrator imports it.

```sh
gh api repos/ERamaM/codex_dynamic_workflows/rulesets
gh api --method POST repos/ERamaM/codex_dynamic_workflows/rulesets --input .github/main-ruleset.json
```

## Before pushing the source

- Review `git status --short` and `git diff --cached --stat`; do not use `git add .`.
- Do not include unrelated untracked examples, `.test-homes`, `.tools`,
  `spikes/m0/private`, `dist`, targets, Codex homes, or runs. The examples remain
  on disk.
- Run `python scripts/check-secrets.py --gitleaks <path>` and `cargo xtask ci`.
- Publish through Git, not by compressing the working directory. Ignored local
  data is not part of the scan of publishable files.
- History contains local evidence names/paths and author metadata; decide whether
  to expose these if the repository will be public. The initial 141 commits now
  use GitHub noreply addresses. Earlier audit reports refer to pre-rewrite IDs.
- The owner must choose a license before announcing this as free software. No
  license or vulnerability-reporting address is invented here.
- The user chooses destination and visibility and authorizes publication. This
  task adds no remotes and performs no push.

## English implementation workflow and integration

Run `run-1794174980710-b2b398b6097d45699a4d28e52fc25ca9` used three parallel
`gpt-6-luna` high-effort writers with disjoint ownership: panel, CLI/examples,
and public documentation/skills. All three completed without process failures.
The engine completed, but the workflow returned `incomplete`: its 350,000-token
soft budget prevented the dependent critic from starting. No repair agents ran.
The parent inspected and integrated the changes without additional model runs.
The known total is 2,802,190 tokens (2,771,191 input and 30,999 output).

Native `turn.completed` usage was compared with normalized events: one matching
usage event per agent, with no double summation. Input includes 2,569,472 cached
tokens and 201,719 uncached tokens. Gross input plus output is the engine's
budget metric; it is not a monetary cost estimate. The active agents exceeded
the soft budget before reporting their final usage.

README, product labels, built-in review phases, tracked example prompts and
shipped skill instructions are now English. Historic Unicode test payloads and
Spanish design/verification documents remain intact. New origins are
`builtin`/`project`/`personal`; `incluido` remains recognized when loading legacy
metadata. A regression protects that compatibility.

The user also identified an ambiguous terminal display. New rendering
regressions failed first, then passed: a completed script returning
`status: incomplete` displays `incomplete result` and its explicit limit reason;
empty terminal phases distinguish `not entered` from `no agents`; archived runs
are labeled `archived`, not as if their agents had read-only permissions.
Generic completed scripts display `script finished`, without certifying their
task's outcome. Eight 60/120-column snapshots were regenerated and inspected.
No engine status, token accounting or sandbox rules changed in this checkpoint.
The subsequent user request to start workflows directly without a second human
confirmation is implemented as the sole workflow launch behavior. CLI and MCP
native zero-agent tests failed first on the old prompts, then returned 4 without
stdin or elicitation capabilities. Resume likewise starts directly. Single-use,
expiry, caller binding, exact-input and sandbox checks remain in place; no real
Codex configuration was changed. Monitor and loop contracts remain separate.
CI passed in Windows (355 tests) and WSL (359 tests); see
[the direct-start receipt](../specs/evidence/direct-start.json). The first Windows
CI observed one interrupted native CLI probe; 30 focused repetitions and the next
full CI passed. Its cause is not asserted and host-close acceptance remains open.

Token budgets are disabled by default. A CLI/MCP regression verifies the absent
budget remains `None` in saved configuration and appears as unlimited in the
preview. Assistant instructions now add a token limit only when explicitly
requested by the user.

Checkpoint CI passed in Windows (353 tests) and native WSL (357 tests), with
temporary Codex homes and no model runs. Four shipped skills passed validation.
The final secret scan covered reachable history and 325 publishable files,
with zero unjustified matches. See [the evidence receipt](../specs/evidence/publication-review.json).

Three additional durable Luna workflows have now completed all nine requested
agents without token budgets. Original script results remain incomplete; the
parent normalized shorthand coverage claims, read genuine omissions and applied
five independently reproduced repairs. See the [report](bug-audit-2026-11-09.md).
This does not retroactively change the earlier budget-limited results.

## Deployment gates

Complete native acceptance D2/D8/P1/P2 documented in the
[final verification record](../specs/verificacion-final.md). The later reviews
had no token budgets; the supported source defects have regression-backed fixes.

The updated local ZIP is tied to source commit
`475737cc00b3ce46b3d8a9759eff0f94ad45036f`; see the
[release receipt](../specs/evidence/bug-fixes-release.json). Windows packaging
and its native WSL package child passed with matching provenance and hashes.
Windows smoke passed, including a real Luna agent. Linux smoke passed all
package checks except its authenticated agent gate; no Windows credentials were
transferred to Linux. Its overall result remains failed, with D2 still open.

A packaged MCP process with no elicitation capability started directly and
returned `{answer:4}` through `workflow_wait`, with zero agents and no budget.
The two previously failed D8 native tests were retried once with Luna in a fresh
temporary home: both still failed (`BLOCKED` / `incomplete`, zero tools), and
temporary authentication was removed. The 29 successful tools in the actual
audits do not turn these separate failed acceptance tests green.

The earlier real installation update returned Windows shared-file lock error 33 while
four existing MCP callers used the installation. Configuration and binary
hashes stayed unchanged; no callers were killed and no activity guard was
removed. Close those Codex callers before updating from a separate terminal.
The normal installer preserves modified skills. The local verification record
also identifies a prepared updater for the two known, hash-verified preparation
hotfixes; it preserves unknown edits and does not forge ownership metadata.

On the later explicit reinstall request, all runs were checked and the four idle
codex-wf MCP processes were stopped. The normal installer then updated the actual
Windows installation. Its executable matches the verified ZIP payload, all six
skill files match, unrelated configuration is preserved, and doctor passes.
The installed MCP executable starts without elicitation and returns `{answer:4}`
through workflow_wait in a temporary-home, zero-agent probe. Reopen Codex to load
the new MCP connections and skills; the stopped stdio connections are not claimed
to have reconnected automatically. The previous installation blocker is resolved.
