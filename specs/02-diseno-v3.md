# Diseño v3 · Orquestación sin fork

Base de referencia [f7e63ac](https://github.com/ERamaM/codex_dynamic_workflows/commit/f7e63ac118f352c940ee794b1ee6ef32f564ecc85eaf984513ad3d6d7e48a0a4), Git SHA-256. El orden, los enlaces y las restricciones globales se mantienen en [README](README.md). Consultar [v2](01-diseno-v2.md) y [API actual](../skills/workflow/references/api.md). Estos contratos son propuestas a implementar. No anunciar disponibilidad hasta verificarla.

## Resultado de producto

Desde el hilo, pedir un workflow, ver su avance, inspeccionar un agente, corregirlo y recoger evidencia sin abrir una ventana externa por defecto en el perfil integrado. Un cierre del visor no cancela trabajo. Se conserva CLI, TUI y web local. Codex oficial sin parchear. No depender de componentes privados del cliente, de inyectar eventos de teclado ni de leer su base de datos. Reutilizar el motor actual y tratar cada cliente como una combinación comprobada de versión, capacidades y plataforma.

## Procedimiento de entrega a DeepSeek

1. Leer AGENTS.md, README de specs, este diseño y el plan activo. Anotar HEAD, formato Git, cambios previos, espacio libre y paquetes afectados. No incorporar cambios ajenos ni borrar borradores. La identidad del implementador externo no se añade como backend de ejecución del producto.
2. Una tarea cada vez. Escribir primero la prueba de regresión mínima, observar su fallo por el motivo correcto. Implementar y repetir. Pasar `cargo xtask check` y `cargo test --workspace --locked` según README. Integrar UI, documentación ES, ayuda y referencias EN de la misma funcionalidad. No dejar comandos ficticios.
3. Entregar al orquestador lista exacta de archivos, contratos alterados, escenario reproducible, comandos, resultados, riesgos y matriz de aceptación. El orquestador inspecciona el diff completo, reproduce casos negativos y solicita correcciones al implementador. Un informe del modelo no sustituye los resultados. El orquestador gestiona Git y avances en main. No push ni instalación real implícita.
4. Al cierre ejecutar `cargo xtask ci`, `python scripts/test-specs-v3.py` y las pruebas propias. Comprobar Windows y WSL por separado, con homes temporales independientes. La orden para implementar no amplía la autorización de pruebas con cuota del README. Usar transporte simulado en pruebas normales. Si falta autorización para una prueba nativa que consume cuota, registrar pendiente y no atribuirle éxito. No marcar aceptación nativa por Linux alojado.
5. Cada hito escribe `specs/evidence/v3/M<id>.md` con revisión base, plataforma, versiones, comandos, exit codes, IDs de casos, muestras sintéticas, limitaciones, reversión y dictamen. Vincular desde verificacion-final.md sin pisar ediciones ajenas. Distinguir implementado, verificado offline, verificado nativo, no soportado y bloqueado. Si falta una capacidad opcional, entregar y probar el camino alternativo. Resolver fallos obligatorios antes de depender de ellos.

## Fronteras

| Responsable | Cambio permitido |
|---|---|
| wf-core | DTO versionados, errores estables, capacidades de AgentBackend, simulador y límites |
| wf-store | Journal, índices reconstruibles, archivos privados, escrituras atómicas y recuperación bajo lease |
| wf-engine | Transiciones puras, scheduling, políticas, QuickJS acotado y determinista con reloj inyectado |
| wf-codex | Adaptadores de AgentBackend, app-server y exec, traducción de eventos y errores |
| wf-watch | Fuentes, vencimientos, colas, sesión y entrega |
| codex-wf | CLI/MCP, autorización, host, orquestación de E/S, UI y migración |
| wf-tui y assets/ui | Proyecciones del mismo estado, accesibilidad y acciones autenticadas |

No introducir procesos ni red en el motor. SHA-256 de contenido independiente del OID Git, soportar OID de 40 y 64 caracteres. Mantener permisos por intersección del llamante, ejecución, tarea y agente. Ningún texto procedente de archivos, mensajes del modelo o eventos concede permisos. Sin segunda confirmación de ejecución solicitada. Aprobaciones de herramientas y operaciones destructivas conservan sus propios controles. Sin presupuesto de tokens implícito. No cambiar topes existentes de agentes, hijos, memoria o concurrencia por replanificación.

## Contrato común propuesto

Mantener DTO y nombres v2 en los endpoints existentes. Los nuevos endpoints MCP usan snake_case externo, los nuevos objetos JSON de dominio camelCase. Mapear expresamente y probar fixtures. Añadir `workflow_capabilities` solo lectura con versión del contrato, backend y capacidades por cliente. Una capacidad desconocida se considera no disponible. Las operaciones nuevas rechazan campos desconocidos de entrada y rechazan versiones futuras. Los lectores de eventos pueden omitir una variante desconocida con aviso sin alterar estados.

```json
{"v":1,"runId":"r1","attemptId":"a2","seq":37,"kind":"agent.progress","agentId":"agent-2","payload":{"phase":"verify","state":"running"}}
```

Ejemplo de envoltorio de proyección, independiente del journal v2. Usar identificadores opacos para intento, operación, tarea y entrega. Secuencia estrictamente creciente dentro del intento bajo un único escritor. Consumidor solicita eventos posteriores a su cursor. Si el tramo ya caducó devolver snapshot completo y cursor coherente. No reutilizar IDs al reiniciar. Estados terminales inmutables por intento. Persistir explícitamente el vínculo con el intento anterior.

Mutaciones dirigidas a una ejecución incluyen run_id, attempt_id y request_id. Para agentes añadir agent_id y generación de intento del agente. Resolver dueño mediante mcp/caller.rs, nunca desde argumentos. Verificarlo también al listar, exportar, guardar y observar. Bloquear el recurso, releer estado y comprobar precondiciones. Misma clave y mismo hash canónico devuelve el recibo original. Clave con otro contenido da conflict. Guardar intención antes de efectos externos. Tras una caída reconciliar o indicar outcome_unknown, nunca repetir ciegamente una escritura. Error uniforme con code, retryable, detalle acotado y saneado. Códigos mínimos invalid_input, not_found (también ajeno), stale_attempt, conflict, unsupported, limit, interrupted, outcome_unknown. No incluir prompts, rutas absolutas, tokens o argumentos de herramientas en telemetría.

## Persistencia y compatibilidad

Conservar la lectura de fixtures v1/v2. Nuevos artefactos bajo el directorio privado de la ejecución, en subdirectorio v3 con versión explícita y manifiesto. El journal autoritativo se amplía con política por versión. No duplicar dos estados maestros. Publicar mediante temporal en el mismo volumen, flush y sustitución atómica compatible con Windows. Recuperar colas JSONL truncadas solo al final y bajo lease. Rechazar corrupción intermedia. Índices caducados se regeneran. Evitar enlaces, junctions y escapes al leer, escribir, importar o limpiar. Distinguir un resultado grande referenciado de uno perdido. Rollback de binario solo tras parar escritores y preservar datos. Nunca continuar una ejecución de formato desconocido desde un lector antiguo.

## Pruebas comunes

- Backend falso, reloj virtual y barreras reproducibles. Duplicado, reordenación, cancelación, pérdida de respuesta, caída antes y después del commit durable, carrera entre dos clientes y reconexión con thread ajeno.
- Matriz exec y app-server, MCP directo y sesión alojada, interfaz sin capacidades opcionales, UTF-8 y rutas con espacios, Windows y Linux. No transferir estado privado entre entornos.
- Todo camino de escritura prueba denegación bajo read-only. Eventos hostiles no activan comandos. Comprobar que logs, informes y capturas usan datos ficticios. El tablero conserva foco por ID, navegación por teclado y explica estados sin depender del color.
- Medir agentes lanzados, reusados, errores, intentos, tiempo hasta primer resultado y tokens conocidos por clase. Desconocido no implica cero. Nunca confundir cobertura de líneas de tests con alcance de revisión.
- Validar todos los contratos y enlaces con los tests offline. Registrar los comandos nativos por separado. Sin nuevos runtimes obligatorios para usuarios finales.

## Referencias a contrastar por versión

[App Server](https://learn.chatgpt.com/docs/app-server), [MCP](https://developers.openai.com/codex/mcp/), [plugins](https://developers.openai.com/plugins/concepts/plugins), [extensiones](https://developers.openai.com/plugins/build/extensions), [navegador](https://developers.openai.com/codex/app/browser/), [workflows](https://code.claude.com/docs/en/workflows), [equipos](https://code.claude.com/docs/en/agent-teams), [checkpoints](https://code.claude.com/docs/en/checkpointing) y [canales](https://code.claude.com/docs/en/channels). Las referencias de Claude describen experiencias deseadas. No importar código ni asumir que los dos proveedores comparten protocolos.
