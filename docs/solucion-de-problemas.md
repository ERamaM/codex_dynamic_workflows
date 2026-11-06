# Solución de problemas

## Configuración y login

Ejecuta codex-wf doctor con el mismo entorno que usa Codex. Registro correcto
no demuestra refresh válido: si la renovación falla, inicia sesión tú por el
flujo nativo de ese sistema. No reintentes en bucle ni compartas credenciales
Windows/Linux. En este equipo los E2E Linux requieren ese login y no son verdes.
Install rechaza otra entrada codex-wf, config inválida y skills propias editadas;
conserva datos y backup. No borres hooks/servidores ajenos para evitar el error.
Doctor avisa de autoaprobación global; no certifica políticas de organización
o proyecto. Un cliente sin elicitation no puede iniciar workflows por MCP.

## Panel y vida del proceso

Usa el comando watch devuelto si falla abrir. Se prioriza tmux, split Windows
Terminal y ventana nativa Windows; sin terminal compatible se ofrece comando
manual. WSL toma su distro del entorno. Exit 0 del launcher no demuestra foco:
la inspección visual WT/split/foco real sigue siendo paso humano pendiente.
No captures watch por tubería: requiere terminal interactiva. Q solo cierra
panel; reabrir reconstruye el historial. Si Windows deniega breakaway del Job
del host, el límite se registra: cerrar ese host puede interrumpir al runner.
No se garantiza supervivencia universal; resume requiere aprobación.

La entrega automática del informe se integra en M6; usa workflow_result.
Queue idle/busy se probó en TUI Windows 0.167.0, pero queue exit 0 en hilo cerrado
no demuestra entrega. Nunca se debe reabrir una sesión por un aviso.

## JSON, worktrees y limpieza

MCP usa rutas absolutas y argumentos estructurados. En CLI entrecomilla rutas
con espacios; args es JSON, no shell. PowerShell antiguo puede perder comillas
interiores al invocar nativos: la guía usa un array sin ellas; para objetos
complejos prefiere MCP y comprueba el preview.
Worktrees necesitan Git y repo con commit; fuera de Git falla ese agente con
motivo. Conserva los árboles con cambios y usa sus rutas del informe. Un script
completado puede contener agentes fallidos; distingue ambos estados.

Una limpieza interrumpida puede dejar runs/cleaning-id o .cleaning: se rechaza
iniciar ese run. Conserva los archivos, inspecciona procesos y recupera lo valioso
antes de retirar manualmente una reclamación. No se salta el marcador ni se
borran worktrees por antigüedad.

## Desarrollo

Cargo xtask check ejecuta formato/lints; ci añade tests/doc/deny. No relajes
lints/licencias/sandbox para obtener verde. Los tests normales no necesitan
auth/red; E2E ignorados consumen cuota y solo se ejecutan en los gates con home
temporal. Fallos del sandbox en red cargo, WSL o Git se repiten escalados con
motivo; una denegación se documenta y no se reintenta en bucle. La evidencia y
aceptación humana pendiente quedan en specs/verificacion-final.md.
