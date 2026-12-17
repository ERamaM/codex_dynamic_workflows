# Verificación final

## M23 · Aceptación integral y distribución

Candidato c387fbed verificado en Windows y Ubuntu WSL, incluidas instalación y desinstalación aisladas. Dictamen experimental con 47 de 49 criterios acreditados offline. Pendientes el rendimiento de cancelación y la matriz nativa. [Evidencia](evidence/v3/M23.md).

## M22 · Catálogo, distribución y plugins

Catálogo con instalación versionada, firma, ejemplos y exportación portable. CI offline Windows y Ubuntu WSL superada. [Evidencia](evidence/v3/M22.md).

## M21 · Canales y automatización reactiva

Canales por propietario, cola durable, fuentes y reglas explícitas. Pruebas offline en Windows y WSL superadas. [Evidencia](evidence/v3/M21.md).

## M20 · Cuota, caché y selección de modelos

Alarmas de cuota, agrupamiento, selección declarativa e inspector local. Las políticas permanecen apagadas por defecto. CI Windows y WSL superada. [Evidencia](evidence/v3/M20.md).

## M19 · Checkpoints y reanudación selectiva

Checkpoints de fase, restauración de worktrees, bifurcación y comparación. CI local en Windows y WSL superada. [Evidencia](evidence/v3/M19.md).

## M18 · Planificación adaptativa

Planificación explícita, revisión, control y plantillas. CI offline Windows y WSL superada, con una repetición por timeout MCP en WSL. [Evidencia](evidence/v3/M18.md).

## M17 · Equipos y tareas compartidas

Tablero de equipo, mensajes, operaciones con concesión y staging privado de tareas verificadas. `cargo xtask ci` correcto en Windows (721) y Linux (730). Sin ejecutar órdenes del proyecto de destino. [Evidencia](evidence/v3/M17.md).

## M16 · Control y dirección de agentes

Control por generación y dirección de turnos sobre app-server. Pruebas sin cuota, Windows 674 y Linux 683 con `cargo xtask ci`. Sin prueba de efecto real del modelo. [Evidencia](evidence/v3/M16.md).

## M15 · Integración en Codex

Integración MCP con resumen paginado, progreso por conexión, panel opcional y plugin local. `cargo xtask ci` correcto en Windows (637) y Linux (646). Visualización nativa pendiente de comprobación. [Evidencia](evidence/v3/M15.md).

## M14.5 · Viabilidad sin fork

Diagnóstico, transporte MCP, simulación de sesiones y superficies de reserva. CI superada en Windows y WSL. Interacción nativa pendiente. [Evidencia](evidence/v3/M14.5.md).

## Estado activo de v2

Las secciones M9–M14 registran la verificación del código v2. A partir de
«Endurecimiento tras la revisión de seguridad» se conserva el historial de
v0.1.0. El prototipo de M0 queda fuera del workspace activo.

## M14 — Remediación de auditoría v2

- Las siete tareas se integraron en `e455916`, `81d3995`, `5fbac0b`,
  `54dd66e`, `3673ad8`, `5149937` y `d1e4aeb`. Las regresiones RED→GREEN
  y las comprobaciones por tarea están en el [plan de M14](M14-remediacion-v2.md).
  La primera CI de WSL detectó un módulo de pruebas de `xtask` situado antes
  de código de producción. El cambio de orden quedó en `68f6e20`.
- `cargo xtask ci` pasó en Windows (589 tests) y Ubuntu/WSL (596 tests)
  sobre `68f6e20`. Incluyó formato, Clippy, tests, documentación y las cuatro
  políticas de `cargo-deny`. Los logs se guardaron en
  `.test-homes/m14-68f6e20-windows-ci.log` y `.test-homes/m14-68f6e20-wsl-ci.log`.
- Los fixtures inspeccionaron los esquemas de los cinco workflows integrados,
  las ACL del socket, frames para hilos concurrentes y el drenado durante
  aprobaciones. La conexión AppServer admite un máximo de 8 MiB. La cola
  reserva capacidad para eventos críticos y diagnostica los deltas omitidos.
  La búsqueda de `0x400` en archivos Rust del workspace quedó sin coincidencias.
- Se conservó la barrera de reutilización de M7 para lecturas solapadas con
  escrituras inciertas en la misma revisión. Las escrituras inciertas de una
  revisión posterior también invalidan la reutilización. Una lectura acotada
  de un archivo grande puede devolver `totalLines: null`.
- La interfaz web ofrece `result.json` de hasta 2 MiB y reserva conexiones
  para controles. La TUI conserva el consumo histórico al reconstruir sus
  filas en una reanudación. `wt.exe` selecciona la ventana más reciente por
  medio de `-w 0`, según se documenta en la guía.
- Chrome headless, con el binario del ZIP, mostró un resultado de más de 80 KiB
  a 1280 y 390 píxeles. La misma pestaña ocultó el token, limpió los agentes
  de la revisión anterior y mostró `interrupted` tras una caída simulada.
- `quick_validate.py` pasó para `workflow`, `code-review`, `monitor` y `loop`
  en WSL con PyYAML. Las pruebas del repositorio verificaron la copia
  embebida, los ejemplos y los nombres MCP que publica la documentación.
- `cargo xtask package` desde Windows y su fase nativa en WSL pasaron con
  una copia limpia de `main` en `68f6e20`. Conserva PE con bibliotecas
  del sistema y ELF MUSL estático. Se contrastaron los cinco hashes del
  manifiesto y su commit con el contenido del ZIP.
  Paquete `dist/codex-wf-0.1.0-m14.zip`, SHA-256
  `5f5e605dad5ee88584c00f9410612e78673c06d3b76bc0ff3e2e4f0fc419f949`. Evidencia en
  `.test-homes/m14-68f6e20-package.log` y `.test-homes/m14-package-proof.json`.
- Las E2E de cuota y el smoke autenticado quedaron excluidos. El handshake
  manual con Codex nativo sin cuota permanece ignorado. La compilación
  y las pruebas no cambiaron la instalación ni la configuración real.
- `C:` quedó en 12,07 GiB libres tras el empaquetado, por encima del umbral
  de 10 GB en las comprobaciones de espacio.
- La copia principal conserva la edición previa de M8, los dos ejemplos
  sin seguimiento y la nota histórica pendiente de este archivo. La
  documentación de cierre de M14 quedó registrada por separado.

## M13 — Panel v2 y catálogo de workflows

- Las cuatro tareas se integraron en `e2e620b`, `042f909`, `1efa610` y
  `1ffcb92`. Cada tarea tuvo una regresión RED y pasó `cargo xtask check`
  y las pruebas del workspace antes del commit. El
  [plan de M13](M13-panel-v2-y-workflows.md) recoge los casos de aceptación.
- Windows y Ubuntu/WSL pasaron `cargo xtask ci` sobre `1ffcb92`, con
  formato, Clippy con todas las features, pruebas, documentación y las
  cuatro políticas de `cargo-deny`. Logs en
  `.test-homes/m13-1ffcb92-windows-ci.log` y
  `.test-homes/m13-1ffcb92-wsl-ci.log`.
- Las pruebas de la TUI y sus capturas de 60 y 120 columnas cubren
  reintentos, logs, resultado, traza, búsqueda y aprobaciones. Los splits
  de WezTerm, Kitty y Zellij se validaron con fixtures de sus argumentos
  nativos. Zellij usa el tamaño del reparto en mosaico del propio terminal.
- El dashboard de loopback pasó las pruebas de token, Host, Origin,
  registro interactivo, SSE y control con runner simulado. Chrome headless
  cargó la página a 1280 y 390 píxeles, mostró una aprobación sintética y
  recibió el resultado en vivo. Capturas en `.test-homes/m13-browser/`.
- `code-review` pasó pruebas de alcance Git en repositorios temporales y de
  verificación con backend simulado. Los cinco workflows se validaron
  contra sus esquemas de argumentos. Las pruebas del catálogo cubren citas
  comprobadas, fallos, preservación de worktrees, conflictos y revisión de
  tests generados. Git real confirmó la lista de archivos de un parche
  truncado. Las E2E que consumen cuota permanecieron ignoradas.
- `cargo xtask package` pasó desde Windows y desde WSL sobre el mismo
  commit. En Windows se usó una copia limpia de `main` para conservar los
  cambios locales ajenos a M13. Se comprobó que el PE depende de
  bibliotecas del sistema y que el ELF MUSL está enlazado estáticamente.
  Los ZIP coincidieron byte a byte y se verificaron los hashes de los
  cinco archivos del manifiesto y el commit de origen.
- Paquete en `dist/codex-wf-0.1.0-m13.zip` con SHA-256
  `dcc303379f91941198451b5d869bff2f4dc52e9dc98252d396b61409edc5e738`.
  Las dos pasadas de empaquetado y la comprobación del manifiesto están en
  `.test-homes/m13-1ffcb92-windows-package.log`,
  `.test-homes/m13-1ffcb92-wsl-package.log` y
  `.test-homes/m13-package-proof.json`.

## M12 — App-server, sesiones y contabilidad de tokens

- Las cinco tareas se integraron en `78db29d`, `3f4df8f`, `bc60d2f`,
  `998210c` y `0cbfbf5`. Cada tarea pasó el check y las pruebas del workspace
  en Windows. El [plan de M12](M12-backend-app-server.md) recoge los casos
  RED y GREEN y las decisiones de implementación.
- Windows y Ubuntu/WSL pasaron `cargo xtask ci` sobre `4caa777`, con formato,
  Clippy, pruebas, documentación y las cuatro políticas de `cargo-deny`.
  Logs en `.test-homes/m12-4caa777-windows-ci-retry.log` y
  `.test-homes/m12-4caa777-wsl-ci.log` en sus respectivas copias.
- El primer gate de WSL falló en una segunda ejecución inmediata por un
  candado aún ocupado. `4caa777` libera el candado explícitamente, con
  regresión RED→GREEN en Linux sobre un descriptor duplicado. En Windows,
  un fallo intermitente de arranque MCP no se reprodujo en 14 pasadas.
  Dos pruebas de espera agotaron su plazo durante las compilaciones
  simultáneas. La repetición secuencial de la CI pasó con los mismos plazos.
- Las pruebas WebSocket en memoria verificaron el enrutamiento paralelo,
  los deltas, el modelo y esfuerzo confirmados, la interrupción y el cierre.
  El scheduler verificó corrección de esquema en el mismo hilo y reanudación
  de una conversación desde el journal. Las pruebas comprobaron contabilidad
  de tokens cacheados y de razonamiento con fixtures guardados.
- El canal local verificó la decisión de aprobación, el timeout, la pérdida
  del cliente y la pausa del temporizador de inactividad. La política granular
  solo admite confirmaciones que conservan el sandbox. El control por teclas
  y la interfaz web se integran en M13. Las pruebas E2E de cuota se omitieron
  según el encargo. La aceptación de D8 en Codex real queda pendiente.
