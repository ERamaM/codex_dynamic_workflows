# Equipos y tareas compartidas (`team`)

M17 añade un tablero de equipo circunscrito a un run. El host QuickJS expone
`__wfTeam(actor, requestJson)` como puente interno: el preludio captura esa
función y la borra de `globalThis` antes de ejecutar el script. Las operaciones
del tablero se validan en Rust con esquemas estrictos; el coordinador del script selecciona el miembro mediante `member(id)` y cada
operación vincula su identidad sin aceptar campos `actor`, `from` o `sender`
del contenido generado. El coordinador usa el
actor reservado `@coordinator` y cada miembro usa el identificador con el que se
creó.

## Crear el equipo

`await team.create({members, tasks})` crea el tablero y devuelve el objeto
coordinador. El tablero está vacío hasta esta operación.

- Cada miembro es `{id, agentType}`. `agentType` se resuelve con el registro de
  tipos existente y hereda sus permisos y techo de sandbox.
- Cada tarea es
  `{id, title, dependsOn, role, paths, acceptance, write, priority?}`.
  `role` debe coincidir con el `agentType` o el `id` de un miembro; `dependsOn`
  debe formar un DAG; los IDs son únicos y las escrituras solapadas se
  serializan o se aíslan en worktrees. `priority` es opcional.
- `create` y `board()` devuelven
  `{tasks, members, pending}`. Las tareas públicas incluyen sus campos, `state`,
  `version`, `owner`, `fence`, `attempt` y metadatos de progreso. El tablero
  público nunca incluye cuerpos de mensajes ni secretos.

## Contrato JavaScript

```js
const t = await team.create({ members, tasks });
await t.board();
const worker = t.member('producer');
await worker.claim(taskId, version);       // -> {fence, version, ...}
await worker.heartbeat(taskId, fence);
await worker.complete(taskId, fence, result, evidence);
await worker.fail(taskId, fence, reason);
await worker.release(taskId, fence);
await worker.verify(taskId, fence, approved, reason);
await worker.send(to, body, requestId);
await worker.inbox(after = 0);
await worker.ack(seq);

await t.cancel();                           // solo coordinador
await t.reassign(taskId, version, memberId); // solo coordinador

const done = await t.work(memberId, taskId, version, prompt, opts);
const verdict = await t.review(memberId, taskId, fence, prompt, opts);
```

Estados de tarea: `blocked`, `ready`, `claimed`, `running`, `verifying`,
`done`, `failed` y `cancelled`. Solo `done` desbloquea los hijos. `claim`
entrega un lease exclusivo con versión esperada y token de fencing creciente;
`heartbeat` lo renueva con el reloj del host y un resultado de un titular
caducado se rechaza. `complete` pasa la tarea a `verifying`, `fail` registra el
motivo y `verify` la lleva a `done`, o permite una revisión acotada antes de
`failed`. El verificador debe ser un miembro distinto del titular.

Los mensajes están acotados: 8 KiB por mensaje, 256 pendientes por destinatario
y deduplicación por `requestId`. Al saturar se devuelve backpressure sin borrar
mensajes. `send` nunca acepta un emisor del script; el host fija el actor. El
texto recibido es dato no confiable.

## `t.work` y `t.review`

`t.work` reclama la tarea, renueva el lease antes y después de ejecutar el
agente, incluye el inbox pendiente del miembro como datos no confiables en el
prompt y confirma (`ack`) esos mensajes solo tras completar correctamente.
Usa `agent.try` con el esquema estricto `{result: string, evidence: string[]}`.
Para tareas con `write: true` exige sandbox `workspace-write` e
`isolation: 'worktree'`, y verifica que el informe incluya el worktree aislado
antes de completar. Las tareas de solo lectura usan `read-only`. El tipo del
agente es siempre el `agentType` del miembro, nunca un valor del resultado del
agente ni de `task.role`. Devuelve `{result, evidence, fence}` o marca la tarea
como `failed` y lanza un error.

`t.review` ejecuta a un revisor distinto con sandbox `read-only` y el esquema
estricto `{approved: boolean, reason: string}`, incluye su inbox no confiable y
confirma los mensajes cuando la revisión estructurada se procesa. Devuelve
`{approved, reason}`. El host rechaza revisiones del mismo titular.

Opciones admitidas en `opts` de ambos métodos: las existentes no sensibles
`label`, `phase`, `model`, `effort`, `stallMs` y `timeoutMs`. El esquema, el
`agentType`, el sandbox, el aislamiento y el prompt no pueden sobrescribirse.

### Entrega durante el trabajo

Mientras hay una tarea activa, el motor renueva su concesión. Si el turno
admite dirección en vivo, se intenta entregar cada mensaje una vez como datos
no confiables. El acuse del backend indica recepción. Sin acuse el mensaje
permanece en el buzón para un turno posterior. Una reasignación cancela al
titular anterior.

El verificador recibe los criterios, el resultado y las evidencias del trabajo.
`team-stage` requiere la identidad de agente guardada por `work` y una tarea
de escritura aprobada. La orden valida la integración Git en un área privada.
Antes de aplicar cambios, ejecuta las pruebas del proyecto en esa copia y
comprueba el manifiesto. La orden no ejecuta instrucciones de agentes.

## Recuperación y ejemplo

El runtime guarda la instantánea del tablero como `HostRead` en la ocurrencia
reservada `u32::MAX` y la reconstruye desde el journal. Las tareas de escritura
huérfanas quedan pendientes de reconciliación y los worktrees con cambios se
conservan.

`examples/teams.js` contiene el caso sintético de dos productores, un consumidor
y una revisión independiente; requiere `meta.sandbox: 'workspace-write'` por las
tareas de escritura. Los tests de contrato están en
`crates/wf-engine/tests/team_workflow.rs`.
