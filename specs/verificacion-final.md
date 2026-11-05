# Verificación final

Estado: M0 en curso; producto aún sin implementar. Rama `main`.

## Evidencia ejecutada (Windows, 2026-11-05)

- Espacio libre inicial: C: 37 592 920 064 bytes; D: 49 711 722 496 bytes.
- `cargo xtask ci`: fmt, clippy, dos tests y doc pasan; falla porque falta `cargo-deny`. Instalación local en `.tools` en curso, con escalación tras fallo de red del sandbox.
- Codex nativo: `codex-cli 0.166.0`. `CODEX_HOME` aislado, autenticación copiada sin imprimirla ni cambiar el original; directorio excluido de Git.
- `codex exec --json --sandbox read-only --ephemeral --skip-git-repo-check -C $env:CODEX_WF_REPO -`, stdin `Responde OK`: exit 0, thread.started, turn.started, agent_message `OK`, turn.completed con uso de tokens.

## WSL: bloqueo de requisitos

`wsl.exe -d Ubuntu -e bash -lc 'command -v cargo; command -v musl-gcc; command -v codex; codex --version; codex login status; df -h /'`: sandbox E_ACCESSDENIED, repetido con escalación. No hay cargo, rustup, gcc ni musl-gcc en PATH ni en las ubicaciones comprobadas. Codex resuelve a `/mnt/c/.../npm/codex` y falla `exec: node: not found`; no hay ejecutable `~/.local/bin/codex`.

Se creó la copia `~/code/dynamic_workflow` con el clone local prescrito por M0. No se instalaron paquetes que requieran sudo ni se inició sesión. El usuario debe preparar los requisitos indicados en M0 T1. No se invoca el Codex de Windows para realizar trabajo Linux.

## Reglas de avance y decisiones

- Se aplica la instrucción actual de trabajar en main; sustituye el objetivo anterior limitado a M0 en otra rama.
- `AGENTS.md` del mensaje menciona un diseño inexistente en `docs/superpowers/specs/`; se leyó el diseño vigente `specs/00-diseno.md` señalado por el AGENTS.md del repositorio.
- M1 exige aceptación de M0. El CI WSL pendiente es un bloqueo técnico, no una comprobación exclusivamente humana; no se dará por superado ese gate.
- Se continúa todo M0 que no dependa de WSL. M1–M7 siguen pendientes del gate anterior, sin resultados simulados.

## Criterio §1

No cumplido: todavía no existe runner, panel, integración ni paquete. `cargo xtask package` y `smoke` todavía no están implementados. No hay zip de producto ni instalación autorizada en la configuración real.
