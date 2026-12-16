# Contributing to codex-wf

Start with the [build instructions](README.md#build-and-verify) and
[design notes](specs/README.md). For security issues, follow [SECURITY.md](SECURITY.md).

Use a conventional pull request title such as `fix(tui): preserve partial events`.
Describe the original behavior and add a regression test that fails before the fix.
Keep platform-specific code behind the relevant Rust configuration.

Run these checks at the repository root with cargo-deny and Gitleaks 8.30.1 installed.

```sh
cargo xtask ci
python3 scripts/test-publication.py
python3 scripts/check-secrets.py
```

On Windows use `python` if needed. Use a temporary Codex home and synthetic
inputs. Keep model calls out of ordinary tests. Real end-to-end checks require
explicit authorization and consume quota.

CI tests Windows and Linux. CodeQL reviews Rust, JavaScript, Python and
GitHub Actions. The Linux coverage job reports workspace totals in its run
summary. Include platform limitations and any skipped checks in the PR.
