---
name: code-review
description: Run the codex-wf code review workflow when the user explicitly invokes this skill.
---

# Code review

Call `workflow_capabilities` first. With v2 operations, call `workflow_run`
with `name: "code-review"`, the absolute `cwd`, and `args` as a JSON object.
If only legacy tools exist, use `workflow_prepare` then `workflow_start` with
the same unchanged preview and never launch twice. Use `level: "medium"` unless
another level is specified; supported levels are `low`, `medium`, `high`,
`xhigh`, and `max`.
`target` may be a local revision, Git range, or repository-relative path.
Use `./` to disambiguate a path from a revision. If omitted, review changes
against HEAD, including untracked files. Use `focus` for a review emphasis and
`exclude` for a list of repository-relative files or directory prefixes.
Use `max` for the deepest supported local review. Report PR numbers or requests
for `ultra` as unsupported by this workflow.

Token budgets are disabled by default. Omit the `workflow_run` field `budget`
unless the user explicitly requests a token limit; do not block reviewers or
verification with a limit chosen by the assistant.

The user's explicit review request authorizes `workflow_run`. The response
identifies the workflow origin and sandbox. When local overrides are uncertain,
use `dry_run: true` to verify scope and permissions before executing. Preserve
the requested inputs. If a launch response is lost, inspect the run before retrying.

Before a real launch, announce the requested task in chat without claiming it has started.
Use `wait_seconds: 0` for `workflow_run`. Once a live run is confirmed, send a visible
chat update before the first wait with its name and any verified phase or counts.
If already finished, report the result immediately. Never assume a panel is visible.
Start `workflow_wait` with `timeout_seconds: 3`, then use 30 seconds. On timeout,
read `workflow_status` if needed. Post in chat when the phase or agent counts change
or after 30 seconds of silence while monitoring. Use only confirmed state.

Report the runId, dashboard status, or manual alternative. If
`workflow_run` returns `notification.automatic: false`, receive the result
using `workflow_wait` (up to 20 waits; stop if paused,
prepared, or the user asks), rather than asking the user to follow up. Do not
promise idle notifications; they require a hosted session. A timed-out wait does
not stop the run. Report from that envelope or `workflow_result`.

Always report `coverage`, including agent attempts, recorded failure reasons,
rounds, stop reason, and limits. Git computes the scope before agents start.
Preserve the result state `clean`, `findings`, `nothing-to-review`, or
`incomplete`, and preserve the verdicts `UNVERIFIED`, `PLAUSIBLE`, and
`CONFIRMED`. Use the entries in `verifications` to attribute evidence to agents.