- El monitor verifica sesión y entrega por el mismo proxy. Vuelve a comprobar
  el candado del frontend antes del envío. El protocolo deja una ventana
  entre lectura y encolado si otro cliente cambia el estado del hilo.

## M11 — Motor de scripts v2

- Las seis tareas se integraron en `78426cb`, `7108f65`, `f4c82c8`, `832a28e`,
  `4449147` y `854335a`. Cada tarea pasó `cargo xtask check` y las pruebas
  del workspace en Windows. Los casos RED y GREEN se recogen en el
  [plan de M11](M11-motor-v2.md).
- Windows y Ubuntu/WSL pasaron `cargo xtask ci` sobre `854335a`. Ambos gates
  ejecutaron formato, Clippy, pruebas, documentación y las cuatro políticas
  de `cargo-deny`. Logs de cada copia en
  `.test-homes/m11-854335a-windows-ci.log` y
  `.test-homes/m11-854335a-wsl-ci.log`. `CODEX_WF_E2E` quedó sin definir.
- La prueba integrada ejecutó TypeScript con `argsSchema`, un diff de Git y
  `agent.try` en paralelo con límite dos. Tras editar el repo, la reanudación
  reutilizó los resultados y el diff del journal sin lanzar agentes nuevos.
  Las regresiones cubrieron AIMD, pausa por cuota, ciclos, ramas nombradas
  y `apply --check` en repositorios temporales.
- Se usó libgit2 para consultar Git sin ejecutar filtros externos. La
  reanudación selectiva invalida el sufijo del journal desde la primera
  selección. En `race`, las ramas conservan la cancelación tras un `await`
  usando `agent` o `workflow` del argumento de rama.
- La prueba de fallo al sustituir `events.jsonl` verificó la recuperación
  del resultado durable. Se mantuvo el lease durante el arranque asíncrono
  para conservar la espera MCP. Se retiraron 18,1 GiB regenerables de
  `$env:CODEX_WF_REPO\target` después del gate de Windows.

## M10 — MCP v2 y configuración

- La configuración jerárquica, el arranque unificado, el progreso MCP, el
  catálogo condicional y las skills se integraron en `99328f0`, `0ea440b`,
  `f8ad90d`, `76cfd7b` y `16297f6`. Las pruebas RED→GREEN se detallan en el
  [plan de M10](M10-mcp-config-y-dx.md).
- Windows y WSL pasaron `cargo xtask ci` sobre `f54774d`. La primera CI en WSL
  detectó una feature de Tokio no declarada en el binario tras excluir M0.
  La corrección fija `rt-multi-thread` explícitamente. Se registraron logs
  locales en `.test-homes/m10-f54774d-windows-ci.log` y
  `.test-homes/m10-f54774d-wsl-ci.log`.
- El fixture nativo ejecutó QuickJS sin agentes a través de `workflow_run`.
  Los tests de protocolo verificaron resultado inline, progreso, control,
  aislamiento entre hilos y reconexión. Se vieron ocho herramientas en modo
  directo y quince con una sesión viva. No se ejecutó un cliente Codex real
  ni pruebas de cuota, por encargo del usuario.
- Las cuatro skills pasaron `quick_validate.py` en WSL con PyYAML ya instalado.
  Windows carecía de ese módulo. La retención desactivada se expresa con
  `auto_clean_days = 0` en TOML. Los valores específicos de backend y presupuesto
  se persisten para su aplicación en M12.
- Se ejecutó `cargo clean --target-dir` únicamente sobre `$env:CODEX_WF_REPO\target`
  tras las CI. Cargo informó de 18,2 GiB de archivos regenerables retirados.
  Los logs y el paquete previo se mantuvieron.

## M9 — Verificación

- Windows pasó `cargo xtask check` y `cargo test --workspace --locked` con `CARGO_NET_OFFLINE=true` para las tareas 1 y 2 en `a629ded` y `255e1b6`. Las pruebas de cuota permanecieron ignoradas. El plan del hito registra el criterio de reloj del watchdog, la compatibilidad con snapshots de roles legados y la decisión sobre reuso de lecturas.
- WSL recibió `255e1b6` por fast-forward desde `main`. La primera compilación falló porque el `PATH` de Bash no incluía `cc`. Con `$HOME/.cargo/bin`, `$HOME/.local/share/codex-wf-package-tools` y `$HOME/.local/share/codex-wf-toolchain/usr/bin` en `PATH`, `cargo test --offline --locked -p wf-engine -p wf-store --quiet` pasó 129 pruebas. Cargo 1.99 y `cargo-deny` están disponibles.
- Windows pasó `cargo xtask check`, `cargo test --locked -p wf-codex --features test-process --quiet` y `cargo test --workspace --locked --quiet` para la tarea 3 (`1ea31b8`). Los worktrees con repositorios anidados se conservan y se excluyen de la reutilización si su captura no se puede verificar.
- WSL pasó `cargo test --locked -p wf-codex --features test-process --quiet` sobre `1ea31b8` con 45 pruebas y una ignorada. Cargo necesitó acceso al índice para resolver `uds_windows`.
- WSL pasó `cargo test --offline --locked -p wf-watch --quiet` sobre `3232acd` con 31 pruebas. Windows pasó el check y la suite del workspace para el mismo cambio.
- Windows pasó el check, las pruebas del workspace y `cargo deny --locked check licenses` para la tarea 5
  (`62b7239`). En WSL, una prueba detectó que el directorio alternativo del socket quedaba con modo `0755`.
- La tarea 6 (`4760d6b`) fijó el modo del directorio alternativo a `0700`. Windows pasó el check y las pruebas
  del workspace. WSL pasó las 67 pruebas dirigidas de lib, runner, clean, MCP, install, notify y watch, incluida
  `long_state_root_still_supports_private_control`.

- Windows pasó `cargo xtask check` y `cargo test --workspace --locked` en las tareas 7 (`518a403`)
  y 8 (`750ab4c`). El escaneo Gitleaks sobre 344 archivos publicables pasó sus tres regresiones y
  registró cero hallazgos en historial o árbol. Las pruebas de cuota permanecieron ignoradas.
- El preflight de `cargo deny --locked check advisories` identificó `RUSTSEC-2026-0543`
  (`chrono`) y `RUSTSEC-2026-0592` (`url`). Se sustituyó `chrono` por Jiff para cron,
  se desactivó la feature por defecto de `chrono` en el SDK actualizado y se actualizó `url` a
  2.5.9. La pasada posterior de `cargo deny --locked check` en Windows confirmó las cuatro
  políticas con código 0. La prueba de cron cubre el minuto ausente y los dos minutos repetidos por DST.

- `cargo xtask ci` pasó sobre `54d0f8b` en Windows y Ubuntu/WSL. Ambos comandos ejecutaron
  formato, Clippy con todas las features, tests, documentación y las cuatro políticas de
  `cargo-deny`. Se dejó `CODEX_WF_E2E` sin definir. Logs locales de cada copia:
  `.test-homes/m9-54d0f8b-windows-ci.log` y `.test-homes/m9-54d0f8b-wsl-ci.log`.
- La primera CI de Windows heredó un hook global de Git en los repositorios ficticios. `044769b`
  aisló esas pruebas mediante su configuración local. En WSL, la primera CI detectó que un fixture
  usaba una ruta absoluta de Windows; `54d0f8b` lo parametrizó por plataforma. Ambas repeticiones
  pasaron. La ejecución de smoke con Codex real, la validación visual interactiva y un ZIP nuevo
  quedaron fuera de esta verificación.

## Endurecimiento tras la revisión de seguridad (2026-11-11)

Se comprobó el informe de Cursor sobre `d7745b2` y se coordinaron cuatro
consultas con Grok 4.7 High Fast. Las propuestas se contrastaron con el
código y con regresiones en directorios temporales antes de integrar los cambios.

- `0ece287` fija el gitdir usado al inspeccionar y reutilizar un worktree.
  Si cambia el gitfile se conserva el árbol y se rechaza la inspección.
  Las llamadas internas desactivan fsmonitor. Git ignora los alias que
  ocultan los comandos incorporados usados aquí. La prueba valida el vínculo
  de Git sin intentar un escape del sandbox.
- `ad2ac64` registra la ruta canónica del monitor, rechaza enlaces al preparar
  y vuelve a validar al arrancar y al ejecutar. La prueba Linux sustituye
  un directorio por un enlace después de la aprobación.
- `97ad042` restringe las operaciones MCP al propietario y exige un arranque
  previo para guardar. La CLI local sigue siendo la vía de acceso a ejecuciones
  antiguas y a las de conexiones directas cerradas.
- `29408a4` comprueba origen y SHA-256 de referencias estáticas en el arranque
  y en la primera carga, también desde `codex-wf run`. Las referencias
  dinámicas conservan la resolución en ejecución dentro del techo previsto.

`cargo xtask ci` pasó en Windows con 369 tests y en WSL con 375, con 11
omitidos en cada entorno. Se ejecutaron formato, Clippy, tests, documentación
y las cuatro comprobaciones de `cargo-deny`. WSL verificó el manifiesto SHA-256
de la copia nativa. Un intento Windows en sandbox registró una denegación de
desacoplamiento y un runner que salió antes de arrancar. La repetición escalada
pasó con la misma prueba. Se usó un `CODEX_HOME` temporal en ambas CI.
Gitleaks completó sus tres regresiones y reportó cero hallazgos en el historial
y el árbol. No se ejecutaron las pruebas nativas que consumen cuota.

El [recibo](evidence/security-remediation.json) vincula los commits, las
consultas y los logs. El ZIP existente corresponde a la compilación anterior.
Los requisitos de aceptación nativa de esa publicación se documentan debajo.

## Corrección de argumentos del ejemplo quality-scan-luna-v2 (2026-11-09)

Hallazgo original PLAUSIBLE del run run-1794227013305-b1b837a5cb89420faf7c7239ba7df824;
su veredicto original no se modifica. El parent reproduce con cuatro tests de
QuickJS/FakeBackend: args null lanza antes del agente, un límite omitido aparece
como undefined y se aceptan entradas inválidas. Las cuatro regresiones fallan
antes y pasan después; también se conserva incomplete al fallar el backend.

El ejemplo usa args omitido/null como {}, valida la forma objeto y enteros
positivos seguros para maxToolCalls/maxLinesPerTool si se proporcionan. No impone
límites de inspección ni presupuesto de tokens por defecto. Se incorpora a Git
el ejemplo corregido para que sus tests sean reproducibles; el original queda
en .test-homes/quality-scan-fix/original.js. Texto de código/prompt en inglés,
respuesta del informe en español conservada. Los otros ejemplos sin seguimiento
y el ZIP se preservan. No se lanzan modelos ni workflows reales en estos tests;
CODEX_HOME temporal. `cargo xtask ci` completo pasa en Windows364 y WSL368,
exit0, con fmt/clippy, workspace, docs y deny. Recibo evidence/quality-scan-args.json.
El primer CI Windows falló en cancel_kills_process_tree porque el PID del hijo
no llegó en5 segundos; se conserva .test-homes/quality-scan-windows-ci.log.
La repetición focalizada sin cambios y el CI completo posterior pasan. No se
relajan timeouts ni se atribuye una causa no comprobada. El marcador Linux
anterior era antiguo; se esperó a la salida nueva y al log completo de esta pasada.
La limpieza posterior al commit/check conserva fuentes, ZIP, instalación y
evidencias; resultados efectivos en .test-homes/quality-scan-cleanup.json y
.test-homes/quality-scan-cleanup-linux.json. No recompilar después de retirarlos.

