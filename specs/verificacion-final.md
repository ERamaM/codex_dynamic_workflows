# Verificación final

**Estado actual: M0 automatizado y M1 completados; continúa M2.**
Fecha: 2026-11-06. Rama `main`. No hay producto completo ni zip todavía.

## M2 en curso: backend y runner

T1–T3: commits 47967af, 1827c01 y 9cefe72. CI nativo WSL pasa sobre 9cefe72:
normalización de fixtures reales, stdin grande Unicode, cwd con espacios, cancelación y
destrucción del futuro que matan también al hijo, y worktrees Git temporales.
T4: runner, CLI y canal local implementados; nueve pruebas de runner más la suite Windows
pasan con `cargo test --workspace --all-features --locked` (escalación para helpers/Git).
`cargo xtask check` pasa. Aún falta cerrar CI/E2E de M2 y los hitos M3–M7.

El canal usa named pipe con DACL protegida de derechos exclusivos del propietario en Windows,
y socket Unix 0600 en Linux; mensajes de hasta 64 KiB y timeout de cinco segundos.
`status` usa el lease del kernel, no confía en que el PID siga perteneciendo al runner.
Se verificaron pausa/continuación, parada/reinicio individual, exclusión de segundo runner,
detección de interrupción, reanudación sin otra llamada al backend y aviso de ediciones parciales.

Decisión de entorno M2: `CREATE_BREAKAWAY_FROM_JOB` falló con acceso denegado dentro y fuera
del sandbox. Se usa la alternativa de proceso desacoplado sin breakaway y un aviso persistente.
La prueba de devolución rápida con runner aún activo pasa; supervivencia al cierre completo
del anfitrión Windows queda como paso manual, sin prometerla. El sandbox también puede detener
el lanzamiento de helpers compilados sin devolver error inmediato: la suite escalada terminó
en segundos y pasó; el intento atascado se detuvo, sin contar su resultado como verde.

Última medida de C: 5 468 299 264 bytes. Se mantiene el veto a nuevas compilaciones por debajo
de 5 GB y se limpiarán targets propios antes del siguiente hito. No se borran cachés ajenas.

## M1: implementación y gate cerrado

Fuente validada: **ec82e17**. `cargo xtask ci` ejecutado y verde en **Windows y WSL**:
62 tests (43 engine, 10 store, 5 core, 2 spike, 2 xtask), clippy, fmt, doc y cargo-deny.
Windows añade `.tools/bin` al PATH; WSL usa `spikes/m0/wsl-env.sh` en su copia local,
sin ejecutar binarios Windows. `cargo tree -p wf-engine --depth 1 --locked` confirma
que el motor no depende de wf-codex ni de terminales.

Implementado: tipos/límites/AgentBackend, claves canónicas, metadatos por AST sin ejecutar,
compilación preventiva de sintaxis, runtime QuickJS con agent/parallel/pipeline/phase/log/args/budget,
memoria y watchdog, rechazo de reloj/azar/imports y permisos superiores al techo aprobado;
planificador con concurrencia, pausa/parada, reintentos, inactividad y validación local;
journal fsync, bloqueo del kernel, reparación de colas truncadas y reanudación por contenido.

Prueba integrada: mismo directorio y journal, mismo resultado al reanudar, cero llamadas al backend
y sin volver a cargar tokens. Propiedades con órdenes de finalización y fallos arbitrarios.
Escrituras compartidas no reutilizan tras una ejecución real anterior ni si el journal conserva
una escritura interrumpida que el script nuevo omite. Worktrees usan un verificador inyectado;
la implementación Git real llega en M2. Los tests de motor no lanzan procesos ni usan red.

Commits por tarea: edd1f3e (core), 330ecf7 (meta), fbcd198 (runtime), 267a432 (scheduler),
bd5099a (store), e68d865 (reuse), ec82e17 (límite visible aunque el script lo capture).

Decisiones adicionales sin consultar:

