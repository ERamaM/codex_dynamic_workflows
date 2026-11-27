---
name: workflow
description: Write and launch codex-wf workflows with background agents, a dashboard, and resume support when the user explicitly requests a workflow.
---

# Workflow

Use this skill when the user asks for a workflow. An ordinary analysis or
implementation request does not by itself authorize background agents or
additional model usage.

Read the [API and patterns](references/api.md) when writing a script. Explore
the repository as needed to choose concrete inputs and completion criteria. The
script directs task distribution; agents perform file operations. Preserve the
requested scope and choose the least permissive sandbox: `read-only` for
analysis; `workspace-write` only for authorized changes, preferably in
worktrees when multiple agents may write. Set scale to fit the task.

Token budgets are **disabled by default**. Omit `budget` from preparation unless
the user explicitly requests a token limit. Do not invent a token ceiling that
prevents requested agents or verification from starting. A user-requested budget
remains an optional control; it is never a hard cap on an active agent.

Before preparing, map the requested outcome to the evidence needed and each
agent's concrete inputs. For broad tasks, check that relevant areas have sources
and verifiable outputs; a simple task needs only a proportionate plan. Choose the
distribution after checking coverage. Follow multi-agent orchestration requested
or agreed in the conversation: encode real responsibilities and dependencies in
the script. Do not reduce it to one call to save usage or add filler agents. For
code evaluation, headers alone do not establish behavior: include complete
functions and relevant tests, or state what remains unevaluated. Do not silently
substitute sampling for a global evaluation.

Control cost by removing redundant context, grouping reads, or supplying
evidence from identified sources. Do not impose arbitrary call or line limits
that make the requested outcome infeasible. The engine budget limits new starts;
**it is not a hard cap for an active agent**. Review scope, evidence, permissions,
and a useful stopping criterion before preparing the workflow. `workflow_prepare`
validates the script and parameters, not whether the plan is sufficient. Read
[preparation and coverage](references/api.md#preparation-and-coverage) for broad
inspections or when inputs are not yet clear.

Save the script in the project and call `workflow_prepare` with `script_path`,
absolute `cwd` and `args`. Include `budget` only when the user explicitly requests
a token limit. Inline `script` is
also supported. Preparation validates without executing and returns `token`
and `preview`. Call `workflow_start` with that token and the exact preview. The
server provides the name, description, phases, permissions, path and reuse details
when resuming. The user's explicit execution request authorizes the workflow:
call `workflow_start` directly, without a second confirmation or elicitation.
This is the only launch behavior, not an optional mode. Preserve the exact
prepared inputs, preview and caller. If a launch response is lost or fails,
inspect that run before retrying; never duplicate a possibly live runner.
An expired or invalidated token requires fresh preparation in the same
authorized scope. Pass args as actual JSON values (object/array/number,
etc.), not encoded inside a string. Check the Args (JSON) line: `[4,5]` and
`"[4,5]"` are different types.

If the user wants to reuse it, `workflow_save` saves the script from a run this
caller has started, with `scope: "project"` or `"personal"`. The panel's `s` key offers 1 for
project or 2 for personal. The name comes from `meta.name`: letters, numbers,
hyphens, or underscores, with no paths or periods. Names are never overwritten;
choose a different one for a new version. `workflow_prepare` with `name`, `cwd`,
and `args` looks first for the nearest project workflow, then personal, then
workflows bundled in the binary. `code-review` is bundled; its skill activates
only when explicitly requested. Preview origins are `builtin`, `project`, and
`personal`; `incluido` is accepted for legacy compatibility. A project or
personal override shows its origin and sandbox in the prepared preview. Every
execution validates its inputs; no additional human confirmation is requested.

Explain the `runId`, whether the dashboard opened, and the manual command if it
could not open. The dashboard can pause, stop/restart agents, and show details;
quitting it with `q` leaves the runner active. `workflow_pause`,
`workflow_continue`, and `workflow_stop` control a live run. Continuing a pause
does not replay the journal. To resume an interruption, call `workflow_prepare`
with `resume_from`; it validates and starts directly. A completed run also requires
explicit `force: true`.

Check `notification` in the `workflow_start` response. With `automatic: true`,
the hosted session receives the id/status when it is free; then call
`workflow_result` to report. With `automatic: false`, direct Codex has no idle
notification: call `workflow_wait` to receive the result in this turn instead
of asking the user to follow up. Each wait lasts 45 seconds by default (maximum
50); if it times out while still running, repeat up to 20 times. Stop waiting if
paused, prepared, the user asks, or the limit is reached; report the pending
state and how to resume. Exhausting or cancelling a wait does not stop the
runner. If the user explicitly asked to leave it disconnected, you may end the
turn by stating that direct Codex will not send an automatic notification.
`workflow_status` checks status, `workflow_list` locates runs, and
`workflow_open` reopens the dashboard. Do not promise an idle notification
without a hosted channel.

Write the report from the `workflow_result` envelope: useful outcome, coverage,
failures, applied limits, known/unknown usage, and retained worktrees with their
paths. Do not dump complete logs or intermediate data. A result over 64 KiB on
disk is referenced by `resultPath`; do not confuse its path with its contents.
A completed script can contain failed agents, so distinguish the two statuses.
Do not invent native checks, window focus, notification delivery, or costs.
