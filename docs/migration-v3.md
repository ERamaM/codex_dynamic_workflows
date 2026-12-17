# Migración v2 → v3 y verificación de aceptación (M23-T5)

Este documento describe el formato mínimo del informe de trazabilidad de M23-T5,
la verificación offline de la evidencia, los cambios de v2 a v3, la reversión y
los riesgos de migración. El verificador **no** genera evidencia ni ejecuta
pruebas: solo valida un informe local ya producido.

## Verificador de trazabilidad

Uso reproducible desde la raíz del repositorio, con Python 3 y sin red, Git,
Codex ni procesos externos:

```text
python scripts/verify-v3.py --expected-commit <oid> --report <ruta-local.json>
```

- `--expected-commit` es obligatorio y debe ser un OID Git completo de 40
  caracteres (SHA-1) o 64 (SHA-256). Se compara con el campo `commit` del
  informe; un informe de otro commit falla con `COMMIT_MISMATCH`.
- `--report` (alias `--report-path`) es la ruta del informe JSON local en UTF-8.
- La salida estándar es un único documento JSON estricto. Los errores se
  comunican con códigos y sin incluir valores secretos o el contenido del
  informe.

Códigos de salida:

| Código | Significado |
|---|---|
| `0` | Informe válido y recomendación de producción (`productionRecommended: true`). |
| `1` | Informe válido pero no recomendado para producción (criterios parciales, defectos abiertos críticos/altos o plataformas sin decisión). |
| `2` | Informe inválido, JSON no estricto, codificación incorrecta, commit incorrecto, ausencia de evidencia, test presentado como éxito sin pasar o secreto/canario detectado. |

El resultado JSON incluye `valid`, `productionRecommended`, `verdict`
(`recommended`, `not_recommended` o `invalid`), `summary`, `errors` y `blockers`.
Los bloqueos no invalidan el formato, pero impiden recomendar producción.

## Esquema mínimo del informe

El informe es un objeto JSON UTF-8 sin claves duplicadas, sin `NaN`/`Infinity` y
sin campos desconocidos en ninguno de sus niveles. La versión 1 usa exactamente
estas claves de nivel superior:

| Campo | Tipo | Regla |
|---|---|---|
| `schemaVersion` | entero | Debe ser `1`. |
| `commit` | texto | OID Git completo de 40 o 64 hexadecimales; debe coincidir con `--expected-commit`. |
| `criteria` | lista | Matriz completa de los 49 criterios v3, sin duplicados ni ausencias. |
| `defects` | lista | Defectos con `id`, `severity`, `status` y `summary`. |
| `platforms` | lista | Al menos una decisión por plataforma con `platform`, `decision`, `evidence` y `limitations`. |

### Criterios

Los identificadores obligatorios son los 49 criterios de aceptación de los hitos
v3: `M14.5-T1` a `M14.5-T5`, `M15-T1` a `M15-T5`, `M16-T1` a `M16-T4`,
`M17-T1` a `M17-T5`, `M18-T1` a `M18-T5`, `M19-T1` a `M19-T5`, `M20-T1` a
`M20-T5`, `M21-T1` a `M21-T5`, `M22-T1` a `M22-T5` y `M23-T1` a `M23-T5`.

Cada elemento de `criteria` tiene exactamente:

```json
{
  "id": "M23-T5",
  "requirement": "Paquete y veredicto con evidencia",
  "tests": [{"id": "test_publication_and_package", "status": "passed"}],
  "evidence": ["specs/evidence/v3/M23.md#t5"],
  "result": "verified_offline",
  "limitations": []
}
```

Ejemplo sintético de forma; no es evidencia real ni debe copiarse como resultado.
Las pruebas reales se registran al generar el informe.

- `requirement`: texto no vacío que conserva la trazabilidad requisito → test.
- `tests`: lista no vacía de objetos con exactamente `id` (texto no vacío) y
  `status`. Estados admitidos: `passed`, `failed`, `skipped`, `ignored`,
  `omitted`, `not_run`, `flaky`. Un resultado `verified_offline` o
  `verified_native` exige que todos los tests figuren como `passed`; un test
  saltado, ignorado, omitido, no ejecutado, fallido o intermitente presentado
  como éxito invalida el informe (`TEST_NOT_PASSED`).
