# codex-wf

Dynamic workflows para Codex: un script reparte el trabajo entre muchos agentes en segundo plano, con un panel en la terminal y reanudación. Funciona en PowerShell y en WSL bash.

**Versión 0.1.0:** M0–M8 implementados; el cierre y la evidencia por entorno están
en la verificación enlazada abajo. M8 añade actividad y modelo pedido en el panel,
tipos de agente, workflows hijos y revisión de código incluida. El ZIP instala
sin herramientas de desarrollo. La aceptación visual del split y el login Linux
siguen sujetos a los pasos humanos documentados. Monitor, loop y avisos
automáticos usan `codex-wf session`.
Ver [verificación actual](specs/verificacion-final.md), [plan](specs/README.md) y [diseño](specs/00-diseno.md).

## Instalar desde el ZIP

Extrae **todo** `dist/codex-wf-0.1.0.zip`. Solo necesitas la distribución nativa
completa de Codex: mínimo comprobado 0.166.0; sesiones, monitor y loop requieren
0.167.0 o posterior. Git, Windows Terminal y tmux son opcionales. Codex-wf no
necesita Node, Python, Rust, compiladores ni runtimes de C/C++.

PowerShell, desde la carpeta extraída:

```powershell
.\install.cmd
$wf = Join-Path $env:USERPROFILE '.codex-wf\bin\codex-wf.exe'
& $wf doctor
```

WSL bash, incluso desde una carpeta extraída en `/mnt/...`:

```sh
sh install.sh
wf="$HOME/.codex-wf/bin/codex-wf"
"$wf" doctor
```

Windows puede mostrar un aviso porque el ejecutable **no está firmado**.
`SHA256SUMS` incluye hashes y el commit de origen. El instalador copia el binario
al home nativo, registra MCP con ruta absoluta e instala workflow, monitor, loop
y code-review (esta última solo se activa explícitamente); no
modifica `PATH`. Reinicia Codex después de instalar. Cada sistema usa su propio
login y estado. `doctor` no consume cuota ni valida la renovación del token.

Para actualizar, cierra las ejecuciones y sesiones que usen la instalación y
ejecuta el instalador del nuevo ZIP. `uninstall` conserva los runs; `uninstall
--purge` retira los elegibles y preserva worktrees, datos ilegibles y cambios
ajenos con un aviso. Consulta la [guía](docs/guia.md).

## Preparar el entorno de desarrollo

Requiere Rust 1.99 (rust-toolchain.toml) y herramientas C/C++ del sistema para
compilar. Para ejecutar agentes hace falta Codex nativo y login válido. Git,
Windows Terminal y tmux amplían funciones. Estos requisitos de compilación no
son necesarios para instalar el ZIP.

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
cargo xtask package # main limpio; builds nativos Windows y WSL, ZIP verificado
```

`cargo xtask smoke --package <zip> --codex <binario-nativo> --auth-file <auth.json>
--root <directorio-nuevo>` ejecuta la instalación limpia y un agente real. Solo
se usa en el gate autorizado, con `CODEX_WF_E2E=1`; copia auth al home privado de
pruebas y la retira al terminar. No copies configuración entre sistemas.

Los tests normales no invocan Codex. Los E2E ignorados requieren el gate autorizado
y CODEX_WF_E2E=1 con CODEX_HOME temporal; no se ejecutan por rutina. No se hace
push ni se añaden remotos sin petición expresa.

Desde Codex, `$code-review low` prepara la revisión incluida y conserva la
aprobación habitual. También admite `medium`, `high`, `xhigh` y `max`, sin PR,
`ultra`, comentarios ni fixes. Desde CLI: `codex-wf run --name code-review`.
La vista previa muestra el origen real: una definición de proyecto o personal
puede sustituir a la incluida. Revisa `coverage` y `incomplete` en el resultado.
Los [ejemplos de tipos](examples/agent-types.js) y
[composición](examples/sub-workflow.js) también consumen cuota tras aprobarlos.
