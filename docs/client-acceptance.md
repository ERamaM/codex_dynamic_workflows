# Aceptación de clientes (M23 T4)

Este documento acompaña a `crates/codex-wf/tests/m23_regression.rs` y a la matriz
de decisión de M14.5. Distingue lo comprobado offline de lo que sigue pendiente
de observación nativa. Ninguna celda nativa se declara soportada por inferencia.

## Evidencia automatizada offline

Comando único:

```text
cargo test -p codex-wf --test m23_regression --offline --locked
```

Cobertura automatizada con router MCP en memoria, backend falso, homes
temporales y sin lanzar Codex real:

- Matriz final M14.5 con la versión del paquete (`m23_regression.rs`):
  `client_matrix_is_final_version_and_marks_native_clients_unknown`.
- Observación de protocolo, versión futura, herramientas duplicadas y UI
  declarada sin interacción demostrada:
  `client_observation_rejects_future_duplicates_and_unproven_visuals`.
- Perfil textual sin ventanas, panel opcional y negociación de renderer:
  `text_profile_is_windowless_and_visual_panel_is_optional`.
- Teclado, foco por ID, contraste monocromo y símbolos sin color:
  `keyboard_focus_and_monochrome_contrast_keep_run_identity`.
- Mensajes largos, límite UTF-8 de 8192 bytes y render Unicode:
  `long_messages_and_unicode_are_bounded_and_render_without_replacement`.
- Desconexión y reconexión del cliente MCP sobre el mismo run durable:
  `mcp_client_disconnect_and_reconnect_keep_run_owned_and_durable`.
- Transporte de aceptación visual: loopback manual, rechazo de origen, fallback
  textual y cierre del visor:
  `visual_acceptance_transport_is_loopback_manual_and_closes_cleanly`.
- Documento y brechas manuales contrastados por el propio test:
  `client_acceptance_doc_matches_automated_evidence_and_manual_gaps`.

## Matriz M14.5 con versión final

Versión final del paquete: `0.1.0`. La prueba automatizada contrasta cada celda
con `CARGO_PKG_VERSION`. Estados: `supported`, `unsupported` o `unknown`. Todas
las celdas nativas quedan en `unknown` (no verificado) porque no hubo acceso a
un cliente nativo real.

| Cliente | transporte | texto | progreso | formulario | navegador | tarjeta | listado | control |
|---|---|---|---|---|---|---|---|---|
| `offline-router` | supported | supported | unknown | unknown | unknown | unknown | supported | supported |
| `cli-windows` | unknown | unknown | unknown | unknown | unknown | unknown | unknown | unknown |
| `cli-wsl` | unknown | unknown | unknown | unknown | unknown | unknown | unknown | unknown |
| `desktop` | unknown | unknown | unknown | unknown | unknown | unknown | unknown | unknown |
| `ide-extension` | unknown | unknown | unknown | unknown | unknown | unknown | unknown | unknown |

La fila `offline-router` procede de la sonda en memoria de M14.5. `browser` y
`card` no obtienen `supported` sin renderer negociado e interacción nativa
demostrada. Las filas `cli-windows`, `cli-wsl`, `desktop` e `ide-extension` no
tienen observación nativa de la versión final y permanecen `unknown`.

## Separación de entornos

- **CI Linux:** ejecuta los tests offline portables del workspace. No prueba un
  cliente Codex nativo, no demuestra Windows y no se atribuye a WSL.
- **WSL:** requiere ejecutar el binario Linux nativo dentro de la distribución,
  con su propio `CODEX_HOME` y estado temporales, y registrar versión, comando y
  resultado por separado. No se probó aquí como cliente nativo.
- **Windows:** el host de desarrollo puede ejecutar los tests offline, pero no
  constituye observación del cliente Codex de escritorio ni de la extensión IDE.
- **Mock de cliente real:** las pruebas usan el router MCP compilado sobre
  transporte en memoria y, para la matriz, observaciones sintéticas de
  `tools/list`. No sustituye a un cliente real: sirve para fijar contratos y
  detectar regresiones antes de la prueba manual.
- **Transporte de aceptación visual:** el visor loopback manual y el recurso
  `MCP Apps` con texto de reserva se ejercitan offline en navegador de prueba
  local; el servidor rechaza orígenes ajenos, no expone el token en la URL del
  modelo y libera socket y temporales al cerrar. La interacción visual nativa en
  escritorio o IDE sigue pendiente.

## Perfil textual y requisitos de interfaz

| Requisito | Evidencia offline | Prueba manual pendiente |
|---|---|---|
| Perfil textual sin ventanas | `text_profile_is_windowless_and_visual_panel_is_optional` | Cliente real: confirmar `panel.opened=false` y ausencia de ventana |
| Panel opcional | Negociación de `surface`, `renderer` y fallback textual | Activar panel explícitamente y cerrarlo sin cancelar el run |
| Teclado | Navegación, pausa y foco por ID en `wf_tui` | Atajos en el cliente real y lector de pantalla |
| Contraste | Render monocromo con símbolos y texto de estado | Tema claro/oscuro y contraste real del terminal |
| Foco | El run seleccionado conserva su ID tras actualizar la lista | Foco real al abrir/cerrar vistas y diálogos |
| Mensajes largos | Límite de 8192 bytes UTF-8, truncado y Unicode sin reemplazo | Prompt largo en el cliente y pegado multibyte |
| Reconexión | Nuevo transporte MCP conserva el run y su propietario | Reconectar el cliente real tras caída o cierre de panel |
| Cierre | Cierre del visor y desconexión dejan el run durable | Cerrar vistas del cliente sin cancelar trabajo |

## Lo que falta explícitamente

- No hay acceso en esta entrega a una instalación nativa del cliente Codex de
  escritorio, de la extensión IDE ni de un terminal Codex real para observar
  `tools/list`, progreso visible, formularios, tarjetas o foco.
- No se ha ejecutado una aceptación visual nativa de `MCP Apps`; solo existe la
  prueba de transporte offline, el rechazo de origen y el fallback textual.
- No se ha recogido observación nativa de `cli-wsl` ni de Linux como entorno
  distinto de CI Linux.
- WSL y Linux alojado no se consideran equivalentes; Windows y WSL no comparten
  estado, configuración ni credenciales.
- Cualquier fila nativa debe seguir `unknown` o `unsupported` hasta registrar la
  versión, el commit, el comando, el resultado y la limitación observada. No se
  rebaja ningún requisito por haber compilado ni por tener un mock en verde.
