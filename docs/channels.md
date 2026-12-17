# Canales y automatización reactiva (M21 T1/T5, CLI)

Las órdenes `codex-wf channels` gestionan suscripciones explícitas a eventos
autorizados de fuentes acotadas. Todas imprimen JSON estructurado y trabajan
sobre el estado global de `codex-wf` (`CODEX_WF_HOME` o `~/.codex-wf`). El
destino local de la CLI usa siempre el propietario estable `cli` y la sesión
estable `local`; el proyecto se indica con `--project <DIR>` (alias `--repo`) o,
si se omite, con el directorio actual.

`--project` debe ser una ruta absoluta a un directorio canónico existente. Una
ruta relativa se rechaza antes de dispatch. El propio proyecto no puede
habilitar envíos ni ejecuciones: la suscripción solo declara origen, tipos,
filtro de prefijo de asunto, vigencia en milisegundos UTC y, opcionalmente, una
acción.

## Órdenes

```text
codex-wf channels create --id <ID> --source-id <ID> --kind <KIND>...
    [--filter <PREFIX>] --expires-at <UTC_MS> [--action notify]
    [--project <DIR>]
codex-wf channels list [--project <DIR>]
codex-wf channels pause <ID> [--project <DIR>]
codex-wf channels resume <ID> [--project <DIR>]
codex-wf channels delete <ID> [--project <DIR>]
codex-wf channels pending [<CURSOR> | --cursor <CURSOR>] [--project <DIR>]
codex-wf channels ack <CURSOR> [--project <DIR>]
codex-wf channels failures [<CURSOR> | --cursor <CURSOR>] [--project <DIR>]
codex-wf channels replay <CURSOR> [--project <DIR>]
codex-wf channels poll-file <SOURCE_ID> <RELATIVE> [--project <DIR>]
codex-wf channels poll-file --source-id <ID> --relative <PATH> [--project <DIR>]
codex-wf channels authorize-rule --id <ID> --source-id <ID> --kind <KIND>...
    [--filter <PREFIX>] --expires-at <UTC_MS>
    --workflow <WORKFLOW> --digest <DIGEST>
    [--sandbox read-only|workspace-write] [--args <JSON>] [--project <DIR>]
codex-wf channels trigger <ID> (--cursor <CURSOR> | <CURSOR>) [--project <DIR>]
```

`--kind` puede repetirse o separarse con comas. `--args` es JSON tipado y vale
`null` por defecto. `--action` existe solo para dejar explícito `notify`:
cualquier otra acción se rechaza; las acciones de workflow únicamente se crean
con `authorize-rule`.

## Reglas y adaptadores

- `create` es estrictamente solo notificación. Rechaza acciones de workflow
  antes de llamar a `wf_watch::channels::dispatch`; nunca infiere workflows.
- No existe una orden `ingest` ni forma de inyectar un `ChannelEvent` arbitrario.
  `poll-file` llama a la API de fuente `wf_watch::sources::poll_file` acotada al
  repositorio y entrega el evento producido por el host mediante el ingest
  interno de dispatch.
- `authorize-rule` construye la petición `create` con la acción explícita
  `{workflow, digest, sandbox, args}` y pasa por
  `commands::channel_rules::authorize`, que valida y delega el alta. Rechaza
  ajustes de sandbox peligrosos.
- `trigger` pasa por `commands::channel_rules::trigger` con `{id, cursor}`. Esa
  API recupera la suscripción y el evento pendiente, revalida la regla y solo
  ejecuta automatización expresamente autorizada. No hay disparo implícito.
- `failures` consulta eventos pendientes desde el cursor y devuelve solo los que
  conservan un estado de fallo en la cola; no relanza acciones.
- `replay` reenvía una notificación manual por cursor; no debe usarse para
  relanzar acciones ambiguas.

Las pruebas de contrato de la CLI están en
`crates/codex-wf/tests/channels.rs`.

## Entrega alojada

En una sesión alojada, `channel_create` admite `sourceId: "local-file"`,
`kinds: ["file.changed"]` y el nombre relativo exacto como `filter`.
La primera observación genera un evento y el mismo contenido se deduplica.
Para un monitor de la misma sesión y proyecto usa `local-monitor`,
`monitor.exited` y el identificador de monitor como filtro.
El host sondea una suscripción cada dos segundos. Las rutas ocultas,
enlaces y credenciales conocidas quedan fuera de la fuente de archivos.

La cola reserva cada lote antes de intentar la entrega. Si se pierde la
respuesta, el estado `sending` indica entrega incierta. Comprueba el destino
antes de acusar recibo. Un error de sesión ocupada admite reintentos acotados.
No se reanuda una sesión cerrada.

Los adaptadores de GitHub requieren un transporte autenticado inyectado
por la aplicación que usa `wf_watch::sources`. El receptor local se inicia
solo al invocar `LoopbackWebhook::bind` en esa API. No se registra ningún
listener al instalar ni al iniciar una sesión normal.
