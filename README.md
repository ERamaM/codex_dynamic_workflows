# codex-wf

Dynamic workflows para Codex: un script reparte el trabajo entre muchos agentes en segundo plano, con un panel en la terminal y reanudación. Funciona en PowerShell y en WSL bash.

**Estado:** especificación; aún sin funcionalidad. Ver [el plan](specs/README.md) y [el diseño](specs/00-diseno.md).

## Preparar el entorno de desarrollo

Requiere [rustup](https://rustup.rs); la toolchain se instala sola desde `rust-toolchain.toml`. No hace falta Node.

**Windows:** Visual Studio Build Tools con C++.

**WSL (Ubuntu):**

```bash
sudo apt install build-essential musl-tools
# Instala rustup y Codex nativo Linux en ~/.local/bin/codex e inicia sesión.
git clone $CODEX_WF_WINDOWS_REPO ~/code/dynamic_workflow
cd ~/code/dynamic_workflow
rustup show
command -v musl-gcc
command -v codex # Nunca /mnt/c/...
codex --version
codex login status
cargo install cargo-deny --locked
cargo xtask ci
```

**En ambos:**

```bash
cargo install cargo-deny --locked
git config core.hooksPath .githooks
```

En WSL, trabaja en una copia dentro de `~/code/`, no en `/mnt/d`. Mantén el repo fuera de OneDrive.

## Comprobaciones

```bash
cargo xtask check   # formato y lints
cargo xtask ci      # además: tests, documentación y dependencias
```
