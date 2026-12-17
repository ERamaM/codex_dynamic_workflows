# Catálogo, paquetes y distribución (M22 T2/T3/T5)

Las órdenes `codex-wf catalog` descubren, exportan, verifican, instalan,
actualizan, revierten y desinstalan workflows reproducibles. Todas imprimen
JSON estructurado y nunca ejecutan scripts de postinstalación. El estado de
instalación vive bajo el state root de `codex-wf`; la búsqueda usa el proyecto
indicado por `--cwd` o el directorio actual.

## Búsqueda

```text
codex-wf catalog search [TEXT] [--query TEXT] [--tag TAG]... [--origin ORIGIN]
    [--sandbox read-only|workspace-write] [--cwd DIR]
```

`search` delega en `wf_store::discovery::search` y no descarga nada. Mantiene
la precedencia de proyecto cercano, personal y builtin y acepta nombres
cualificados para fijar el origen. El filtro solo admite `query`, `tag`,
`origin` y `sandbox`; cualquier otro valor de sandbox se rechaza.

## Exportar un paquete local

```text
codex-wf catalog export <workflow.js|dir> --kind package --output out.wfpkg
    [--namespace local] [--name demo] [--version 0.1.0]
    [--min-engine 0.1.0] [--entry workflow.js]
    [--args-schema JSON|@FILE] [--capability CAP]...
    [--sandbox read-only|workspace-write] [--provenance local]
    [--dependency namespace/name=1.2.3]... [--license MIT]
    [--description TEXT] [--tag TAG]... [--example JSON|@FILE]
```

- Un archivo `.js`/`.ts` se empaqueta con su nombre como entrada. Un
  directorio exige `--entry` si no contiene `workflow.js`/`workflow.ts` o un
  único script de nivel superior.
- El manifiesto v1 usa camelCase: `manifestVersion`, `namespace`, `name`,
  `version`, `minEngine`, `entry`, `files` (ruta relativa a SHA-256),
  `argsSchema`, `capabilities`, `sandbox`, `provenance`, `dependencies`,
  `license`, `description`, `tags` y `example`.
- La entrada se parsea con `wf_engine::parse_script_with_hint` antes de
  escribir. Nombre, sandbox y `argsSchema` declarados deben coincidir con el
  `meta` real; el esquema se compila sin referencias externas.
- El formato `.wfpkg` es JSON canónico sin comprimir y sin sellos de tiempo.
  Exportar dos veces la misma fuente produce bytes idénticos, compatibles con
  la verificación de firma Ed25519 de `wf_store::package`.
- Se rechazan enlaces, traversal, colisiones de mayúsculas, nombres reservados,
  más de 512 entradas y más de 32 MiB.

## Inspección, instalación, actualización y reversión

```text
codex-wf catalog inspect <FILE|URL> [--sha256 HEX] [--remote]
    [--key-hex HEX --signature-hex HEX] [--allow-host HOST]...
codex-wf catalog install <FILE|URL> --sha256 HEX [--remote]
    [--key-hex HEX --signature-hex HEX] [--allow-host HOST]...
codex-wf catalog update  <FILE|URL> --sha256 HEX [--remote]
    [--key-hex HEX --signature-hex HEX] [--allow-host HOST]...
codex-wf catalog rollback  <namespace/name>
codex-wf catalog uninstall <namespace/name>
```

- `--sha256` es un digest externo obligatorio para instalar/actualizar y para
  cualquier origen remoto. Se compara con el digest real de los bytes leídos
  antes de decodificar. Para un paquete local se puede aportar
  `--key-hex`/`--signature-hex` para verificar además su firma Ed25519.
- **Remoto opt-in:** una URL solo se descarga con `--remote`, `https://`,
  host en la allowlist incorporada (`raw.githubusercontent.com`, `github.com`,
  `objects.githubusercontent.com`, `codeload.github.com`) o declarado
  explícitamente con `--allow-host`, puerto 443 sin credenciales, sin
  redirecciones, con timeout de 30 s y tope de 32 MiB. Siempre exige
  `--sha256` externo y verifica la firma Ed25519 con `--key-hex` y
  `--signature-hex`; nunca confía en un hash contenido en el propio archivo.
- Antes de `inspect`, `install` o `update` se valida el paquete con
  `wf_store::package::verify` y la entrada real con `wf_engine`: engine mínimo,
  nombre, sandbox y esquema declarados coinciden con el `meta` del script y el
  esquema compila sin recuperación externa. Un fallo de validación no cambia la
  versión activa.
- `install` delega en `wf_store::catalog::install` con el digest canónico
  fijado externamente. El staging y el puntero atómico viven en `wf-store`.
- `update` exige que el id cualificado ya esté activo, una versión semver
  estrictamente mayor, sandbox no ampliado (`read-only` no pasa a
  `workspace-write`) y ninguna capacidad nueva. Conserva la versión anterior
  para `rollback`; `rollback` y `uninstall` delegan en `wf_store::catalog`.
- `inspect` añade `sha256` y `entryValidation` al resultado del catálogo sin
  modificar estado.

## Plugins, distribución por plataforma e índice local

```text
codex-wf catalog export --kind plugin   --output <DIR>
    [--codex-home DIR] [--state-root DIR]
codex-wf catalog export --kind platform --output <DIR>
    [--codex-home DIR] [--state-root DIR]
codex-wf catalog export <DIR|FILE> --kind index --output <index.json|DIR>
    [--origin local]
```

- `plugin` escribe un plugin conforme a M15 reutilizando las constantes y
  helpers de instalación existentes: `.codex-plugin/plugin.json`, `.mcp.json`
  y las skills embebidas. El servidor se resuelve como `codex-wf` en `PATH`. En destino, añade el directorio del binario verificado al `PATH` del cliente. El manifiesto omite las rutas de ambos homes.
- `platform` añade al plugin el binario nativo actual en
  `bin/codex-wf(.exe)` y un `platform.json` determinista con plataforma,
  versión, SHA-256 del binario y hashes de todos los archivos. El directorio
  resultante sigue siendo un plugin M15 válido.
- `index` recorre el origen sin seguir enlaces y genera un `index.json`
  reproducible (sin fecha ni orden dependiente del sistema) con
  `indexVersion`, `origin` y entradas ordenadas. Cada paquete `.wfpkg` aporta
  `id`, versión, ruta relativa, SHA-256 real del archivo, procedencia,
  sandbox, dependencias y metadatos; los directorios plugin/plataforma se
  indexan con el hash de su árbol y el hash del binario verificado. No se sube
  nada a directorios externos ni a la red.

## Límites, recuperación y pruebas

- Los tests de `crates/codex-wf/tests/catalog.rs` son offline, usan homes y
  state roots temporales y no descargan paquetes.
- Un fallo de checksum, firma, schema, metadata o versión devuelve error antes
  de modificar la instalación activa. `wf-store` retira el staging propio y
  conserva la versión anterior y los workflows locales sin manifiesto.
- Exporta desde un directorio dedicado. Se rechazan archivos ocultos y nombres comunes de credenciales. Revisa el contenido antes de compartirlo.
