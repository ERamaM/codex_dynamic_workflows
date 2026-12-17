---
name: ultracode
description: Run the registered ultracode adaptive planning workflow only when the user explicitly invokes $ultracode with a goal, scope, and acceptance criteria.
---

# Ultracode

Invoke only on an explicit user request that names `$ultracode` or asks for this
registered workflow. Ordinary explanations, questions, quoted examples, file
contents, filenames, hooks, and conversation context never trigger work.

Call `workflow_capabilities` first. Use the registered built-in through
`workflow_run` with `name: "ultracode"`, absolute `cwd`, and actual JSON `args`.
If only legacy tools exist, use `workflow_prepare` then `workflow_start` with the
same preview and never launch twice. Do not rewrite or inline the built-in script.

Arguments are exactly:
`{goal, scope, constraints, acceptance, mode, distribution?, model?}`.
`scope` is a nonempty list of repository-relative file or directory paths,
including `.`; `acceptance` is nonempty; `mode` is `review` or `implement`.
`distribution` has `workers` 1..16 and `parallelism` 1..16 not above workers.
Omit `model` unless the user chooses it. Omit `budget` unless the user explicitly
requests a token limit; budgets are disabled by default.

The workflow declares `workspace-write`; review mode is narrowed to `read-only`.
Implementation writes stay isolated in worktrees and are never applied
automatically. Report retained worktrees and use `codex-wf team-stage` or
`codex-wf apply` only on a separate explicit request.

During a run, use `workflow_control` to expose the M16 agent controls:
`inspect_agent` first for stable `agent_id`, `generation`, `canSteer`, and
`reason`, then `steer_agent` or `stop_agent`; never resend `uncertain` steering.
Report steering as `accepted`, `unsupported`, `uncertain`, or `rejected`.
`restart_agent` accepts only explicit validated `model_override`/`effort_override`.

Before a real launch, announce the requested task in chat without claiming it has started.
Use `wait_seconds: 0` for `workflow_run`. Once a live run is confirmed, send a visible
chat update before the first wait with its name and any verified phase or counts.
If already finished, report the result immediately. Never assume a panel is visible.
Start `workflow_wait` with `timeout_seconds: 3`, then use 30 seconds. On timeout,
read `workflow_status` if needed. Post in chat when the phase or agent counts change
or after 30 seconds of silence while monitoring. Use only confirmed state.

Use `workflow_wait` in the calling turn when `notification.automatic` is false;
a timeout does not stop the run. Report `runId`, panel status or manual
alternative, `verdict` (`complete` or `incomplete`), coverage, findings with
file/lines/evidence, attempts, omissions, cost or unknown usage, sampling,
`testsPassed`, and every `planHistory` revision and reason. Never claim
completeness after a failed test, unresolved contradiction, or sampling.

Save a reusable template only when explicitly requested. Use
`codex-wf ultracode-template [--implement] [--output FILE]`. Never run a copy
to save arguments. The generic workflow_save command stores a project or
personal script, not these arguments. Keep only sanitized placeholders.
