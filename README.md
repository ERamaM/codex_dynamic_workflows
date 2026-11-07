# codex-wf

Dynamic workflows para Codex: un script reparte el trabajo entre muchos agentes en segundo plano, con un panel en la terminal y reanudación. Funciona en PowerShell y en WSL bash.

**Estado:** M0–M5 implementados con CI Windows/WSL: workflows guardados,
presupuesto y limpieza disponibles. E2E Windows comprobados; Linux requiere login.
M6 añade monitor y loop en sesiones `codex-wf session` (Codex 0.167+).
Todavía no hay zip instalable; falta M7.
Ver [verificación actual](specs/verificacion-final.md), [plan](specs/README.md) y [diseño](specs/00-diseno.md).

## Preparar el entorno de desarrollo

Requiere Rust 1.99 (rust-toolchain.toml) y herramientas C/C++ del sistema para
compilar. Para ejecutar agentes hace falta Codex nativo y login válido. Git,
Windows Terminal y tmux amplían funciones. El paquete sin herramientas de
desarrollo se completa en M7. No hace falta Node para codex-wf.

**Windows:** Visual Studio Build Tools con C++.

**WSL:** copia Git dentro del filesystem Linux, con compilador C y Codex nativo;
no compiles en /mnt/d ni ejecutes el shim de Codex de Windows. Mantén el repo
fuera de OneDrive. Cargo-deny debe estar disponible para CI.

```text
cargo build --locked -p codex-wf
```

El ejecutable queda en target/debug/codex-wf.exe (Windows) o target/debug/codex-wf
(Linux). Sigue la [guía](docs/guia.md) para instalar, probar un workflow sin cuota,
aprobar agentes, guardar, reanudar y desinstalar. Consulta
[solución de problemas](docs/solucion-de-problemas.md) para login, rutas y panel.
Los [ejemplos](examples/) se validan con parse_script; revision.js consume dos
agentes y requiere alcance concreto y aprobación.

## Comprobaciones

```bash
cargo xtask check   # formato y lints
cargo xtask ci      # además: tests, documentación y dependencias
```

Los tests normales no invocan Codex. Los E2E ignorados requieren el gate autorizado
y CODEX_WF_E2E=1 con CODEX_HOME temporal; no se ejecutan por rutina. No se hace
push ni se añaden remotos sin petición expresa.