- `evidence`: lista no vacía de textos no vacíos. Un criterio obligatorio sin
  evidencia invalida el informe (`EVIDENCE_EMPTY`).
- `result`: uno de los estados siguientes:
  - demostrados: `verified_offline`, `verified_native`;
  - estados parciales o no demostrados: `implemented`, `partial`,
    `unsupported`, `blocked`, `failed`.
  Los estados no demostrados son válidos en el informe, pero bloquean la
  recomendación de producción con `CRITERION_NOT_DEMONSTRATED`. No se ocultan
  fallos ni se rebajan umbrales para convertir un estado parcial en éxito.
- `limitations`: lista de textos; vacía solo si no hay limitación conocida. Las
  limitaciones y la revisión independiente deben ser explícitas en la evidencia
  del hito.

### Defectos y plataformas

Cada defecto tiene exactamente `id` (único), `severity` (`critical`, `high`,
`medium`, `low`), `status` (`open`, `closed`) y `summary` (texto no vacío). Para
recomendar producción debe haber **cero defectos críticos o altos abiertos**;
cualquier defecto abierto de esa severidad produce el bloqueo
`OPEN_HIGH_DEFECT`. Los defectos medios o bajos abiertos se informan, pero no
bloquean por sí solos.

Cada plataforma tiene exactamente `platform` (texto único), `decision`
(`supported`, `partial`, `unsupported`, `unknown`, `blocked`), `evidence` (lista
no vacía) y `limitations` (lista). `partial`, `unknown` y `blocked` bloquean la
recomendación (`PLATFORM_NOT_DECIDED`); debe existir al menos una plataforma
`supported` (`NO_SUPPORTED_PLATFORM`) y las no soportadas deben quedar
explícitamente como `unsupported`.

### Secretos y canarios

El verificador rechaza el informe completo con `SECRET_DETECTED` si aparece un
patrón de credencial conocido (clave privada, token de GitHub, clave de AWS,
clave OpenAI, token de Slack) o un canario sintético (`canary-*`, `canary_*`,
`centinela-*`, etc.). El mensaje de error solo indica el nombre de la regla, no
el valor encontrado. Los hashes Git/ SHA-256 del propio informe no se tratan
como secretos.

### Pruebas negativas obligatorias

`scripts/test-verify-v3.py` es offline y cubre, como mínimo, estos casos de
M23-T5:

- criterio obligatorio ausente o sin evidencia;
- informe de otro commit o con OID incompleto;
- test omitido/ignorado/fallido presentado como resultado verificado;
- secreto canario o credencial común en cualquier texto del informe;
- defecto crítico o alto abierto que impide recomendar producción;
- campos desconocidos, estados inválidos, criterios duplicados/desconocidos,
  JSON inválido y plataforma sin decisión;
- estados parciales válidos que no recomiendan producción;
- OID SHA-1 y SHA-256 y texto UTF-8.

Integración en CI: ejecutar los tests offline junto al resto de validaciones
comunes; no requieren Codex, red ni credenciales.

## Evidencia de entrega M23-T5

Antes de marcar `M23-T5` debe existir un informe real generado tras ejecutar,
desde `main` limpio del commit aprobado (o clon local aislado si hay cambios
ajenos, sin descartar cambios ni enviar a red):

1. validaciones comunes y `scripts/test-publication.py`;
2. Gitleaks sobre historia y árbol, con el informe privado redactado;
3. `actionlint`;
4. `cargo deny --locked check`;
5. `cargo xtask package` y verificación de `SHA256SUMS`, procedencia,
   extracción, instalación y desinstalación en homes temporales;
6. `cargo xtask ci` y registro de RED, GREEN, revisión independiente y
   resultado por plataforma.

No se declara producción, firma, publicación ni instalación por haber compilado.
El informe debe distinguir implementado, verificado offline, verificado nativo,
no soportado y bloqueado, y conservar limitaciones y casos pendientes.

