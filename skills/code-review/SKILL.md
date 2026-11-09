---
name: code-review
description: Run the codex-wf code review workflow when the user explicitly invokes this skill.
---

# Code review

Call `workflow_prepare` with `name: "code-review"`, the absolute `cwd`, and
`args` as a JSON object. Use `level: "medium"` unless another level is
specified; supported levels are `low`, `medium`, `high`, `xhigh`, and `max`.
`target` may be a revision, range, or path. If omitted, review changes against
HEAD, including untracked files. `ultra` uses Anthropic's cloud; `max` is the
closest supported level here. This workflow does not support PR numbers,
publishing comments, or applying fixes.

Token budgets are disabled by default. Omit the preparation `budget` field
unless the user explicitly requests a token limit; do not block reviewers or
verification with a limit chosen by the assistant.

Read the preview before starting. Preview origins are `builtin`, `project`, and
`personal`; `incluido` is accepted for legacy compatibility. If the origin is
neither `builtin` nor legacy `incluido`, or the sandbox is not `read-only`,
report its origin and permissions: a project or personal workflow can override
the bundled one. The user's explicit review request authorizes launch. Send the
exact token and preview to `workflow_start` directly, without a second
confirmation or elicitation. Do not silently change inputs. If a launch response
is lost, inspect that run before retrying; never duplicate a possibly live runner.
Expired or invalidated tokens require fresh preparation in the authorized scope.

Report the runId, dashboard status, or manual alternative. If
`workflow_start` returns `notification.automatic: false`, receive the result
using `workflow_wait` (45 seconds per call, up to 20 waits; stop if paused,
prepared, or the user asks), rather than asking the user to follow up. Do not
promise idle notifications; they require a hosted session. A timed-out wait does
not stop the run. Report from that envelope or `workflow_result`.

Always include `coverage`: agent attempts, failed or prevented checks, rounds,
stop reason, and limits. Distinguish `clean`, `findings`, `nothing-to-review`,
and `incomplete`. A failure or limit does not mean there are no defects. Preserve
the labels `UNVERIFIED`, `PLAUSIBLE`, and `CONFIRMED`: one verifier can never
confirm a finding. Do not dump complete traces.
