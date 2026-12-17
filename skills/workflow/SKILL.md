---
name: workflow
description: Launch and monitor a codex-wf workflow when the user explicitly requests workflow execution.
---

# Workflow

An explicit workflow request authorizes execution. An ordinary analysis or
implementation request does not authorize background agents.

Read the [script API](references/api.md) when writing a workflow. Map the
requested outcome to concrete inputs, evidence, dependencies and a stopping
condition. Preserve the requested agent distribution. For broad code review,
inspect complete functions, critical dependencies and relevant tests. Report
gaps and label any sampled coverage.

Use the least permissive sandbox for the request. Choose `read-only` for
analysis and `workspace-write` for authorized changes. Use separate worktrees
for concurrent writers where needed. Include `budget` only if the user requests
a token limit.

## Launch

Call `workflow_capabilities` first to read the contract version, operations,
surfaces and progress support. With v2 operations, call `workflow_run` with one
of `script_path`, `script`, or a saved `name`, plus absolute `cwd` and actual
JSON `args`. Use `dry_run: true` to inspect the origin, sandbox, references and
warnings without launching. A normal call validates and starts directly. If its
response is lost, check existing runs before retrying.

If only legacy tools exist, use `workflow_prepare` then `workflow_start` with the
same unchanged preview from that preparation; never launch twice.

To resume, pass `resume_from`. Include `force: true` only for an authorized
rerun of a completed workflow. Persist a reusable script with `workflow_save`
only when requested. `workflow_control` accepts `pause`, `continue`, or `stop`
for a live run. Continuing a pause stays in the existing run.

## Receive the result

Report the `runId`, panel status and manual command when the panel stays closed.
Closing the panel leaves the runner active. Use `workflow_status` for the
bounded text summary, `workflow_list` to find runs, and `workflow_open` only
when the user requests a panel. Text remains the fallback without a renderer.
Do not promise hosted plugin activation or an idle notice without acknowledgement.

A hosted session can receive an idle completion notice when
`notification.automatic` is true. In direct Codex, use `workflow_wait` in the
calling turn to receive the result. Waits do not control the runner. Stop waiting
on pause, an unstarted run, an explicit detach, or after 20 consecutive timed-out
waits. Report any outstanding state.

Summarize the result, coverage, failures, limits, known or unknown usage, and
retained worktrees. A script can finish with failed agents. For a large result,
`resultPath` points to the durable data. Report only verified checks and outcomes.