- jsonschema 0.60 arrastraba borrow-or-share con MIT-0 y CI lo rechazó. Se sustituyó por
  jsonschema 0.18.3 con drafts 2019/2020, sin HTTP ni archivos; deny.toml no cambió.
  Se rechazan referencias externas antes de lanzar agentes y se preservan los `$ref` que son datos en const.
- Las dependencias internas incluyen versión 0.0.0 para satisfacer el veto a wildcards.
- Perfiles dev/test sin debug completo ni incremental para acotar disco; release intacto.
  Al bajar C: de 10 GiB, cargo clean retiró 5.9 GiB Windows y 2.5 GiB del target propio Linux.
  ReTrim de D: falló por permisos de administrador incluso con escalación; no se insistió ni se apagó WSL.
  Última lectura antes de M2: C: 10 540 220 416 bytes. Se sigue vigilando el umbral de 5 GB.

Pendiente real: backend/CLI de agentes, panel, MCP, instalación, acabado, monitor/loop y paquete (M2–M7).
El ejecutable actual sigue siendo el esqueleto hasta M2; no se presenta el motor como aplicación terminada.
E2E Linux requiere renovar autenticación de su entorno aislado: el token Linux existente está caducado.
Las pruebas interactivas y la asociación con una sesión TUI siguen pendientes, no bloquean las unidades del motor.

## Reanudación: el bloqueo de toolchain está resuelto

La conclusión anterior de que se habían agotado las alternativas fue incorrecta.
Se instaló Rust 1.99.0 y se extrajeron paquetes oficiales Ubuntu en un sysroot del usuario,
con GCC, binutils, glibc y musl. Sin sudo, cambios del sistema ni relajación de políticas.
Los scripts reproducibles están en `spikes/m0/bootstrap-wsl.sh` y `wsl-env.sh`.

- `wsl.exe -d Ubuntu -e bash $CODEX_WF_WINDOWS_REPO/spikes/m0/bootstrap-wsl.sh`: pasa,
  incluyendo compilación/ejecución de un programa C normal y estático musl.
- CI Linux sobre 9f28bc1, con wsl-env.sh: **cargo xtask ci pasa**, cuatro tests, docs y deny.
- `check-linux-static.sh`: build release x86_64-unknown-linux-musl pasa; ldd: statically linked;
  el binario devuelve undefined,undefined,undefined con --quickjs.
- Codex Linux 0.166.0 y cargo-deny 0.20.2 nativos instalados en ~/.local/bin desde
  releases oficiales con sus digests SHA-256 verificados. No se invoca Codex Windows desde Linux.
- Capturas Linux reales recogidas: la autenticación Linux existente está caducada
  (turn.failed: access token could not be refreshed). Requiere iniciar sesión para E2E;
  no impide implementar ni probar el motor con backend falso. No se comparten homes entre entornos.
- Los ensayos de TUI, aprobación, cierre y entrega real siguen siendo pasos manuales.
- M1 T1: tests rojos por símbolos ausentes, luego cinco tests verdes; check y tests workspace
  pasan en Windows. AgentBackend usa Future boxed explícito: async-trait generaba un atributo
  double_must_use que falla con los lints de Rust 1.99; no se relajó el lint.

El resto de este documento conserva el registro anterior **como historial**, no como matriz
vigente de bloqueo. B1 y la conclusión de que M1–M7 no pueden iniciarse están superados.

## Registro histórico de la primera ejecución

## Comprobaciones ejecutadas

Detalle, comandos, salidas y decisiones: [M0-resultados.md](M0-resultados.md),
spikes/m0/evidence.json y fixtures Windows en crates/wf-codex/tests/fixtures/.
Python solo se usa para los spikes de desarrollo, no para el producto diseñado.