## Reinstalación real Windows (2026-11-09)

Petición explícita posterior «reinstala»: actualización aplicada, no solo preparada.
Se comprobaron runs completed/prepared, ausencia de runners, monitores y sesiones
alojadas; se detuvieron únicamente cuatro procesos codex-wf.exe mcp identificados
por ruta y argumentos. Codex y las otras aplicaciones no se cerraron. El instalador
normal conservó sus guards; no se borraron leases ni se falseó el manifest.

El migrador detectó que el recibo de preparación seguía a otro hotfix anterior:
el manifest conservaba el texto original. Se contrastaron sus hashes con los
blobs Git del paquete2cbc08a y con el binario anterior; los dos archivos actuales
coincidían exactamente con nuestros hotfixes conocidos. Solo se respaldaron y
migraron esos dos textos; no se admiten cambios desconocidos por esa excepción.

Binario instalado %USERPROFILE%\.codex-wf\bin\codex-wf.exe coincide byte a byte
con el payload Windows del ZIP actual, SHA256
`a05b3a6ffc1b315643a836e6eba4f7066773bdb1c2103d02f523e5c0e62656af`,
fuente475737cc00b3ce46b3d8a9759eff0f94ad45036f. Los seis archivos de skills
coinciden con las fuentes embebidas; configuración ajena al plugin conservada,
auth no leída ni copiada y cero modelos. Doctor exit0.

Probe MCP del binario instalado con home temporal, sin capacidad elicitation:
arranca y workflow_wait devuelve {answer:4}, cero agentes y presupuesto null.
Hace falta reabrir Codex para recargar sus conexiones MCP y skills; no se afirma
que las conexiones stdio cerradas ya estén reconectadas en las sesiones abiertas.
Recibo local .test-homes/bugs-release/real-update-receipt.json y probe en
.test-homes/reinstall-native/receipt.json. El bloqueo de reinstalación descrito
debajo es histórico y queda resuelto; D2/D8/P1/P2 se mantienen separados.
`cargo xtask ci` Windows vuelve a pasar:360 tests, fmt/clippy/docs/deny completos,
exit0 y CODEX_HOME temporal, sin modelos (.test-homes/reinstall-windows-ci.log).
Recibo saneado evidence/reinstall-windows.json. Los targets regenerados se
retiran tras el commit/check final; resultado efectivo en .test-homes/reinstall-cleanup.json.

## Cierre de correcciones y paquete (2026-11-09)

Cinco bugs corregidos con TDD y commits separados; tres auditorías Luna high sin
presupuesto y nueve agentes completados. CI Windows360/WSL364 pasa completo,
cuatro skills válidas; no se reutiliza un verde histórico para otro código.
Los detalles y hashes están en evidence/bug-fixes-ci.json, luna-bug-audits.json
y bug-fixes-release.json. Código de producto del paquete:475737cc00b3ce46b3d8a9759eff0f94ad45036f.
Los commits posteriores solo documentan la verificación, no se atribuyen al binario.

`cargo xtask package` Windows y su hijo nativo WSL `cargo xtask package
--windows-binary ... --windows-provenance ... --output ...` pasan, exit0.
Snapshot limpio de main con índice privado y puntero Git, sin crear ramas ni
remotos y sin mover los tres ejemplos ajenos. ZIP actual:
`$env:CODEX_WF_REPO\dist\codex-wf-0.1.0.zip`, SHA256
`2da15a81ab44d8ac800ffc3a07b8712f32751950931d26705fc60576e8173205`.
Checksum externo, hashes de los cinco payloads y commit interno contrastados.
PE crt-static solo DLLs del sistema; Linux musl statically linked.

`cargo xtask smoke` Windows sobre ese ZIP pasa con agente real gpt-6-luna,
home temporal privado y auth retirada; PATH sin herramientas de desarrollo.
Linux ejecuta el mismo smoke: pasan estático, PATH, install, doctor, QuickJS y
uninstall; falla el gate de agente por ausencia de --auth-file. Se omite esa
copia deliberadamente porque D2 sigue sin login nuevo; no se repite refresh
ya fallido ni se traslada auth Windows. **Smoke Linux NO está verde.**
MCP nativo del ZIP, cliente sin elicitation, arranca directamente y devuelve
{answer:4} mediante workflow_wait: cero agentes/modelos, presupuesto null,
CODEX_HOME temporal y ningún diálogo de confirmación. No certifica push idle.

**D8 revalidado:** los dos casos previamente fallidos M8 se repiten una vez,
por la nueva evidencia de29 herramientas reales completadas en auditorías.
Codex0.167.0, modelo pedido/configurado gpt-6-luna, dos llamadas nativas,
home nuevo privado. Ambos fallan de nuevo: panel devuelve BLOCKED y review low
incomplete/scope-error por política; cero herramientas y ningún timeout.
Auth temporal retirada, composición previamente verde no se repite.
No se debilita sandbox/política ni se marca aceptación nativa por inferencia.

**Actualización real bloqueada:** primer intento no resolvió Codex dentro del
sandbox; se repitió escalado con su ruta nativa. Devuelve Windows os error33
(bloqueo compartido), con cuatro procesos MCP existentes observados. Config
y binario reales mantienen sus hashes; instalado sigue el binario anterior
`1a31b8beb29e838fb6c34a35c3b3da93fe7b31510f6e1b12ee059ea909b630d1`.
No se mata ningún caller ni se elimina su guard. Updater concreto preparado y
comprobado sintácticamente, **no aplicado**: tras cerrar las sesiones Codex,
en una PowerShell separada ejecutar desde este repo:
`python spikes/m0/private/apply-bug-fixes-update.py`.
Solo migra nuestros dos hotfixes si coinciden con hashes del recibo y del
manifest original, respalda su texto, preserva ediciones desconocidas y usa el
instalador normal; no falsea ownership. Después reabrir Codex para cargar MCP.
Extracción verificada retenida en .test-homes/bugs-release para ese paso.

**NO GO para producción.** Quedan únicamente pasos externos/manuales: D2 login
Linux y smoke autenticado; D8 política de herramientas en home temporal y sus
dos casos fallidos; P1 inspección visual de WT; P2 cierre del host real; cerrar
callers/aplicar actualización y elegir licencia/contacto/destino/autorización
de publicación. No se hace push, no se añaden remotos ni se reescribe historia.
La skill computer-use actual remite a su guidance, que prohíbe automatizar
terminales; se verificó de nuevo esa restricción, no se reemplaza P1 con snapshots:
`%USERPROFILE%/.codex/plugins/cache/openai-bundled/computer-use/26.1103.32239/skills/computer-use/SKILL.md`
y `../../docs/guidance.md`: “Do not automate terminal applications such as Windows Terminal”.

Limpieza periódica al cierre: después del último commit/check, retirar targets
y duplicados propios solo tras comprobar procesos/rutas/propiedad; conservar
ZIP/checksum, fuentes, ejemplos ajenos, evidencias, herramientas e instalación.
El resultado efectivo se recoge en .test-homes/bugs-cleanup-receipt.json;
no se da por realizada sin ese recibo. No recompilar inmediatamente después.
Linux ya retiró2.813.733.731 bytes lógicos de sus dos targets y fixture CI propio,
tras validar procesos, manifiesto y repo sintético de un commit/sin remotos;
repo nativo y toolchains conservados. Recibo .test-homes/bugs-cleanup-linux.json.
Escaneo Windows posterior de historial y331 archivos publicables:0 hallazgos
sin justificar y tres regresiones pasan (.test-homes/bugs-final-secrets.log).

## Correcciones de auditoría (2026-11-09)

Las tres revisiones persistentes concluyeron: nueve agentes gpt-6-luna high,
read-only, presupuesto null, todos completed, cero failed. Uso conocido2.266.520
(entrada2.234.694/salida31.826). Se mantienen los tres resultados de script
incomplete: el comprobador literal no reconoció rutas con llaves/globs y los
informes declaran limitaciones estáticas. El parent normalizó únicamente contra
inventarios suministrados y leyó las omisiones reales: mcp/mod.rs y15 archivos
de watch/xtask/empaquetado. Hashes del snapshot y contenido vs commit a9abbb4
verificados (CRLF normalizado para Git). No se certifica ausencia de todo bug.
Informe: docs/bug-audit-2026-11-09.md; recibo: evidence/luna-bug-audits.json.

CI posterior completo: Windows360 y WSL364, exit0, cargo xtask ci con fmt,
clippy, workspace, docs y deny. Homes temporales, cero modelos; cinco fixes
en commits separados. Windows primero pasó tests/docs y falló solo al tomar
lock cargo-deny en sandbox; se repitió con escalación y pasó completo.
WSL primero E_ACCESSDENIED y después pasó con escalación en filesystem Linux.
Recibo evidence/bug-fixes-ci.json. Escaneo Gitleaks de historial y329 archivos
publicables:0 hallazgos sin justificar, tres regresiones pasan. ZIP/instalación
siguen pendientes de actualizar; no se da por probado un binario anterior.

- Hooks Git: regresión nativa RED ejecutó post-checkout inocuo de un directorio
  versionado .githooks mediante configuración local. git_output ahora fuerza un
  directorio temporal privado vacío en cada comando; no usa hooksPath vacío ni
  cambia configuración real. Cinco tests worktree, check y workspace Windows
  pasan (.test-homes/bugs-hooks-tests.log). No se afirma aislamiento de otros
  helpers/filtros Git de configuración confiada. CI y WSL pendientes.

- Journal/log: RED con events.jsonl temporalmente sustituido por un directorio
  propio confirmó final durable sin observación. Reabrir RunSink bajo lease
  exclusiva recupera ese final exactamente una vez; no duplica al reabrir otra vez.
  Se mantiene el error de escritura y se rechazan outcomes contradictorios;
  no se promete atomicidad entre dos archivos ni un log completo antes de recuperar.
  29 tests store, checks y workspace Windows pasan (.test-homes/bugs-recovery-tests.log).
  CI/WSL de este checkpoint pendientes, sin llamadas a modelos ni config real.

- Gasto interrumpido: RED recuperó3 de10 tokens conocidos. Reuso ahora reconcilia
  eventos de agentes sin final y totales del journal para agentes terminados.
  Dos reanudaciones mantienen10 y un límite explícito agotado impide otro backend;
  no se inventa gasto desconocido ni se activa presupuesto por defecto.
  Doce pruebas de reuso, cargo xtask check y workspace Windows pasan
  (.test-homes/bugs-usage-tests.log; home temporal, cero modelos). CI/WSL pendientes.

