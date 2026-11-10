# Security

codex-wf 0.1.0 is experimental. Supported findings from the publication review
have [reproductions and repairs](docs/bug-audit-2026-11-09.md), but native acceptance
still blocks production; see the [report](docs/publicacion.md).
There is no defined version support policy or repair SLA.

## Trust boundaries

An explicit execution request authorizes a workflow and its sandbox ceiling; it does not guarantee
that its code or the reviewed repository is safe. Use trusted repositories,
the least permission needed, and inspect project agent types or workflows that
override bundled definitions. Worktree creation runs Git before Codex. Internal
Git commands disable hooks and fsmonitor without changing Git configuration.
Post-run inspection uses the recorded Git directory and refuses changed worktree
metadata. Other configured Git helpers and filters can still run on the host.

MCP checks run ownership for reads, controls, saves, and resumes. Hosted runs
belong to their verified host and thread. Direct runs belong to the originating
connection and its client-supplied thread identifier when present. Local CLI
commands can access saved runs after a direct MCP connection closes. Saving via
MCP requires an owned run that has started. Static references in a prepared
preview are checked by origin and digest at start and at runtime. Dynamic
references are resolved at runtime within the declared sandbox ceiling.

Monitor approvals record the canonical working directory and reject directory
links during preparation and launch checks. The filesystem and subprocess APIs
perform those checks separately from starting a command, so protect the working
directory from concurrent changes by other local processes.

The token budget is not a hard spending cap. Active agents can exceed it;
unknown usage and interruptions limit accounting accuracy.

## Data that must remain private

- Codex authentication and configuration, `.env`, private keys, and certificates.
- `~/.codex-wf` state, prompts, journals, traces, and tool output.
- Private test homes and unsanitized diagnostic material.

Ignored files still exist on disk: `.gitignore` does not encrypt them, prevent
`git add -f`, or remove them from history. Gitleaks scanning reduces publication
risk; it cannot prove that no secret exists or check credentials against external
services.

## Reporting a vulnerability

Do not publish credentials, private prompts, or an exploit containing user data
in a public issue. Contact the maintainer through a private channel; this
repository does not yet define a security email address. Share the version or
commit, platform, impact, and a minimal reproduction using synthetic data. If a
credential is exposed, revoke or rotate it before cleaning up files. Deleting a
file in a new commit does not remove the secret from history.