| Entorno y comando | Resultado |
|---|---|
| Windows, cargo xtask check | Pasa fmt y clippy -D warnings, sin relajar lints |
| Windows, cargo test --workspace --locked | Pasa: 4 tests (2 nuevos del spike, 2 existentes) |
| Windows, cargo xtask ci con .tools/bin en PATH | Pasa con escalación por lock de cargo-deny; incluye tests, doc y políticas |
| Windows, mismo CI en sandbox | Falla solo cargo-deny: advisory-dbs en ruta de solo lectura |
| WSL, cd ~/code/dynamic_workflow && cargo xtask ci | Falla: cargo: command not found, incluso con escalación |
| Codex Windows --version y login aislado | 0.166.0, sesión ChatGPT válida |
| python spikes/m0/capture.py <codex> <home> | Texto/esquema, errores y eventos reales; lotes 6/6 y 16/16 exit 0, sin 429 |
| python spikes/m0/supplement.py <codex> <home> <probe> | Worktree y MCP en home aislado; herramientas bloqueadas por aprobación never |
| python spikes/m0/disable_probe.py <codex> <home> | Habilitado arranca servidor; enabled=false no arranca; ambos exec exit 0 |
| python spikes/m0/env_probe.py <codex> <home> <probe> | Sin env_vars no hereda centinelas; con env_vars hereda los cuatro |
| python spikes/m0/rpc_probe.py <codex> <home> <probe> | Ping real y queue/add → turn/started → turn/completed, exit 0 en app-server |
| codex sandbox powershell.exe -NoProfile -NonInteractive -Command '1..3 ...' (completo en M0-resultados.md) | Exit 0, tres ticks en tres segundos |
| RUSTFLAGS='-C target-feature=+crt-static' cargo build -p m0-probe --release --locked --target x86_64-pc-windows-msvc | Pasa, rmcp y QuickJS Windows |
| dumpbin /dependents target/x86_64-pc-windows-msvc/release/m0-probe.exe | DLL del sistema; sin VCRUNTIME ni ucrtbase |
| Ejecutable estático del spike --quickjs | undefined,undefined,undefined (process, fetch, require) |
| Windows, cargo xtask package; cargo xtask smoke | Ambos exit 2: xtask todavía solo tiene check y ci |

El CI de este estado verifica el esqueleto y el spike, **no M1–M7**.
No se ejecutaron E2E de hitos futuros ni se simularon resultados.
Se comprobó que no quedaron procesos m0-probe.exe tras los probes RPC.

## Bloqueos reales y pasos manuales

**B1 — requisitos WSL ausentes (técnico).**
No se encuentran cargo, rustup, gcc ni musl-gcc en PATH ni en las ubicaciones comprobadas.
No existe ~/.local/bin/codex; el shim Windows /mnt/c/.../npm/codex falla node: not found.
Faltan los prerrequisitos que M0 T1 atribuye al usuario: paquetes que necesitan sudo,
rustup y Codex Linux con inicio de sesión. No se instaló Node como atajo ni se cruzaron runtimes.
La copia local existe en ~/code/dynamic_workflow. El origin que creó automáticamente el clone
prescrito se eliminó para respetar la prohibición de añadir remotos. La copia queda sin remotos.

Pasos del usuario en WSL: instalar build-essential y musl-tools, rustup con Rust 1.99.0,
Codex Linux nativo en ~/.local/bin/codex, iniciar sesión, instalar cargo-deny y ejecutar
cargo xtask ci en la copia local actualizada. Codex Linux deberá coincidir con Windows.
Después se podrán hacer las capturas Linux y la prueba musl/ldd de M0.

**B2 — aceptación interactiva y aprobación (manual).**
Los intentos reales m0-probe ping y approve desde exec emiten:
MCP tool call requires approval, but approval policy is never.
No se relajó esa política. Falta operar una TUI de pruebas para verificar $nombre,
elicitation, aviso normal y rechazo, hooks de sesión y su cierre.
También falta lanzar el panel desde MCP con sandbox por defecto, volver el foco,
cerrar Codex y medir si el runner sobrevive. En WSL, repetir y cerrar su última ventana.
El ping directo no equivale a aprobación por una persona ni a esos ensayos.

**B3 — entrega a sesión real (manual/técnico).**
queue/add funciona en un app-server propio. Aún no prueba codex queue con TUI inactiva,
ocupada o cerrada, ni cómo el MCP identifica esa sesión. No se habilita M6 con esa evidencia.
No se concluye inviabilidad: sigue pendiente el gate M0 T6.