- Worktrees: regresión RED confirmó borrado de entregables ignorados por Git.
  finish conserva cualquier cambio, incluidos ignorados; snapshot incorpora su
  contenido para invalidar reutilización tras editarlo. Cuatro tests Git reales
  de worktree y workspace Windows pasan, sin Codex/modelos. No se borran outputs
  arbitrarios bajo la etiqueta de basura; la limpieza exige inspección de propiedad.

- Límite configurable: regresión RED (max_items=1 admitía dos agentes),
  corregida para parallel y pipeline antes de ejecutar thunks. Se conserva el techo4096.
  cargo xtask check y cargo test --workspace --locked pasan en Windows
  (log .test-homes/bugs-list-worktree-tests.log; CODEX_HOME temporal, cero modelos).
  CI y WSL de este checkpoint pendientes; no se heredan los verdes anteriores.

## Arranque directo solicitado (2026-11-09)

Cambio explícito del usuario: no es un modo opcional. La petición de ejecutar
autoriza el workflow; CLI, resume y workflow_start no deben pedir una segunda
confirmación. Se retira elicitation solo de workflows; los contratos de monitor
y loop no forman parte de esta petición. Se conservan caller, sandbox, caducidad,
token de un solo uso y huella exacta de inputs/resume. No se cambia config real
de Codex ni se añade una vía full-access.

TDD: pruebas nuevas CLI stdin=null y cliente MCP sin capacidad elicitation
fallaron por la confirmación previa. Después pasan: procesos nativos, QuickJS
devuelve {answer:4}, cero agentes/modelos y CODEX_HOME temporal, sin auth.
Tests MCP de integridad/reanudación y protocolo con preview alterado pasan;
continúan rechazando datos modificados y replay antes de lanzar.
La prueba de resume se adapta al nuevo contrato, con script editado y resultado2.
CI completo Windows355 y WSL359 pasan, exit0, con fmt/clippy/docs/deny y homes
temporales; cuatro skills válidas. Recibo: specs/evidence/direct-start.json.
La primera CI Windows observó un interrupted aislado en el probe CLI. Se conservó
el fallo, se añadió diagnóstico y pasaron30 repeticiones nativas sin agentes y
la CI completa posterior. No se inventa una causa ni se certifica P2/cierre del host.

Los handles de los tres revisores nativos no sobreviven a esta continuación.
Se recupera un informe engine (dos hallazgos estáticos), pero falta su coverage.json;
boundary/interface no dejaron informe final. No se simula su cierre ni se les da
por completados. Las tres revisiones se ejecutarán con el binario actualizado,
estado durable y sin presupuesto, antes de que el parent aplique fixes. El binario
de auditoría será una copia estable del debug validado, sin sustituir todavía la
instalación real ni el ZIP anterior. No se usan flags de autoaprobación.

## Revisión de bugs y preparación de publicación (2026-11-08)

**NO GO para producción.** Informe trazable en [docs/publicacion.md](../docs/publicacion.md).
Se completan README, política de seguridad y protección contra publicación
accidental de credenciales; no se hace push ni se añade remoto.

Workflow code-review incluido, high/read-only, run
run-1794173825598-155757fe64bd4db699f810e83a6e8c67, fuente d8807d7.
El rango árbol vacío..HEAD incluye la aplicación versionada. Eventos verifican
gpt-6-luna: alcance low y tres revisores high. Panel abierto según MCP, resultado
recibido en este turno por workflow_wait. Motor completed, revisión incomplete:
13 intentos lógicos,4 agentes completados,0 fallidos en ejecución y9 verificaciones
impedidas por presupuesto;1 ronda, stoppedBy=budget. Uso completo3.837.227 tokens
frente a presupuesto blando600.000. Sin worktrees. No se relanza ni se afirma
cobertura exhaustiva por función.

Tres hallazgos UNVERIFIED en el resultado original: hooks Git fuera de sandbox,
gasto de agentes interrumpidos al reanudar y cron */2. Reproducción Git inocua
confirma ejecución de post-checkout al crear un worktree, sin Codex/E2E. El gasto
al reanudar tiene respaldo estático y queda abierto. El escenario concreto cron
se descarta al contrastarlo con las fuentes primarias Cronie/Vixie; el informe
conserva la etiqueta original y separa ese contraste. No se aplican fixes.

Gitleaks8.30.1 verificado por SHA256: pasada inicial sobre78 commits y archivos
publicables detectó nueve coincidencias por cada escaneo, todas AgentKey SHA256
en tres fixtures. Se contrastan con el generador de claves; no son credenciales.
Excepciones por ruta+valor exactos, reglas por defecto conservadas. Tres regresiones
(fixtures, clave nueva dentro de fixture, valor permitido fuera de ruta) fallan
antes y pasan después. Escaneo posterior de historial/árbol da cero coincidencias
no justificadas. scripts/check-secrets.py y CI Secrets hacen repetible el gate,
con redacción100% y binario Linux fijado por hash. No se publican logs privados.

Workflow dinámico posterior autorizado para idioma/publicación:
run-1794174980710-b2b398b6097d45699a4d28e52fc25ca9. Tres escritores paralelos
gpt-6-luna high (panel; CLI/ejemplos; docs/skills), todos completados sin fallo.
Motor completed, resultado incomplete: presupuesto blando350000 impidió el crítico,
sin reparaciones. Uso conocido2.802.190; ese flujo no se relanza. El parent
contrasta los diffs y completa integración/checks directamente.

README, mensajes de producto, fases code-review, ejemplos versionados y skills
embebidas en inglés. Regresión RED de detalle del panel antes de traducir;
después 24 tests de vistas pasan. Se conservan datos Unicode/históricos y se
prueba compatibilidad con origen antiguo incluido. Las cuatro skills pasan
quick_validate con PyYAML temporal, sin cambiar Python ni Codex global.

Incidencia del panel aportada por el usuario: verde terminado confundía script
con tarea, 0/0 no diferenciaba fases no visitadas y solo lectura describía la
ausencia de runner. Dos regresiones RED->GREEN: result.status=incomplete visible
con sus límites, fases not entered/no agents y estado archived. Ocho snapshots
60/120 regenerados/revisados. El estado del motor y el sandbox no se cambian.
Contador contrastado con trazas: un turn.completed y un evento tokens por agente,
sin doble suma. Entrada2.771.191 incluye2.569.472 caché y201.719 no cacheada;
salida30.999. Los totales brutos son presupuesto, no precio monetario.

CI inicial Windows348 pasó tras escalación del lock cargo-deny; escaneo Linux
y sus tres regresiones pasan. El primer CI de traducción Linux encontró una
expectativa castellana en legacy_m7; se corrige el assert, conservando intacta
la fixture histórica. El checkpoint final pasa cargo xtask ci en Windows353 y
WSL357 tests, ambos exit0, con fmt/clippy/docs/deny y CODEX_HOME temporal.
Recibo saneado: specs/evidence/publication-review.json. Cuatro skills válidas;
escaneo final de historial y325 archivos publicables:0 coincidencias injustificadas,
con las tres regresiones de excepciones estrechas pasando.

El intento Windows anterior terminó1073807364 y el de Linux perdió su proceso
antes del cierre; no se trataron como verdes. Se verificó ausencia de procesos
antes de repetir el mismo snapshot; el marcador exit antiguo Linux se retira
ahora al inicio para no confundirlo con una prueba nueva. Los gates anteriores
de352/356 tests son históricos, separados del checkpoint final353/357.

Petición posterior: presupuesto de tokens desactivado por defecto, salvo límite
explícito del usuario. CLI y MCP ya guardaban None; una nueva regresión verifica
parseo, config persistida y preview unlimited. Se actualizan las instrucciones
y el ejemplo principal para no inventar techos. La opción explícita se conserva.

Trabajo siguiente autorizado: tres workflows de revisión Luna sin presupuesto,
orquestados mediante agentes nativos porque el plugin cargado exige intervención;
el parent contrasta y corrige los bugs con TDD. Artefactos en .test-homes/bug-audits.
También se pide arranque directo como única forma de workflow, sin modo alternativo
ni segunda confirmación; esa modificación aún no se declara implementada aquí.
La limpieza periódica conserva targets usados por los fixes pendientes y retira
solo copias redundantes cerradas; recibos locales de checkpoint/cierre.

Pendientes de producción: resolver los dos riesgos abiertos, completar revisión
impedida y gates nativos D2/D8/P1/P2; licencia/contacto privado para una publicación
pública, destino/visibilidad y paquete ligado al commit final. El ZIP previo no
incorpora la última mejora de instrucciones. No se reescribe historial ni se
simulan gates. Los tipos de agente temporales solo fijaron Luna para este run
y fueron retirados; la configuración real de Codex no se modifica.

## Preparación de workflows (2026-11-08)

El usuario señaló una preparación insuficiente y la sustitución de una
orquestación esperada por un único agente. Se actualizan la skill workflow y
su referencia: relacionar alcance con evidencia/fuentes completas, respetar
roles y dependencias multiagente, mostrar el reparto antes de aprobar y ajustar
coste sin recortar la evidencia. workflow_prepare valida el script, no garantiza
la suficiencia semántica del plan. Se conserva la regla de no relanzar tras
rechazo/caducidad/fallo de aprobación salvo nueva petición.

El pase inicial quality-scan-luna-v2 terminó incomplete con un agente: evidencia
insuficiente por lecturas demasiado superficiales. Un segundo pase con fuentes
completas produjo una evaluación estática mixed y tres riesgos, pero también
usó un solo agente y no satisface la orquestación solicitada. No se presenta
ninguno de esos dos como éxito multiagente ni como auditoría completa.

Plan corregido: cuatro revisores paralelos (motor; persistencia/backend;
CLI/MCP/instalación; panel/entrega/empaquetado) y un contraste dependiente de
los cuatro, todos gpt-6-luna medium/read-only. Se proporcionan17 fuentes/tests
completos,3887 líneas, con rutas/SHA y reparto sin duplicación inicial. Script
local generado: spikes/m0/private/quality-multi-luna.js; presupuesto300000
blando, sin fingir un límite duro de tokens de un agente activo.

workflow_prepare validó el script; workflow_start falló por timeout de la
aprobación MCP PT120S. Run run-1794172453232-1c3b869cacb349f9a345bdb9e4f00bf2
sigue prepared, sin PID ni agentes y cero uso conocido. No se ha relanzado.
Para ejecutarlo se requiere una nueva petición y nueva aprobación. No se
recurre a CLI --yes ni se simula una ejecución de cinco agentes.

