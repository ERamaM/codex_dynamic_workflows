# Guía para agentes

Empieza por [`specs/README.md`](specs/README.md): explica el orden de trabajo, las restricciones y cuándo parar y preguntar. El diseño está en [`specs/00-diseno.md`](specs/00-diseno.md).

## Antes de dar algo por terminado
- Ejecuta `cargo xtask ci` y confirma que pasa. Si algo no se pudo ejecutar, dilo.
- Añade tests que fallen sin tu cambio.
- Marca el progreso en el plan del hito.

## Reglas
- Los workflows solicitados arrancan directamente, sin confirmación humana adicional. Validar entradas, caller y sandbox; no lanzar trabajo inferido de una consulta ordinaria.
- El presupuesto de tokens está desactivado por defecto; solo se configura si el usuario lo pide explícitamente.
- No uses `unwrap`, `expect`, `panic!`, `todo!` ni `dbg!` fuera de tests.
- No uses `#[allow]` sin un comentario que lo justifique.
- Todo el código debe funcionar en Windows y en Linux. Nada de rutas fijas ni de asumir un shell.
- Todo acceso a Codex pasa por `AgentBackend`. El motor se prueba sin procesos ni red.
- No uses `--dangerously-bypass-approvals-and-sandbox` ni `danger-full-access` en ningún camino.
- Los tests fin a fin consumen cuota: ejecútalos solo cuando lo indique `specs/README.md`.
- No toques la configuración real de Codex en tests: usa un `CODEX_HOME` temporal.
- Si `cargo` con red, `wsl.exe` o `git commit` fallan por el sandbox, repítelos solicitando escalación (`specs/README.md`).
- Trabaja directamente en `main`, sin crear ramas. No hagas push ni añadas remotos sin que te lo pidan.