## Matriz de todo el trabajo restante

Cada casilla pendiente de los planes está justificada aquí y, en M0, por la sección
de su tarea en M0-resultados.md. Ninguna se marca como implementada.

| Plan / tareas | Motivo y condición para continuar |
|---|---|
| M0 T1 | B1: preparación usuario y CI Linux |
| M0 T2 | Windows capturado; Linux B1. Herramientas shell/escritura bloqueadas por política |
| M0 T3 | Creación y limpieza Windows comprobadas; edición por agente B2; Linux B1 |
| M0 T4 | Ping, desactivación y env_vars comprobados; skill/elicitation/aviso B2; Linux B1 |
| M0 T5 | Panel desde MCP y supervivencia B2; cierre de WSL B1/B2 |
| M0 T6 | Aproximación app-server y stdout sandbox Windows comprobados; TUI/hooks/cierre B3/B2; Linux B1 |
| M0 T7 | Lotes Windows terminados; Linux B1. No se inventa un error 429 |
| M0 T8 | Spike estático Windows comprobado; musl/ldd B1; futuras dependencias aún sin implementar |
| M1 T1–T6 | Tipos, parser, runtime, scheduler, store, reanudación: gate técnico M0/CI Linux bloqueado B1 |
| M2 T1–T5 | Adaptador, procesos, worktrees, runner/control, E2E: requieren M1; Linux B1 |
| M3 T1–T3 | Modelo, vistas, controles: requieren M2; aceptación terminal B2 y Linux B1 |
| M4 T1–T5 | MCP de producto, panel, skill, install/doctor, aviso: requieren M3; aceptación B2/B3 |
| M5 T1–T4 | Guardados, budget, limpieza, guías/ejemplos: requieren M4; no documentar comandos como existentes |
| M6 T1–T4 | Delivery, scheduler, monitor, herramientas/skills: requieren M4 y gate M0 T6 pendiente B3 |
| M7 T1–T4 | Assets/install, paquete, smoke, documentación: requieren M5; Linux y smoke bloqueados B1 |

## Decisiones y restricciones

- La orden actual sustituye el antiguo alcance M0 en otra rama. Se trabaja en main.
- Se leyó specs/00-diseno.md; la ruta histórica docs/superpowers/specs/2026-11-05-codex-dynamic-workflows-design.md no existe aquí.
- Se mantienen exec, tokens y concurrencia del diseño; no hay razón medida para cambiar a app-server.
- M2 gestionará worktrees propios: exec no informa ruta/rama; no combinar worktree y ephemeral.
- Se probó la desactivación MCP; no usar autoaprobación para eludir B2.
- M4 mantiene consulta de resultado hasta probar aviso; M6 pendiente, sin simular entrega.
- Solo se usó CODEX_HOME aislado, con autenticación copiada sin mostrarla; la copia auth.json se eliminó al finalizar. Privados y herramientas locales ignorados por Git. No se instaló nada en la configuración real.
- Escalación tras fallos reales cargo/red, WSL y .git. Un intento de generar esquema experimental agotó el plazo del revisor sin veredicto; el único reintento permitido tuvo éxito.
- Sin flags prohibidos, push ni cambios de política. Lints y deny.toml intactos.
- Espacio inicial C: 37 592 920 064 bytes, D: 49 711 722 496. Después: C: 28 143 181 824, D: 47 922 106 368; sobre umbrales de clean/parada. Target fuera de OneDrive.

## Criterio §1 y entrega

No cumplido: aún no hay runner, panel de producto, reanudación, integración ni paquete.
No hay zip en dist ni orden de instalación que pueda darse como válida.
Los planes conservan todas sus tareas: no se retiró alcance para aparentar cierre.
La continuación requiere resolver B1; los pasos exclusivamente humanos B2/B3 no se
confunden con ese bloqueo técnico. No queda una tarea de implementación habilitada por
el orden obligatorio hasta aceptar M0. Entrega bajo la condición (b), no como producto terminado.