La skill instalada y references/api.md se actualizan con respaldo e integridad
comprobada. Configuración, binario y manifest de instalación no cambian. Es una
actualización local de instrucciones; el ZIP/binario previo conserva el texto
anterior, por lo que su instalador protegerá estas modificaciones hasta un
paquete compilado con el texto coincidente. Respaldos/recibo local:
.test-homes/workflow-preparation-hotfix.json. No se reempaqueta aquí.

quick_validate pasa y cargo xtask ci Windows pasa348 tests, exit0, sobre las
instrucciones finales, con CODEX_HOME temporal y offline. No se ha repetido
CI WSL para este cambio de instrucciones. Recibo workflow-preparation.json
separa la validación del plan de la ejecución que no llegó a arrancar.
La limpieza de cierre conserva fuentes, ejemplos no versionados, ZIP y
evidencias; recibo local spikes/m0/private/preparation-cleanup-summary.json.

## Corrección del retorno de workflows (2026-11-08)

Incidencia observada tras el escaneo Luna
run-1794165977718-237fad9903214a3b8ccc0fc49861cfe5: había terminado, pero
Codex directo no tenía notification_session y el modelo había acabado su turno
con solo el runId. QueryNotifier dejó el aviso en disco/panel sin devolverlo a
la conversación. El informe existe: cuatro agentes completados, cero fallidos,
revisión estática incomplete y contraste omitido por presupuesto; no se relanza.

Corrección: prepare explica la ausencia de push en Codex directo; start expone
notification con automatic=false y waitTool=workflow_wait. La nueva herramienta
espera45s por defecto (máximo50) y devuelve el sobre con wait.terminal/timedOut/
reason. Nunca arranca, aprueba, detiene ni reanuda agentes. Un timeout o cancelar
la espera no afecta al runner. Pausa y prepared se devuelven sin reanudarlos.
La skill y las instrucciones MCP mantienen la recepción en el turno actual,
hasta20 esperas o interrupción/detach explícito, y redactan el resultado sin
pedir otra consulta al usuario. El transporte de la sesión alojada se conserva.

