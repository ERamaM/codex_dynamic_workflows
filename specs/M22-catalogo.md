# M22 · Catálogo, distribución y plugins

**Implementado y verificado offline** · Requiere M21 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Descubrir, instalar y actualizar workflows reproducibles con procedencia verificable.

## Contrato

Construir catálogo sobre wf-store/workflows.rs, agent_types.rs, embedded.rs e instalación M15. Manifest v1 con namespace, name, semver, minEngine, entry, files y SHA-256, argsSchema, capabilities, sandbox, provenance, dependencies y licencia declarada por autor. Nada de scripts de postinstalación.

## Implementación en orden

### T1 · Descubrimiento

Listar y buscar por nombre, etiquetas, origen y permisos. Mantener precedencia proyecto cercano, personal y builtin. Mostrar colisiones y permitir nombre cualificado para fijar origen. Sin descargas al listar. Exponer descripción y ejemplo de args por CLI, MCP y plugin.

### T2 · Importar y exportar

Exportar paquete determinista desde fuentes autorizadas. Importar directorio o archivo local y catálogo remoto opt-in con origen permitido, checksum fijado y verificación de firma para confiar en editores. No confiar solo en hash aportado por el mismo archivo. Bloquear traversal, links, colisiones de case, duplicados, rutas reservadas y expansión mayor de 32 MiB o 512 entradas.

### T3 · Versiones

Resolver dependencias por versión exacta con lock, detectar ciclos antes de escribir. Inspección previa de cambios en permisos, orígenes y scripts. Actualizar con staging y puntero atómico. Conservar versión anterior y las activas. No ampliar permisos por actualización. Desinstalación segura con referencias.

### T4 · Paquetes útiles

Incluir ejemplos de equipos, auditoría con cobertura, ajuste iterativo hasta pasar tests y migración paralela. Ampliar deep-research con modo web explícito mediante agentes capaces, sin dar red a QuickJS. Separar citas locales y externas, URL, fecha, evidencia y contradicciones. Fuentes inaccesibles dan informe parcial.

### T5 · Distribución

Exportar plugin conforme a M15 y paquete autocontenido por plataforma. Publicar localmente índice reproducible con hashes y origen. Documentar creación, inspección, instalación, actualización, rollback y limpieza. No subir a directorios externos.

## Pruebas

Golden de manifiesto y paquete determinista, homónimo malicioso, zip bomb sintética, symlink, incompatibilidad de engine, firma manipulada, dependencia circular, cambio de sandbox y caída entre staging y activación. Reanudar una ejecución iniciada antes de actualizar. Verificar citas con fuentes ficticias contradictorias y web no disponible.

## Recuperación

Si falla la verificación no cambiar la versión activa. Retirar staging propio tras validar ubicación. Recuperar lock y mostrar motivo. Mantener disponibles workflows locales v2 sin manifiesto.

## Aceptación

- [x] M22-T1 Resolución explicable.
- [x] M22-T2 Paquetes y confianza.
- [x] M22-T3 Versionado reversible.
- [x] M22-T4 Ejemplos y revisión de fuentes.
- [x] M22-T5 Distribución local comprobada.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
