# M7: Empaquetado autocontenido

**Estado:** implementado; aceptación parcial D2/P1/P2 · **Rama:** `main` · **Requiere:** M5 y M6 si se construyó · **Diseño:** §3, §15

M0–M7 ejecutados en orden. Evidencia vigente y pasos humanos en
`verificacion-final.md`; el historial conserva la validación de cada tarea.


**Objetivo:** un único zip que, una vez extraído, se instala con una orden en PowerShell y en WSL, sin instalar nada más.

**Requisito del usuario:** nada de dependencias adicionales. Solo hace falta Codex.

## Tarea 1: Binarios estáticos con todo embebido

Implementada: binario propio en bin, MCP absoluto, manifiesto con hash/versión,
assets y plantilla embebidos. No sobrescribe binarios modificados ni hace downgrade.
Leases de runs, watchers, sesiones y MCP impiden cambiar una instalación activa.
Uninstall conserva runs por defecto; --purge usa el cleaner con sus guardas y
conserva worktrees/Git/datos ilegibles, con aviso, retirando igualmente instalación.
En Windows la auto-desinstalación usa self-replace, sin código unsafe propio ni
scripts de borrado; licencia/política deny pasan sin cambios. Test nativo con
home vacío desde ruta con espacios/acento: copia/hash, doctor, QuickJS answer42,
self-uninstall y purge pasan; paquete fuente conservado, sin auth ni procesos
auxiliares. Dumpbin real solo muestra DLL del sistema, sin runtimes C/C++.
Rustflags +crt-static y target musl configurados; releases y ZIP comprobados
en T2, smoke Windows completo y Linux limitado por login en T3. TDD rojo por APIs/assets
ausentes y por purge con worktree retenido, después verde. Check/workspace Windows.

**Archivos:** modifica `.cargo/config.toml` y `crates/codex-wf/src/commands/install.rs`; crea `crates/codex-wf/src/embedded.rs`.

**Comportamiento:**
- Targets: `x86_64-pc-windows-msvc` con `+crt-static`, y `x86_64-unknown-linux-musl`.
- Skills y plantillas de configuración embebidas con `include_str!`/`include_bytes!`. Nada se descarga al instalar.
- `install` se copia a `~/.codex-wf/bin/`, y registra el MCP con esa ruta absoluta.
- Instalar una versión más nueva sustituye a la anterior, salvo si hay ejecuciones activas: en ese caso avisa y no la cambia.
- `uninstall` deja el sistema como estaba y conserva `~/.codex-wf/runs` salvo con `--purge`.

**Tests:**
- `embedded_skills_match_repo_files`.
- `install_copies_binary_and_registers_absolute_path`.
- `install_works_from_path_with_spaces_and_accents`.
- `install_refuses_replacing_binary_with_active_runs`.
- `uninstall_keeps_runs_unless_purge`.

**Commit:** `feat(install): embed assets and self-install the binary`

## Tarea 2: Paquete

Implementado el comando, versión 0.1.0 y wrappers de instalación. TDD rojo
por APIs ausentes; tres pruebas verdes de árbol sucio, contenido/sumas y
checksum alterado. El comando real rechaza el árbol sucio. Check y tests
workspace pasan en Windows. ZIP 8 se descarta por advisory de cargo-deny;
ZIP 9.4.1 pasa la política sin excepciones. Releases estáticos y generación
real del ZIP pasan desde Windows y Linux, con el mismo hash. El comando exige
main limpio y comprueba el commit antes y después de compilar.

**Archivos:** modifica `xtask/src/main.rs`; crea `packaging/install.cmd`, `packaging/install.sh` y `packaging/LEEME.md`.

**Produce:** `cargo xtask package`, ejecutado en Windows, que:
1. Sincroniza la copia de WSL con el commit actual, y falla si el árbol tiene cambios sin confirmar.
2. Compila ambos binarios en modo release.
3. Genera `dist/codex-wf-<versión>.zip`:

```text
codex-wf-<versión>/
├── LEEME.md
├── install.cmd
├── install.sh
├── SHA256SUMS
└── bin/
    ├── windows-x86_64/codex-wf.exe
    └── linux-x86_64/codex-wf
```

`install.cmd` e `install.sh` solo lanzan el binario correcto con `install` y el resultado de `doctor`. `install.sh` debe funcionar desde `/mnt/...`, y sin el bit de ejecución tras extraer con Windows. `dist/` no se versiona. Sube la versión del workspace a `0.1.0`.

**Tests:**
- `package_rejects_dirty_tree`.
- `zip_contains_expected_files_and_valid_checksums`.

**Commit:** `feat(xtask): build the self-contained package`

## Tarea 3: Prueba de instalación limpia

Implementado `cargo xtask smoke --package <zip> --codex <binario-nativo>`.
`CODEX_WF_E2E=1` y `--auth-file` habilitan el único agente real del gate;
`--root` debe ser un directorio nuevo. Rechaza ZIP no verificado antes de
crear homes. PATH sin herramientas de desarrollo, ACL/0700 privados, env
separado, wrappers reales, doctor, QuickJS, agente con esquema y uninstall
--purge. Informe JSON por comprobación, hash/commit y retirada del auth
incluso ante fallo. Los tests normales no lanzan Codex ni modelos.
TDD: modulo ausente rojo; dos pruebas verdes de archivo invalido/PATH.
Check/workspace Windows pasan. Smoke real Windows completo verde; Linux pasa
salvo el agente, que devuelve el error de refresh D2. Informes saneados en
`specs/evidence/m7-smoke-windows.json` y `m7-smoke-linux.json`.

Prueba el zip real en un entorno sin herramientas de desarrollo, en PowerShell y en WSL:

- `PATH` reducido a sistema más Codex; sin `cargo`, `node`, `python`, `gcc`.
- `HOME`, `USERPROFILE` y `CODEX_HOME` temporales. **No toques la configuración real de Codex.**
- Comprueba: `ldd` indica binario estático; `dumpbin /dependents` no muestra `VCRUNTIME` ni `ucrtbase`; `install`, `doctor` y un workflow de un agente funcionan; `uninstall` limpia lo suyo.

Implementa esto como `cargo xtask smoke`, que acepta `--package <zip>`.

**Commit:** `test(package): verify clean-machine install`

## Tarea 4: Documentación final

**Archivos:** modifica `README.md`, `docs/guia.md` y `specs/00-diseno.md`.

- [x] Instalación: extraer el zip y ejecutar `install.cmd` o `sh install.sh`.
- [x] Indica que el binario no está firmado y que Windows puede avisar.
- [x] Marca como cumplidos o no los criterios de §1.

**No instales en la configuración real** del usuario: deja la orden exacta en `verificacion-final.md`.

**Commit:** `docs: document self-contained install`

## Aceptación

- [ ] `cargo xtask ci`, `package` y `smoke` pasan. **Justificado:** CI y package ambos; smoke Windows completo verde. Agente Linux falla por refresh del token (D2); resto del smoke Linux pasa.
- [x] Un único zip instala en PowerShell y en WSL, sin dependencias salvo Codex.
- [x] `specs/verificacion-final.md` indica la ruta del zip y los pasos manuales.


Cierre M7: ZIP dist/codex-wf-0.1.0.zip de 636656a, SHA256 y comandos
exactos en verificacion-final.md. Package Windows y Linux nativos verdes;
smoke Windows completo verde, Linux solo falla por login. install.sh desde
extraccion Windows /mnt/d pasa sin auth/modelos, con copia/estado nativo.
La distribución completa Codex Linux0.167 incluye bwrap y sandbox pasa;
no se requiere sudo ni cambiar la instalacion real para estos probes.