Esto **no implementa un push a una conversación inactiva de Codex directo**.
La [documentación oficial de hooks](https://learn.chatgpt.com/docs/hooks#how-background-hooks-run)
confirma que acabar un hook asíncrono no inicia un turno nuevo. Los eventos MCP
con webhook publicados para Work/Cloud tampoco son un canal STDIO local de
Codex. No se usa thread/resume, el daemon global, PID supuesto ni un hilo ajeno.
El aviso en reposo sigue necesitando codex-wf session; §1 conserva ese límite.

TDD: RED por wait_for_result ausente; después pasan cinco regresiones sobre
resultado durable, timeout/cancelación sin tocar al runner, prepared sin
arranque, límite de espera/ruta inválida y fallo/interrupción sin falso éxito.
El test del protocolo anuncia instrucciones y workflow_wait, y acepta/rechaza
los argumentos por tramas MCP reales. Se dividió el helper de test al exceder
too_many_lines, sin relajar lints. Las dos skills modificadas pasan quick_validate
con PyYAML privado; no se cambia Python global. No se lanzan modelos nuevos.

Probe Windows: proceso MCP y runner nativos, CODEX_HOME temporal, script sin
agentes y aprobación como fixture de protocolo (no aceptación humana fingida).
prepare/start/wait devuelven completed y {answer:4}, terminal=true, timedOut=false,
18 herramientas, cero agentes/modelos. Panel en fallback manual controlado por
el entorno privado de la prueba. Recibo completion-native-windows.json.
Esta prueba verifica el resultado de herramienta, no un despertar de Codex idle.
`cargo xtask ci` pasa en ambos sistemas: Windows348 y WSL353 tests, exit0,
con fmt/clippy, docs y cargo-deny. Recibo completion-ci.json con hashes de logs.
Fuente confirmada2cbc08a. Package Windows, incluyendo cargo xtask package
nativo WSL, exit0: mismo conjunto de seis entradas, MSVC crt-static y musl
statically linked. ZIP vigente dist/codex-wf-0.1.0.zip, SHA256
00411966407ef9cf4df55fe64261d984b03b46e9f729fe33d3e95b113405f816.
Los dos binarios release también pasan prepare/start/wait con resultado4,
sin modelos, en homes temporales. Recibo completion-package.json.

Instalación Windows actualizada por la autorización previa de reinstalación:
binario coincide con el ZIP (SHA2561a31b8be...), cuatro skills comparadas con
las fuentes, doctor exit0 y handshake MCP con18 herramientas, workflow_wait
incluido. Config.toml conserva exactamente sus bytes; no se leyó/copió auth
ni se ejecutó modelo. Respaldo de binario/config/skills y recibo anterior en
~/.codex-wf/backups/completion-20261108T201753350Z. Recibo local
.test-homes/real-install-latest.json. Reiniciar Codex para cargar el contrato
y la skill nuevos; el test de protocolo no afirma haber despertado este hilo.

Al observar C por debajo de5GB durante el cierre, ya no había compiladores
propios activos: el paquete había terminado. No se hacen más compilaciones.
Se conserva la evidencia de ese control en completion-space-stop.json local.
La verificación documental posterior solo usa hashes de CI ya ejecutado y
comprueba que lo staged contiene únicamente specs; no recrea builds mediante
un hook. La limpieza final retira los targets y exportación temporales, con
verificación de procesos/rutas/ZIP/fuentes. Recibo local previsto
spikes/m0/private/completion-cleanup-summary.json; no se promete compactación
física de C ni se termina WSL o una sesión ajena.

## M8 implementado; aceptación nativa parcial (2026-11-07)

El objetivo vigente es M8, tarea por tarea en main. Los estados de cierre M7
inferiores son históricos; no declaran M8 terminado. Se conservan los cambios
de entrada del usuario en specs/README.md y 00-diseno.md y el ejemplo ajeno
examples/luna-dos-tres.js, que no se incorpora a commits de implementación.

T1: captura única real por AgentBackend, CODEX_HOME temporal privado y auth
retirada al terminar. CLI Windows0.167 aceptó xhigh solicitado con modelo
configurado gpt-6.1-sol; no emitió modelo/esfuerzo efectivo. Fixture real:
crates/wf-codex/tests/fixtures/windows/exec-activity.jsonl, cinco registros y
dos mensajes. No hay eventos de comando/cambio/razonamiento/plan porque las
operaciones fueron rechazadas por política; created.txt no existe. No se
confunde la terminación exitosa de exec con éxito de esas operaciones.

**D8-actividad:** limita la comprobación nativa de herramientas en esta captura.
No se relaja sandbox ni se reintenta un turno terminado. El esquema oficial
de la misma versión permite implementar lectura opcional de campos y probarla
con casos sintéticos marcados; eso no sustituye la cobertura real pendiente.
T3 debe distinguir pedido/configurado de efectivo. Linux continúa D2: el auth
no se renovó desde abril, anterior al fallo real de refresh. Se continúa el
resto de M8 sin simular aceptación Linux.

T1: `cargo xtask check` y `cargo test --workspace --locked --offline` pasan
en Windows, exit0; la captura sigue ignorada en los tests normales. Recibo
saneado en `specs/evidence/m8-activity-windows.json`. Captura, metadatos y
decisiones detallados en M0-resultados.
El resultado del cierre M8 y los bloqueos vigentes se registran al final de
esta sección; los estados intermedios siguientes conservan su orden histórico.

T2: normalización de Activity (mensaje, razonamiento y plan) y ToolDetail
opcionales compatibles con ToolCall antiguo. Fragmentos de texto hasta4KiB,
cola de salida hasta4KiB y50 rutas con indicador de truncado; cortes UTF-8
válidos. Cada mensaje completado se emite y sigue actualizando final_text
completo; la traza original se conserva. RED observado antes de implementar
tipos/eventos; luego pasan los tests específicos, incluido el temporizador
de inactividad con backend falso. `cargo xtask check` y
`cargo test --workspace --locked --offline` pasan en Windows (exit0), recibo
local `.test-homes/m8-t2-workspace.log`. No se han lanzado modelos en T2.
Linux y representación TUI se comprobarán en las tareas/gates correspondientes.

T3: ModelDefaults opcionales en AgentBackend/AgentStarted, leídos una vez al
crear Scheduler. CodexBackend solo lee model/model_reasoning_effort del home
seleccionado; configuración ausente/incorrecta no impide ejecutar. Tests con
home temporal y subproceso de test verifican CODEX_HOME, ausencia de escritura
y muestreo único; sin procesos Codex ni cuota. Lista muestra modelo/esfuerzo
pedidos o por defecto; detalle distingue pedido, configuración sin confirmar
y no disponible, escapando texto externo. Replay real anterior de M2 (13
eventos) conserva comportamiento sin defaults; fixture con origen/hash.
Snapshots60/120 revisados. `cargo xtask check` y
`cargo test --workspace --locked --offline`: Windows exit0, recibo local
`.test-homes/m8-t3-workspace.log`. Linux y comprobación visual real pendientes.

T4: ProgressRow Phase/Agent comparte filas entre App y renderer; cada agente
es seleccionable desde fases. Enter abre fase o detalle según la fila, Esc
recupera la identidad incluso tras insertar filas, x/r actúan sobre agente
activo y x en fase conserva confirmación de ejecución. Solo lectura no emite
órdenes. La selección inicial y los cambios/filtros se prueban explícitamente;
se mantiene el índice válido más próximo si desaparece la identidad filtrada.
RED observado para la API nueva y para la identidad antes de la primera tecla.
`cargo xtask check` y `cargo test --workspace --locked --offline`: Windows
exit0; recibo local `.test-homes/m8-t4-workspace.log`. Snapshots60/120 pasan
sin cambios de texto; la inspección visual humana continúa pendiente.

T5: panel guarda200 entradas Activity/ToolCall y muestra cuántas descartó.
La segunda línea de agentes en curso usa la última entrada, escapa controles
y recorta según columnas (incluido multibyte); terminados no llevan preview.
Detalle muestra20 entradas, expansión de texto, traza completa y resultados
de herramientas (salida, primeras rutas y +N, indicador truncado). La cola
de salida solo se muestra expandida. Los estados sin actividad y reutilizado
son explícitos. Seguimiento del final solo si el scroll ya estaba abajo;
subir conserva posición al llegar eventos. RED observado y regresiones pasan.
Snapshots60/120 revisados (resultado largo accesible desplazando). `cargo
xtask check` y `cargo test --workspace --locked --offline`: Windows exit0,
recibo local `.test-homes/m8-t5-workspace.log`. No hay nuevas llamadas Codex.
D8 limita la aceptación nativa de herramientas; no limita tests sintéticos.

T6: agentType completo: búsqueda cercana hasta raíz Git, personal e incluidos,
nombres portables sin rutas, campos TOML estrictos, sandbox enum y256KiB.
Copias inmutables TOML + origen, caché por ejecución y uso de la copia al
reanudar; vista previa solo lee, indica el origen real y advierte sustitución
de incluidos, referencias dinámicas o literales inexistentes. Recorrido oxc
sin ejecutar JavaScript. Instrucciones inglesas originales embebidas para
general-purpose/explore/plan/code-reviewer; llegan al backend por stdin.
AgentRequest conserva si sandbox fue explícito, aplica tipo y techo aprobado,
y rechaza resolvedType desde scripts. AgentStarted conserva origen/digest e
instrucciones, con JSON compatible. Se guarda spec en Box para evitar agrandar
el enum sin relajar large_enum_variant; no cambia su representación JSON.
El hash de referencia sin tipo se calculó ANTES del cambio y sigue siendo
28a15e53586c75caf694c4c5d9f333a9f790c4c6f1bdd1a5aeba3cf035eda7ed.
El digest solo se añade con tipo resuelto. Tests prueban precedencias, techos,
campos host reservados, stdin Unicode, clave, snapshot tras editar y runner
con reanudación sin segunda llamada al backend falso. Panel muestra origen
y solo expande instrucciones a petición. `cargo xtask check` y
`cargo test --workspace --locked --offline` pasan en Windows (exit0), usando
CODEX_HOME temporal; recibo `.test-homes/m8-t6-workspace.log`.
oxc_ast_visit0.157 no estaba en caché: fetch offline y red sandbox fallaron;
fetch escalado pasó. Se vuelve a offline. Test POSIX de enlaces y CI Linux
pendientes al gate final. El avance posterior se registra a continuación.

T7: workflow() por nombre/scriptPath, AsyncRuntime independiente en el mismo
hilo (prueba anidada ejecutada primero), sin parallel ni objetos JS compartidos.
Cruza JSON; resultados/args no JSON fallan, undefined superior pasa a null.
Máximo un nivel; comparte Scheduler, presupuesto, límite de agentes y cancelación.
Ocho hijos activos, espera anunciada una vez; cada hijo conserva memoria y
watchdog propios. ChildHost vuelve a comprobar el sandbox efectivo después
de resolver tipos y da fase explícita prefijada sin alterar fase del padre.
Se prueban prototipos hostiles, nombres propios const/function/var workflow,
top-level return, errores capturables, memoria/stall, límites y cancelación.
StoredWorkflows usa búsqueda guardada y scriptPath dentro de cwd sin enlaces;
guarda workflows/<digest>.js y manifest.json, comprueba hash al leer y conserva
la copia al reanudar. Preview solo lee snapshots y muestra origen/sandbox;
los nombres dinámicos y spreads que sobrescriben scriptPath llevan warning.
Runner con backend falso prueba nombre y ruta, modificación del original y
reanudación con un único agente real del fake (ningún proceso/modelo Codex).
workflow_result añade children con nombre/origen/digest. Log de resultado de
hijo hasta4KiB con aviso explícito, sin recortar el valor devuelto.
RED observado para API/fuentes/preview/reescritura por spread. `cargo xtask
check` y `cargo test --workspace --locked --offline`: Windows exit0, recibo
`.test-homes/m8-t7-workspace.log`, CODEX_HOME temporal. T8–T9, enlaces POSIX,
CI Windows/WSL, paquete y aceptación nativa siguen pendientes.

T8: code-review incluido y embebido (sin instalar JS suelto), con búsqueda y
prioridades uniformes por nombre desde CLI/MCP/hijos. SavedWorkflow usa source
File/Builtin; JSON expone origen/tipo sin volcar todo el JS. Scope Builtin no
admite save. CLI run exige exactamente script o --name; no se elimina aprobación.
Preview indica origen y advierte reemplazos con su sandbox, incluso si el nombre
de meta difiere del nombre guardado. RunConfig guarda origen opcional compatible.
La revisión implementa scope low, cinco niveles, pipeline, deduplicación frente
a todos los vistos, crítico xhigh, dos rondas secas/tope5 en max y votos sobre N.
Un voto nunca confirma; fallos no aportan refutaciones. Se conserva UNVERIFIED/
PLAUSIBLE/CONFIRMED según tabla; fallos, presupuesto <10%, corte low5 y tope de
rondas son explícitos y producen incomplete. Los prompts tratan contenido como
datos no fiables, el informe no usa agente y todo se ejecuta read-only.
19 tests con backend en memoria cubren reglas, conteos, esfuerzo, límite low5,
scope vacío/error, presupuesto y code-review como hijo. Los casos max de la
tabla exigida superan20 solicitudes al fake; no son procesos/modelos ni pruebas
de cuota. Las llamadas nativas siguen reservadas al máximo3 workflows de T9.
Skill nueva y openai.yaml se embeben/instalan y se retiran solo si son propios;
tests usan homes temporales. quick_validate de skill-creator pasó con PyYAML
local privado (el Python base no tiene yaml); parseo YAML confirma false real.
Se conserva aprobación y la instrucción de avisar ante origen/permisos distintos.
Una suite reveló carrera en test runner/control: observaba runner running antes
de arrancar agent-1. Ahora espera backend falso activo antes de reiniciar, sin
relajar reglas del producto. Después, `cargo xtask check` y `cargo test
--workspace --locked --offline` pasan en Windows, CODEX_HOME temporal, recibo
`.test-homes/m8-t8-workspace.log`. No se cambió configuración/instalación real.
T9 y gates finales siguen pendientes; no se declara aceptación nativa de revisión.

### T9: documentación y gates M8

Guía, API de scripts, diagnóstico y ejemplos agent-types/sub-workflow explican
actividad, pedido frente a efectivo, privacidad de events.jsonl y trazas,
ubicaciones/orígenes, snapshots y límites de hijos y code-review. Los ejemplos
se validan con examples_pass_parse_script. No se cambió la instalación real.

`cargo xtask ci` ejecutado con CODEX_HOME temporal y dependencias offline:
Windows343 tests, WSL348 tests, exit0 en ambos, incluyendo fmt/clippy,
documentación con warnings denegados y cargo-deny. Recibo con hashes de logs:
`specs/evidence/m8-ci.json`. WSL usa fuente nativa en ~/code/dynamic_workflow,
no compila en /mnt/d. Se copió únicamente la crate oxc_ast_visit0.157 y su
índice desde la caché Windows ya descargada, sin cambiar Cargo.lock; después
el gate Linux pasó offline. No se lanzaron modelos en CI.

Compatibilidad M7: fixture original del helper Linux SIGKILL/resume conservado,
sin Codex/modelos; script y journal byte a byte, solo RunStarted.run_id saneado.
El panel nuevo lo reconstruye a60/120 y reanudar conserva un acierto, ejecutando
solo panel-wait en backend falso. Original intacto y hashes en
`specs/evidence/m8-legacy-m7.json`. Además el test conjunto
interrupted_child_resume_keeps_completed_agent_and_its_snapshot para un hijo,
edita el original y reanuda la copia guardada: resultado [A,B], un reutilizado
y una sola petición nueva. Ambos entornos pasan estos tests.

E2E M8 Windows: una única tanda, tres workflows y tres llamadas nativas en
total, con Codex0.167.0, CODEX_HOME privado temporal y auth retirada al acabar.
Composición con explore devuelve {value:4}, con snapshot/tipo resuelto.
Panel registra dos actividades y modelo pedido, pero devuelve BLOCKED sin
leer el archivo; cero eventos de herramienta. Revisión low del fallo sembrado
devuelve incomplete, failedAgents1, stoppedBy scope-error: la política bloqueó
los comandos Git read-only. No llegó a iniciar un revisor, no encontró el fallo
y no informó clean. Recibo `specs/evidence/m8-native-windows.json`; salida de
la tanda:1 test pasado y2 fallidos por esta limitación nativa, sin timeout.
Completed del motor solo significa que el script terminó, no éxito del caso.

**D8 (extendido al cierre M8):** herramientas nativas rechazadas por política,
también con workspace-write en panel y read-only en revisión. Para comprobar
lectura/comandos/cambios y hallazgo sembrado hace falta un entorno donde Codex
permita esas herramientas. No se relaja sandbox, no se usa bypass ni se repite
en bucle el E2E. Mantener esos criterios como no comprobados; tras resolver
la política, repetir solo los dos casos fallidos en un home temporal nuevo.
Los casos sintéticos del parser y los cinco niveles con backend falso pasan,
pero no sustituyen esa prueba nativa. Modelo efectivo sigue sin confirmación.

**D2 M8:** auth Linux conserva fecha de abril, anterior al refresh fallido ya
documentado; no hay nuevo login ni E2E con modelo Linux. Requiere login nativo
del usuario, después los casos M8 ignorados con CODEX_WF_E2E=1 y home temporal.
No se trasladan credenciales Windows. **P1 M8:** inspección humana del panel
real a60 columnas, navegación/modelo/actividad/expansión y foco; snapshots y
tests de teclado pasan, pero no se declara inspección visual real.

Empaquetado M8 ejecutado desde el commit T9 limpio8d6979c, tanto Windows
como por separado WSL nativo: exit0, mismo ZIP SHA256
66edbb46f19f10389d75f8ce29266cf65c24e8e4c96be9e797c0048397fa0725,
10.590.405 bytes. ZIP vigente `$env:CODEX_WF_REPO\dist\codex-wf-0.1.0.zip`,
con checksum externo y copia Linux en ~/code/dynamic_workflow/dist/.
Windows MSVC crt-static, dumpbin solo DLL del sistema; Linux musl, ldd
statically linked. Ambos ejecutan --version0.1.0. Recibo de procedencia,
hashes, lista exacta y logs en `specs/evidence/m8-package.json`.
El ZIP M7 inferior y su smoke corresponden exclusivamente a sus bytes históricos.
La lista estricta ya se prueba en xtask: cinco payloads más SHA256SUMS,
sin archivos adicionales para roles, skills o workflow; todo va embebido.
El ejemplo ajeno luna-dos-tres.js queda fuera de commits/exportación. Se usa
una exportación exacta de main confirmado con índice Git privado para mantener
limpia la fuente del paquete sin mover ni ignorar ese archivo del usuario.

Instalación del ZIP M8 comprobada en Windows y WSL: wrapper install.cmd/sh,
--version, doctor, ayuda run y uninstall --purge pasan con homes temporales,
estado privado y PATH sin Node/Rust/Python/compiladores. Se compararon los seis
archivos de skills embebidos con las fuentes, incluido openai.yaml con false;
el binario instalado coincide byte a byte con el ZIP. Tras uninstall, binario,
skill code-review y auth ausentes. Cero modelos; no es un smoke autenticado.
La instalación real del usuario conserva M7; no se actualizó silenciosamente.
El primer intento Windows no pudo localizar Codex por WinError5 del sandbox;
el reintento escalado pasó. Package también necesitó wsl.exe escalado; Git
elevado rechazó ownership del export y se resolvió con safe.directory limitado
al entorno del proceso, sin modificar configuración Git real ni el índice real.

Las nueve tareas tienen su commit en main (T9:8d6979c). La auditoría de
aceptación distingue tests/fixtures reales de casos sintéticos: quedan
únicamente D2 (login Linux), D8 (herramientas/política nativa y revisión con
fallo sembrado) y P1 (panel visual humano). No se declara aceptación nativa
completa. No se lanzó un cuarto workflow M8 ni se relajó seguridad para cerrar.
Los comandos E2E fallidos siguen disponibles como tests ignorados en
crates/codex-wf/tests/m8_e2e.rs; requieren CODEX_WF_E2E=1, un root nuevo
CODEX_WF_E2E_ROOT y CODEX_HOME temporal contenido en él.

Limpieza periódica de cierre: ejecutar después del último commit/check,
conservar fuentes/Git/cambios ajenos, ZIP/checksum y evidencias; verificar
procesos y rutas antes de retirar target y duplicados temporales. El recibo
local de ejecución y tamaños queda en spikes/m0/private/m8-cleanup-summary.json.
No recompilar tras limpiar salvo que un cambio posterior lo justifique.

## Registro del cierre M7

Fecha: 2026-11-07. Rama: `main`. **Cierre por la condición (b)**: M0–M7
implementados y confirmados; CI y package Windows/WSL pasan, smoke completo
Windows pasa. Solo quedan D2/P1/P2 y los pasos humanos indicados. No se declara
éxito completo de §1 ni smoke Linux verde.

## Artefacto

- ZIP: `$env:CODEX_WF_REPO\dist\codex-wf-0.1.0.zip`.
- SHA-256: `122d19668de4d4861ab6cc1de0cf629ce4e6d4d252b2b2f47426195cc7a8d495`.
- Commit fuente: `636656a176b2ae7eee6f341d8c007a76688bda12`.
- Copia Linux: `~/code/dynamic_workflow/dist/codex-wf-0.1.0.zip`, mismo hash.
- Contenido: LEEME, install.cmd, install.sh, SHA256SUMS y binarios MSVC
  crt-static / Linux musl. Sin auth, configuración, estado ni toolchains.
  Windows no está firmado. `dist/` no se versiona.

`cargo xtask package` pasó desde Windows y también por separado en Linux nativo.
Exige main limpio y comprueba el commit antes/después. Releases ejecutaron
`--version`; dumpbin solo DLL del sistema y ldd `statically linked`.
SHA256SUMS valida cinco payloads y registra el commit. Los tests rechazan
árbol sucio, rutas adicionales y hashes alterados. Los commits posteriores al
origen del ZIP son documentación; no se atribuye el smoke a otros bytes.

## Implementación y evidencia

| Hito | Resultado | Límite |
|---|---|---|
| M0 | Fixtures saneadas, eventos/schema, worktree, MCP, aprobación, 6/16 agentes, QuickJS y enlace estático | Modelos Linux D2; visual/host P1/P2 |
| M1 | Parser, aislamiento JS, scheduler, límites, journal y reuso; tests/CI ambos sistemas | Backend falso, sin confundir con modelos reales |
| M2 | Backend, streaming, cancelación de árbol, worktrees propios, runner/IPC; E2E Windows schema y stop/resume | E2E autenticado Linux D2 |
| M3 | Cuatro vistas, controles, resize, lectura concurrente y reapertura; snapshots y PTY ambos sistemas | Inspección de split/foco P1 |
| M4 | MCP/skills, preview/token/elicitation, install/doctor y fallback; TUI Windows y MCP con agente real | TUI Linux D2; cierre de host P2 |
| M5 | Workflows guardados, args, presupuesto explícito y limpieza conservadora; E2E Windows | E2E autenticado Linux D2 |
| M6 | Monitor/loop/cron, sesión alojada, leases/supervisor, avisos externos; despertar/cierre nativos Windows | Despertares Linux D2 |
| M7 | Self-install, assets embebidos, ZIP dual, hashes, smoke y documentación | Smoke Linux falla solo por login D2 |

El [historial](historial-verificacion.md) conserva los comandos, commits por
tarea, rojos/verdes y decisiones. Sus antiguos bloqueos de toolchain, espacio
y M6/M7 pendientes están superados y no describen el estado actual.

### CI y correcciones

Validación final de `c1d386fdb75e0d591007ae6701cc93a0ce41bc0f`:

- Windows: `cargo xtask ci`, exit0, **227 tests**, docs y deny completos.
  [Recibo](evidence/m7-ci-windows.json), log `.test-homes/m7-docs-windows-ci.log`.
- Linux: mismo comando, exit0, **230 tests**, docs y deny completos.
  [Recibo](evidence/m7-ci-linux.json), log
  `~/code/dynamic_workflow/.test-homes/m7-docs-linux-ci.log`.
- `cargo xtask check`, `cargo test --workspace --locked --offline`, enlaces
  documentales y `git diff --check` también pasaron. No se repitieron modelos.
- La comparación Git de manifiestos, toolchain, .cargo, crates, xtask, assets
  y packaging contra el commit del ZIP confirmó que no cambió la implementación.
  Este registro final y sus recibos solo añaden documentación de resultados.

No se relajaron lints, advisories, licencias ni límites. Cargo-deny necesitó
escalación por el lock read-only de advisory-dbs. CI Windows usa target nativo
explícito para que cargo test no sustituya el xtask.exe que ejecuta CI.
QuickJS corre en un hilo para atender stop durante bucles. Status relee bajo
lease antes de clasificar al runner; lectores de eventos toman lock compartido
para coordinar con append. Todos tienen regresiones rojas/verdes y CI en el
historial. ZIP8 se sustituyó por ZIP9.4.1 al detectar un advisory, sin excepciones.

### Smoke del ZIP real

Comando por sistema, con su Codex nativo:
`CODEX_WF_E2E=1 cargo xtask smoke --package <zip> --codex <native> --auth-file <auth-del-sistema> --root <directorio-nuevo>`.

El comando valida el ZIP antes de crear homes. HOME, USERPROFILE, CODEX_HOME,
CODEX_WF_HOME y temporales son desechables; ACL/0700 privado antes de copiar
auth. La copia se retira incluso al fallar. PATH excluye cargo/rustc/node/
python/python3/gcc/cc. Un único agente read-only con schema `{ok:true}`.
Los tests normales no lanzan Codex ni usan red.

| Comprobación | Windows 0.167.0 | Linux 0.166.0 |
|---|---|---|
| Hash/layout y PATH reducido | Pasa | Pasa |
| DLL del sistema / ELF estático | Pasa | Pasa |
| Wrapper, install, copia/hash y doctor | Pasa | Pasa |
| QuickJS sin agentes, answer42 | Pasa | Pasa |
| Agente real con schema | Pasa | Refresh rechazado D2 |
| Self-uninstall/purge y fuente conservada | Pasa | Pasa |
| Auth temporal retirado | Comprobado | Comprobado |

Windows exit0: `.test-homes/m7-smoke-windows-final-v2/report.json`,
agente `run-1794020763313-c36d1bf76e7949a6bfe2ea317811deab`.
Linux exit1: `~/.cache/codex-wf-smoke-final-v2/report.json`, copia saneada
`.test-homes/m7-smoke-linux-v2-report.json`. Motivo normalizado:
“Your access token could not be refreshed. Please log out and sign in again.”
Retryable=false; no se insiste ni se transfieren credenciales Windows.

Recibos versionados del comando real: [Windows](evidence/m7-smoke-windows.json)
y [Linux](evidence/m7-smoke-linux.json). Conservan el hash y commit del ZIP.

El primer smoke Windows falló antes de inferencia: CMD recibió una ruta con /.
Un fixture CMD sin Codex reprodujo el error y la corrección por componentes
nativos pasa. El primer smoke Linux no conservaba el motivo antes del purge;
se añadió proyección id/reason/retryable, excluyendo razonamiento y campos
extra. Se repitieron esos casos fallidos, nunca modelos verdes.
La instalación de diagnóstico CMD se desinstaló; auth y binarios instalados
ausentes en las tres raíces Windows, sin procesos propios de smoke.

Prueba adicional sin cuota: `sh install.sh` desde la extracción Windows en
`/mnt/d/.../package with spaces/codex-wf-0.1.0` pasa install, doctor, copia
nativa Linux y uninstall/purge; fuente conservada, sin auth/modelos.
Homes/estado en `~/.cache/codex-wf-from-mnt`. El smoke Linux también prueba
script y ELF extraídos sin bit de ejecución.

### M6 y distribución Linux completa

Gates Windows con homes privados: monitor read-only produjo un evento y la
TUI respondió M6_MONITOR_WOKE sin otra entrada; loop every60s despertó una vez
y se detuvo mediante MCP (M6_LOOP_WOKE_AND_STOPPED). Verificadores exigen
evento externo y respuesta posterior reales. Cierre con monitor silencioso/job
activo: session_closed ambos e hijo ausente. Notificación de workflow con
solo id/status produjo M6_WORKFLOW_NOTIFIED. Evidencia filtrada en
`.test-homes/m6-e2e/` y `.test-homes/m6-notify-v2/`; auth/procesos retirados.

La falta de bubblewrap del Codex Linux suelto se resolvió sin sudo en caché.
Además se probó la [distribución oficial completa Codex0.167.0](https://github.com/openai/codex/releases/tag/rust-v0.167.0), SHA256 publicado
y verificado `3bbf75e83de6b58aed28f2cf6e33ad423ec31fd4700a1457b94be557ea5a7c6e`.
Incluye codex-resources/bwrap. --version y sandbox -P :read-only pasan con
PATH del sistema y CODEX_HOME vacío, sin auth/modelos.
Evidencia: `~/.cache/codex-wf-native-0167/`; no se sustituyó Codex real ni su
configuración. Resuelve el requisito técnico; no demuestra despertar Linux
autenticado. Usar una distribución completa de Codex, con sus propios helpers.
El ZIP codex-wf no añade esa dependencia.

El [probe de streaming](evidence/m7-linux-bundled-stream.json) observó la primera
línea antes de terminar el comando read-only, exit0 en 2,551 s, sin auth/modelos.

## Bloqueos reales y pasos humanos

**D2: autenticación Linux.** Requiere que el usuario renueve login en su Codex
nativo Linux. Afecta al agente del smoke y E2E Linux de M0/M2/M4/M5/M6.
Doctor no valida refresh. No se relaja sandbox ni se copia config/auth Windows.
Tras login, repetir solo los casos Linux fallidos en homes temporales:

```bash
cd ~/code/dynamic_workflow
source $CODEX_WF_WINDOWS_REPO/spikes/m0/wsl-env.sh
CODEX_WF_E2E=1 cargo xtask smoke \
  --package $CODEX_WF_WINDOWS_REPO/dist/codex-wf-0.1.0.zip \
  --codex "$HOME/.local/bin/codex" \
  --auth-file "$HOME/.codex/auth.json" \
  --root "$HOME/.cache/codex-wf-smoke-after-login-NUEVO"
```

M6 requiere distribución nativa completa0.167+ y home de gate separado.
No repetir gates Windows verdes ni más de tres despertares por caso.

**P1: inspección visual Windows Terminal.** Verificar split de 60 columnas,
legibilidad y foco en PowerShell/WSL con una ejecución real. Snapshots, resize,
PTY, comandos y fallback ya pasan. La habilidad
computer-use
remite a su guidance:
“Do not automate terminal applications such as Windows Terminal”.
No se automatizó esa UI ni se afirmó aceptación visual.

**P2: cierre del anfitrión.** Windows puede denegar breakaway fuera del sandbox:
se advierte y el runner puede quedar interrupted al cerrar ese host. Falta
aceptación en la terminal real del usuario y al cerrar su última ventana WSL.
No se cierran ventanas ajenas ni se promete supervivencia universal.

Una prueba nativa Linux sin Codex/modelos sí hizo SIGKILL solo al runner propio,
verificado por exe: status interrupted, resume reutilizó agent-1 y stop acabó
stopped. Un auxiliar sobrevivió SIGKILL; se verificó exe/cwd y se terminó.
Informe `~/.cache/codex-wf-hardkill-probe/report.json`, run
`run-1794021297932-ac31fccc9df14322b5f45ea874c29efe`.
Es un fixture de procesos, no E2E Codex. V1 no garantiza limpieza de hijos
Linux tras SIGKILL externo: comprobar/detener los hijos de esa ejecución antes
de reanudar. La parada normal usa stop y sí está probada con árboles de procesos.

[Recibo SIGKILL/resume](evidence/m7-linux-hardkill-resume.json). Una inspección
posterior de /proc confirmó cero procesos propios activos; las cinco raíces
Linux de pruebas no conservan auth ni binario instalado. Recibo local
`.test-homes/m7-cleanup-linux.json`. Se preservan únicamente fuentes/diagnósticos.

No quedan toolchains, compilaciones, paquete ni implementación de hitos
pendientes. Espacio no es bloqueo: el usuario pidió ignorarlo.
Los gates anteriores usaron homes temporales. La instalación real Windows
posterior está autorizada y registrada debajo; no se modificaron memorias.

## Instalación real: órdenes para el usuario

Actualización 2026-11-07, petición explícita «Instala el plugin en nuestro codex
para probarlo»: instalado en Codex Windows real, `%USERPROFILE%\.codex`.
Binario `%USERPROFILE%\.codex-wf\bin\codex-wf.exe`, versión0.1.0, copia exacta
del ejecutable del ZIP verificado. Config MCP absoluto y skills workflow/monitor/
loop comprobados. Doctor exit0 y handshake MCP con tools/list: 17 herramientas.
No se lanzaron agentes ni se leyó/copió auth. Entradas de configuración ajenas
comparadas antes/después y conservadas; skill antigua conservada sin cambios.
Respaldo exacto del config anterior:
`%USERPROFILE%\.codex-wf\backups\config-example.toml`.
Recibo local `.test-homes/real-install-latest.json`. Es instalación de usuario,
no un test ejecutado contra configuración real. Reiniciar Codex para cargar
el nuevo MCP y las skills; usar `$workflow`, no la skill antigua.
CI posterior: `cargo xtask ci` Windows exit0, 227 tests, documentación y deny
completos; log `.test-homes/real-install-windows-ci.log`. Esta comprobación usó
CODEX_HOME temporal y no repitió agentes ni modificó la instalación real.

Órdenes equivalentes para una instalación/actualización desde el ZIP:

```powershell
Expand-Archive -LiteralPath "$env:CODEX_WF_REPO\dist\codex-wf-0.1.0.zip" -DestinationPath '$env:CODEX_WF_REPO\dist\extraido'
Set-Location "$env:CODEX_WF_REPO\dist\extraido\codex-wf-0.1.0"
.\install.cmd
$wf = Join-Path $env:USERPROFILE '.codex-wf\bin\codex-wf.exe'
& $wf doctor
```

En WSL, con su propio Codex completo y login:

```sh
cd $CODEX_WF_WINDOWS_REPO/dist/extraido/codex-wf-0.1.0
sh install.sh
"$HOME/.codex-wf/bin/codex-wf" doctor
```

Reiniciar Codex para cargar skills. Avisos automáticos/monitor/loop requieren
codex-wf session; en Codex directo usar workflow_result. No se modifica PATH.
Uninstall conserva runs; --purge retira solo elegibles, conservando cambios
ajenos/worktrees con aviso y la extracción del ZIP.

## Cumplimiento de §1 y decisiones

§1 es parcial: Windows tiene aprobación, agentes, journal y entrega nativa
probados; falta P1/P2 y Linux autenticado D2. Codex directo usa consulta; aviso
automático requiere sesión alojada. No se marca toda la aceptación como verde.

Se mantuvo AgentBackend, exec, worktrees gestionados propios y aprobación ligada
a preview/caller. Sesiones usan socket/servidor privados y leases de vida, sin
confiar en PID/env de otro hilo ni reabrir sesiones. Límites visibles, cron local,
agrupación y caducidad se prueban con reloj/backend inyectados.
Se documentan las decisiones conservadoras y funcionalidades limitadas de v1;
los detalles y comandos anteriores siguen íntegros en el historial.

## Revisión de defectos del 2026-11-17

La revisión analiza el código de `main` en
`4e8f7ffbac50ee6cfe0c77aee7a68300fde7a6b5`. Se contrastaron el diseño,
la auditoría local anterior y los flujos de persistencia, reanudación,
notificaciones, loops y panel. El alcance de esta revisión es el diagnóstico.

| Prioridad | Hallazgo | Evidencia y corrección propuesta |
| --- | --- | --- |
| Alta | Un intento terminado puede reaparecer como interrumpido. | El runner escribe el evento final y el resultado antes de actualizar el estado. La recuperación convierte cualquier estado activo sin lease en `interrupted`. Reconciliar el resultado durable con el intento actual bajo la lease. [Publicación](../crates/codex-wf/src/runner.rs#L236), [recuperación](../crates/codex-wf/src/runner.rs#L317). |
| Alta | Un fallo al arrancar una reanudación oculta el resultado anterior. | La ruta MCP guarda el script, los argumentos y el estado `prepared` antes de lanzar el proceso. Restaurar la revisión anterior si falla el traspaso. [Lanzamiento](../crates/codex-wf/src/mcp/tokens.rs#L80). |
| Alta | Un fallo al persistir el final de un agente puede acabar en `Completed`. | Un script que captura el rechazo de `agent()` puede seguir y devolver un resultado. Propagar el fallo del almacenamiento al estado terminal del scheduler. [Escritura del final](../crates/wf-engine/src/scheduler.rs#L640). |
| Media | El panel puede corromper un evento sustituido al reparar una cola JSONL incompleta. | El lector mantiene un offset más allá de la última línea completa. Tras truncar y añadir una línea más larga, puede combinar bytes de las dos. Confirmar el offset solo al consumir el salto de línea. [Lector](../crates/wf-tui/src/reader.rs#L39). |
| Media | Un aviso de finalización anterior puede entregarse durante otra ejecución del mismo workflow. | La notificación se identifica por `runId` y el envío puede esperar si la sesión está ocupada. Identificar cada intento y comprobar su vigencia antes de cada envío. [Entrega](../crates/codex-wf/src/notify.rs#L89). |
| Media | Una parada tardía puede cambiar un loop completado a `stopped`, mientras el evento dice `Completed`. | El loop vuelve a aplicar la señal de parada antes de consultar su estado terminal. Conservar el primer desenlace y derivar el evento y el estado persistido de la misma transición. [Loop](../crates/codex-wf/src/commands/watcher/loops.rs#L125). |
| Media | Una consulta al watcher puede sobrescribir el estado terminal con `interrupted` o `session_closed`. | Se lee `running` antes de adquirir la lease. Si el worker publica su final y suelta la lease entre ambas operaciones, la consulta escribe sobre ese final. Releer bajo la lease, como hace el runner. Verificación por lectura del código. [Consulta](../crates/codex-wf/src/commands/watcher.rs#L97). |
| Baja | Un runner que muere en pausa conserva `paused: true` al recuperarse como `interrupted`. | Limpiar la bandera en la misma escritura que cambia el estado y elimina el endpoint. [Recuperación](../crates/codex-wf/src/runner.rs#L317). |

Cinco regresiones de la auditoría anterior volvieron a fallar en Windows. Se
reprodujeron los tres hallazgos de prioridad alta y dos más del planificador:
un intervalo de siete días admite un recordatorio que nunca envía, y el plazo
del monitor deja de comprobarse mientras se espera una entrega. Este último
caso usa un transporte falso que se queda pendiente. [Log](../.test-homes/followup-review-20261117/recheck-windows.log).

La corrupción del panel cuenta con una reproducción archivada para el mismo
commit. El informe anterior también recoge la identidad de referencias
estáticas y otros casos. El informe original está en
[`.test-homes/sectioned-review-20261111/review.md`](../.test-homes/sectioned-review-20261111/review.md).

Tres regresiones nuevas fallaron por las aserciones esperadas en Windows. El
loop ya había enviado su único recordatorio y publicado `Completed`, aunque
su estado persistido era `stopped`. El runner recuperado tenía estado
`interrupted` y `paused: true`. El transporte falso recibió un aviso
`completed` mientras la misma ejecución tenía un nuevo intento activo.
[Pruebas](../.test-homes/followup-review-20261117/tests/regressions.rs) y
[log](../.test-homes/followup-review-20261117/regressions-windows.log).
Reproducción desde la raíz del repo con un `CODEX_HOME` temporal:

```text
cargo test --offline --locked --manifest-path .test-homes/followup-review-20261117/Cargo.toml --test regressions
```

La revisión no incluyó WSL, validación visual en terminal ni las pruebas
integrales que consumen cuota de Codex.

**CI de Windows.** `cargo xtask ci` pasó formato, Clippy, los tests del
workspace y la generación de documentación. La primera ejecución no encontró
`cargo-deny`. Con el binario del repo en el PATH, el sandbox impidió tomar la
lease de la base de avisos. La repetición nativa con `CODEX_HOME` temporal
terminó con código 1 porque la política rechaza `chrono 0.4.45` por falta de
mantenimiento. Licencias, fuentes y dependencias prohibidas pasaron.
[Log de CI](../.test-homes/followup-review-20261117/ci-windows-native.log)
y [aviso informativo de RustSec](https://rustsec.org/advisories/RUSTSEC-2026-0543.html).

`cargo tree --locked --offline -i chrono -e features` confirma dos rutas:
la dependencia directa de `wf-watch` para el calendario y la de `rmcp`
3.9.0, que también activa `schemars/chrono04`. Resolver la política de
dependencias requiere revisar ambas rutas. Al migrar el calendario, conservar
la semántica de cron en hora local y probar los cambios de hora.

**Veredicto para un nuevo paquete de producción.** Aplazarlo hasta corregir la
persistencia terminal y la reanudación, resolver el bloqueo de dependencias
en CI y completar las comprobaciones nativas pendientes.
