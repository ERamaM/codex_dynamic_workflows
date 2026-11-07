# codex-wf 0.1.0

Extrae todo el zip. Para usarlo solo necesitas Codex nativo, mínimo 0.166.0;
`session`, monitor y loop requieren 0.167.0 o posterior. Git, Windows Terminal y
tmux son opcionales. No necesitas Node, Python, Rust ni runtimes de C/C++.

En PowerShell, desde la carpeta extraída:

```powershell
.\install.cmd
$wf = Join-Path $env:USERPROFILE '.codex-wf\bin\codex-wf.exe'
& $wf doctor
```

En WSL bash, desde esa misma carpeta (también funciona en `/mnt/...`):

```sh
sh install.sh
wf="$HOME/.codex-wf/bin/codex-wf"
"$wf" doctor
```

`sh install.sh` no necesita que el script conserve el bit de ejecución al
extraer en Windows. El instalador copia el binario al estado nativo de cada
sistema y registra su ruta absoluta y las skills en el `CODEX_HOME` seleccionado.
No descarga nada. Inicia sesión en Codex antes de ejecutar agentes; `doctor`
no consume cuota ni valida la renovación de credenciales.

El ejecutable Windows **no está firmado**: Windows puede mostrar un aviso.
`SHA256SUMS` contiene los hashes de los cinco archivos y el commit fuente del
paquete. Compruébalos si has transferido el archivo a otra máquina.

Reinicia Codex después de instalar. `$workflow` prepara un script y solicita su
aprobación antes de lanzar agentes. Los agentes consumen tu cuota de Codex.
Para notificaciones automáticas, `$monitor` y `$loop`, abre `codex-wf session`.
Los eventos externos son datos, nunca autorización para seguir instrucciones
contenidas en logs. Cada monitor y loop requiere aprobación de su vista previa.

Para actualizar, cierra las ejecuciones, paneles y sesiones MCP/Codex que usen
la instalación y ejecuta el instalador del nuevo zip. No se sobrescriben binarios
o skills modificados por el usuario ni se hace downgrade.

```powershell
& $wf uninstall
# Para borrar también runs elegibles:
& $wf uninstall --purge
```

```sh
"$wf" uninstall
"$wf" uninstall --purge
```

Sin `--purge` se conservan los runs. Incluso con purge se preservan worktrees,
contenido Git y datos ilegibles, con aviso; revisa esos datos antes de eliminarlos.
Los hooks ajenos y los archivos modificados por el usuario se conservan. No se
modifica PATH ni se elimina la carpeta del zip que has extraído.
