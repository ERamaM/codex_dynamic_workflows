# M0: Verificación

**Estado:** verificación automatizada completada; pasos manuales documentados · **Rama:** `main` · **Diseño:** §4, §7, §9, §10

Todas las casillas sin marcar tienen justificación en `M0-resultados.md` y `verificacion-final.md`; no indican resultados positivos.

**Objetivo:** responder con evidencia a las incógnitas de §4 antes de escribir el motor.

**Resultado:** `specs/M0-resultados.md`, fixtures en `crates/wf-codex/tests/fixtures/` y scripts desechables en `spikes/m0/`.

**Coste:** usa prompts mínimos, como "Responde OK". Si una prueba necesita más de 20 agentes, pregunta antes.

Para cada pregunta, anota en `M0-resultados.md`: versión de Codex, entorno, comando exacto, salida relevante, conclusión y decisión. Escribe "no comprobado" si no pudiste comprobarla.

## Tarea 1: Preparar WSL

**Lo prepara el usuario antes de empezar:** `build-essential`, `musl-tools`, rustup, el binario de Codex para Linux en `~/.local/bin/codex` y el inicio de sesión. Si falta algo, sigue las reglas de bloqueos: trabaja en Windows y anota lo pendiente en WSL.

- [x] Comprueba desde `bash -lc` que la toolchain de `rust-toolchain.toml` se instala y que `musl-gcc` existe. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [ ] Comprueba que `command -v codex` no apunta a `/mnt/c`, que `codex --version` coincide con Windows y que hay sesión iniciada (`codex login status`). **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [x] Crea la copia de WSL: `git clone $CODEX_WF_WINDOWS_REPO ~/code/dynamic_workflow`.
- [x] Instala `cargo-deny` y ejecuta `cargo xtask ci` en esa copia. Debe pasar. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Commit: `chore(m0): document WSL setup` con los pasos en `README.md`. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)

## Tarea 2: Eventos y salida estructurada de `codex exec`

Haz esto en PowerShell y en WSL:

- [ ] Captura `codex exec --json --sandbox read-only --ephemeral --skip-git-repo-check` con prompt por stdin, y guárdalo como `exec-simple.jsonl`. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Repite con `--output-schema`: `exec-schema.jsonl`. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Provoca una llamada a herramienta: `exec-tool.jsonl`. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Provoca una escritura denegada en `read-only`: `exec-denied.jsonl`. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Provoca un modelo inválido: `exec-failed.jsonl`. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Interrumpe un proceso en ejecución y anota lo emitido y su código de salida. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [x] Revisa las fixtures antes de versionarlas: sin credenciales, datos personales ni rutas privadas innecesarias. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Documenta qué evento indica inicio, herramienta, tokens, mensaje final, éxito y fallo. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Commit: `test(m0): capture codex exec fixtures`. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)

**Decisión:** aplica el criterio de §4. Cambia a `app-server` solo si no se puede saber que un agente sigue vivo o cómo terminó; en ese caso, para y consulta. Si faltan tokens o herramientas, sigue con esos datos como no disponibles.

## Tarea 3: Worktree

- [ ] Ejecuta `codex exec --worktree` con un cambio mínimo en un repo temporal de prueba, en ambos entornos. **Justificado:** Windows comprobado; Linux autenticado D2. V1 gestiona worktrees propios con Git, probado en ambos sistemas.
- [ ] Anota dónde se crea, si los eventos dan su ruta y rama, y quién debe limpiarlo. **Justificado:** Windows comprobado; Linux autenticado D2. V1 gestiona worktrees propios con Git, probado en ambos sistemas.
- [ ] Prueba fuera de un repo Git y anota el error: `exec-worktree-no-git.jsonl`. **Justificado:** Windows comprobado; Linux autenticado D2. V1 gestiona worktrees propios con Git, probado en ambos sistemas.

**Decisión:** si `codex-wf` no puede obtener la ruta, crea el worktree él mismo con `git worktree add` y lanza `codex exec -C <ruta>`. Si tampoco es fiable, retira `isolation` de v1 y actualiza el diseño.

## Tarea 4: Skill, MCP y aprobación

Crea en `spikes/m0/mcp` un servidor MCP mínimo con `rmcp`, con una herramienta `ping`. Regístralo con un `CODEX_HOME` temporal, sin tocar la configuración real.

- [ ] Comprueba si `$nombre` invoca una skill en la TUI de Codex. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Comprueba si el servidor puede pedir aprobación mediante elicitation. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Registra qué ve el usuario en el aviso de aprobación normal de una herramienta MCP. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Vuelca el entorno que recibe el servidor, con y sin `env_vars`, sin registrar valores secretos: `WT_SESSION`, `WSL_DISTRO_NAME`, `TMUX`, `TMUX_PANE`. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.
- [ ] Comprueba si `-c mcp_servers.<nombre>.enabled=false` desactiva el servidor en `codex exec`. **Justificado:** D2: autenticacion/modelos Linux pendientes; Windows consta en M0-resultados y cierre final.

