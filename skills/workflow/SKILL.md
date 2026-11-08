---
name: workflow
description: Escribe y lanza workflows codex-wf cuando el usuario pide explícitamente ejecutar un workflow con agentes en segundo plano, panel y reanudación.
---

# Workflow

Úsala cuando el usuario pide un workflow. Una solicitud de análisis o implementación
ordinaria no autoriza por sí sola agentes en segundo plano ni gasto adicional.

Lee [la API y los patrones](references/api.md) al escribir el script. Explora el
repositorio si hace falta para elegir entradas concretas y criterios de finalización.
El script dirige el reparto; los agentes realizan las operaciones sobre archivos.
Conserva el alcance pedido y elige el sandbox mínimo: `read-only` para análisis;
`workspace-write` solo para cambios autorizados, preferiblemente en worktrees si
varios agentes pueden escribir. Ajusta tamaño y presupuesto a la tarea solicitada.

Guarda el script en el proyecto y llama `workflow_prepare` con `script_path`,
`cwd` absoluto, `args` y presupuesto en tokens cuando corresponda. También admite
`script` inline. La preparación valida sin ejecutar y devuelve `token` y `preview`.
Llama `workflow_start` con ese token y la vista previa exacta. El servidor muestra
la aprobación con nombre, descripción, fases, permisos, ruta y reutilización si
se reanuda. No sustituyas este paso por comandos CLI autoaprobados. Si se rechaza,
caduca o falla la aprobación, no lo vuelvas a preparar/arrancar salvo nueva petición.
No cambies silenciosamente el script o sus argumentos después de la vista previa.
Pasa args como valor JSON real (objeto/array/número/etc.), sin codificarlo dentro
de una cadena. Comprueba la línea Args (JSON): `[4,5]` y `"[4,5]"` son tipos distintos.

Si el usuario quiere reutilizarlo, `workflow_save` guarda el script del `runId`
con `scope: "project"` o `"personal"`. También se puede pulsar `s` en el panel
y elegir 1 proyecto o 2 personal. El nombre viene de `meta.name`: letras, números,
guion o guion bajo, sin rutas ni puntos. Nunca se sobrescribe: usa otro nombre
para una versión nueva. `workflow_prepare` con `name`, `cwd` y `args` encuentra
primero el workflow del directorio de proyecto más cercano, después el personal
y finalmente los incluidos en el binario. `code-review` viene incluido; su skill
se activa solo si se pide explícitamente. Una sustitución de proyecto/personal
aparece con su origen y sandbox en la vista previa aprobada.
Siempre requiere la misma aprobación antes de ejecutar, incluso tras reiniciar Codex.

Explica el `runId`, el resultado de abrir el panel y el comando manual si no se pudo
abrir. El panel permite pausar, parar/reiniciar agentes y consultar sus detalles;
cerrarlo con `q` deja el runner en marcha. `workflow_pause`, `workflow_continue`
y `workflow_stop` controlan un run vivo. Continuar una pausa no reejecuta el journal.
Para reanudar una interrupción usa `workflow_prepare` con `resume_from`: requiere
otra aprobación. Un run completado requiere además `force: true` explícito.

Comprueba `notification` en la respuesta de `workflow_start`. Con `automatic: true`
la sesión alojada recibe id/estado cuando queda libre; entonces consulta
`workflow_result` para informar. Con `automatic: false`, Codex directo carece de
aviso en reposo: llama a `workflow_wait` para recibir el resultado en este turno,
sin pedir al usuario que vuelva a preguntar. Cada espera dura45 segundos por
defecto (máximo50); si vence y sigue running, puede repetirse hasta20 veces.
Interrumpe la espera ante pausa, estado prepared, petición del usuario o ese
límite, e informa del estado pendiente y de cómo retomarlo. Agotar/cancelar una
espera no para el runner. Si el usuario pidió expresamente dejarlo desconectado,
puedes terminar el turno indicando que en Codex directo no habrá aviso automático.
`workflow_status` consulta estado, `workflow_list` localiza runs y `workflow_open`
reabre el panel. No prometas notificación en segundo plano sin canal alojado.

Redacta el informe desde el sobre de `workflow_result`: resultado útil, cobertura,
fallos, límites aplicados, uso conocido/desconocido y worktrees conservados con sus
rutas. No vuelques logs o datos intermedios enteros. Un resultado en disco de más
de 64 KiB se referencia por `resultPath`; no confundas su ruta con su contenido.
Un script terminado puede contener agentes fallidos: distingue ambos estados.
No inventes comprobaciones nativas, foco de ventanas, entrega de avisos ni costes.