## Cambios de v2 a v3

- Las llamadas existentes conservan los nombres de v2. Consulta `workflow_capabilities` antes de usar las opciones nuevas. El perfil integrado ofrece texto cuando el cliente no acredita soporte visual. El plugin local y el registro directo son alternativas excluyentes.
- Las órdenes de control identifican agente y generación. El backend exec no admite correcciones en vivo. Los equipos guardan tareas, asignaciones y mensajes. `$ultracode` requiere una petición explícita.
- Conserva la carpeta completa de estado. Los controles, checkpoints, canales y versiones de paquetes añaden archivos y referencias. El journal conserva resultados reutilizables. La lectura de datos corruptos debe detenerse ante errores intermedios. No edites a mano un journal con un escritor activo.
- Comprueba antes de restaurar o aplicar un parche. Los checkpoints cubren el ámbito indicado por la previsualización. El staging de equipo es una copia independiente. Los OID Git admiten SHA-1 y SHA-256. Los hashes de contenido usan SHA-256 en ambos casos.
- La recuperación automática por cuota, las reglas de canales y la instalación remota de paquetes requieren configuración expresa. Comprueba los orígenes y la clave del editor por un canal independiente antes de instalar.

## Verificación aislada del ZIP

En un checkout del mismo commit compila el simulador administrativo con `cargo build -p codex-wf --locked --example m23_codex_double`. Elige el ejecutable de `target/debug/examples` correspondiente al sistema. Usa el SHA-256 esperado de una fuente de confianza y el identificador de commit completo.

```text
python scripts/accept-package-v3.py <zip> --sha256 <digest> --commit <oid> --codex <simulador>
```

El simulador solo registra el servidor en el entorno temporal de la prueba. No prueba la interfaz de Codex. Consulta la [matriz de clientes](client-acceptance.md) y el [catálogo](catalog.md).

## Reversión

- Mantener el último ZIP verificado y su checksum sin reemplazar hasta validar
  el candidato. Ante fallo, emitir informe de no aceptación con pasos mínimos,
  propietario y casos pendientes.
- Para revertir un binario v3, detener primero todos los escritores, conservar
  los datos y restaurar el ZIP/binario v2 verificado con su checksum. No se debe
  continuar una ejecución de formato desconocido desde un lector antiguo.
- La migración de datos es aditiva y conserva fixtures v1/v2; no se modifica la
  instalación de uso diario durante la validación. Usar homes temporales y
  limpiar solo artefactos propios que ya no se necesiten.
- Si se revierte un cambio de formato ya escrito por v3, preservar el estado v3
  para análisis o restaurar desde la copia verificada; no borrar datos ajenos.

## Riesgos de migración

| Riesgo | Mitigación |
|---|---|
| Dos estados maestros o escritores simultáneos | Un único journal autoritativo ampliado por versión; parar escritores antes de revertir. |
| Escritura parcial o temporal en otro volumen | Temporal en el mismo volumen, flush y sustitución atómica compatible con Windows. |
| Corrupción intermedia o cola truncada | Rechazar corrupción intermedia; recuperar solo truncado final bajo lease. |
| Enlaces, junctions o escapes de rutas | Evitar enlaces y validar rutas al leer, escribir, importar y limpiar. |
| Eventos de versión futura o lectores antiguos | Omitir variantes desconocidas con aviso; no continuar formatos desconocidos con lectores antiguos. |
| Diferencias Windows/Linux y Unicode | Probar ambos entornos con homes temporales y UTF-8; no asumir rutas ni shell. |
| Evidencia incompleta o fabricada | Informe con los 49 criterios, evidencia real y verificador offline; estados parciales no recomiendan producción. |
| Secretos o rutas privadas en informes | Gitleaks con historia y árbol, informe redactado y rechazo de canarios/credenciales. |
| Regresión de rendimiento o fallos intermitentes | No ocultar fallos ni rebajar umbrales; investigar empeoramiento >15% repetido en dos series y conservar comparativa. |
| Clientes nativos no disponibles | Registrar explícitamente lo pendiente; no atribuir éxito nativo por Linux alojado ni por compilación. |