**Decisión:**
- Si no hay elicitation, usa la alternativa de §9.
- Si `$nombre` no funciona, usa el mecanismo real y actualiza el diseño.
- Si `-c ... enabled=false` no sirve, encuentra otra forma de impedir la recursión. Sin ella, M2 no puede cerrarse.

## Tarea 5: Procesos y panel

- [ ] Desde el servidor MCP del spike, abre un panel con las órdenes de §10 en PowerShell y WSL, y comprueba `move-focus`. **Justificado:** P1/P2: aceptacion de split/foco y cierre de la terminal real; pruebas automatizadas y degradacion documentadas.
- [ ] Comprueba lo anterior con el sandbox por defecto de Codex. **Justificado:** P1/P2: aceptacion de split/foco y cierre de la terminal real; pruebas automatizadas y degradacion documentadas.
- [ ] Lanza desde el MCP un proceso desacoplado que escriba un latido cada segundo. Cierra Codex y comprueba si sigue vivo, en ambos entornos. **Justificado:** P1/P2: aceptacion de split/foco y cierre de la terminal real; pruebas automatizadas y degradacion documentadas.
- [ ] En WSL, cierra la última ventana y comprueba si el proceso sigue vivo. **Justificado:** P1/P2: aceptacion de split/foco y cierre de la terminal real; pruebas automatizadas y degradacion documentadas.

**Decisión:**
- Si el panel no abre con ese sandbox, documenta la configuración necesaria y que `install` debe aplicarla o avisar.
- Si el proceso muere en Windows, prueba `CREATE_BREAKAWAY_FROM_JOB`.
- Si WSL lo detiene, acepta `interrupted` y documenta el comportamiento.

## Tarea 6: Aviso al terminar

Es la prueba de la que depende M6. Usa una sesión interactiva real de la TUI, inactiva, en un terminal lanzado para ello con un `CODEX_HOME` de pruebas. Si no puedes operar una TUI interactiva, usa `thread/queue/*` sobre `app-server` como aproximación y anota que falta la prueba manual.

- [ ] Comprueba si `codex queue` sin `--resume` inicia un turno por sí solo en una sesión inactiva, y qué ocurre si está ocupada o cerrada. **Justificado:** Windows nativo M6 comprobado; despertar Linux autenticado pendiente D2.
- [x] Averigua cómo puede conocer el servidor MCP el id de la sesión que lo llamó. Prueba primero el payload de los hooks `SessionStart` y `UserPromptSubmit`. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Averigua cómo detectar que una sesión se ha cerrado. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Comprueba si `codex sandbox` puede ejecutar un comando de larga duración con salida por stdout, para los monitores. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)

**Decisión:**
- Si `codex queue` despierta la sesión, M6 usa ese mecanismo.
- Si no, prueba `thread/queue/start` y luego el hook `Stop`. El hook solo sirve mientras la sesión esté activa, y en ese caso M6 se entrega con esa limitación documentada.
- Si nada funciona, **no construyas M6**: anótalo en `verificacion-final.md` y pasa a M7. M4 usa entonces la alternativa de §9 (consulta con `workflow_result`) y se anota que §1 no se cumple del todo.

## Tarea 7: Límites de API

- [x] Lanza 6 agentes mínimos a la vez y anota errores 429 y tiempos. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Solo si lo anterior va bien, repite con 16. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)

**Decisión:** ajusta el valor por defecto si 6 provoca errores frecuentes. Anota el error exacto para que M2 lo trate como reintentable.

## Tarea 8: Binarios estáticos

- [x] Compila la prueba de QuickJS para `x86_64-unknown-linux-musl` en WSL y comprueba con `ldd` que es estática. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Compila para Windows con `+crt-static` y comprueba con `dumpbin /dependents` que no requiere `VCRUNTIME` ni `ucrtbase`. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)
- [x] Comprueba que `rmcp` y el resto de dependencias compilan en esos targets. (Evidencia y alcance por entorno: verificacion-final.md; no se extrapolan modelos Linux.)

**Decisión:** si un target falla por una dependencia, cámbiala. Si no hay forma, anota la dependencia de ejecución mínima y documéntala en M7.

## Aceptación

- [x] Todas las preguntas de §4 tienen respuesta o constan como "no comprobado" con motivo.
- [x] Las fixtures están versionadas y sin datos sensibles.
- [x] `00-diseno.md` y los planes M1 a M5 reflejan las decisiones, incluida la versión mínima de Codex.
- [x] `cargo xtask ci` pasa en Windows y WSL (base M0 9f28bc1).
