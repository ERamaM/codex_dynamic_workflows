use std::{path::Path, process::Command};
mod build;
mod wsl;
use crate::{archive, inspect};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};
#[derive(Debug, Default, clap::Args)]
pub struct PackageOptions {
    #[arg(long, requires = "windows_provenance")]
    pub windows_binary: Option<PathBuf>,
    #[arg(long, requires = "windows_binary")]
    pub windows_provenance: Option<PathBuf>,
    #[arg(long)]
    pub output: Option<PathBuf>,
}
#[derive(Debug, Serialize, Deserialize)]
struct WindowsBuild {
    commit: String,
    version: String,
    target: String,
    sha256: String,
    imports: Vec<String>,
}
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}
/// # Errors
/// Packaging requires committed main; neither ignores dirty work nor creates branches.
pub fn ensure_clean(root: &Path) -> Result<String, String> {
    if !git(root, &["status", "--porcelain"])?.trim().is_empty() {
        return Err("package refuses uncommitted changes (including untracked files)".into());
    }
    if git(root, &["branch", "--show-current"])?.trim() != "main" {
        return Err("package requires main without creating or switching branches".into());
    }
    Ok(git(root, &["rev-parse", "HEAD"])?.trim().into())
}
fn unchanged(root: &Path, commit: &str) -> Result<(), String> {
    if ensure_clean(root)? != commit {
        return Err("source commit changed during packaging".into());
    }
    Ok(())
}
fn payload(root: &Path, windows: &Path, linux: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    for name in ["LEEME.md", "install.cmd", "install.sh"] {
        files.insert(
            name.into(),
            fs::read(root.join("packaging").join(name)).map_err(|e| e.to_string())?,
        );
    }
    files.insert(
        "bin/windows-x86_64/codex-wf.exe".into(),
        fs::read(windows).map_err(|e| e.to_string())?,
    );
    files.insert(
        "bin/linux-x86_64/codex-wf".into(),
        fs::read(linux).map_err(|e| e.to_string())?,
    );
    Ok(files)
}
fn verify_windows(binary: &Path, record: &WindowsBuild, commit: &str) -> Result<(), String> {
    let bytes = fs::read(binary).map_err(|e| e.to_string())?;
    if record.commit != commit
        || record.version != env!("CARGO_PKG_VERSION")
        || record.target != "x86_64-pc-windows-msvc"
        || record.sha256 != archive::digest(&bytes)
        || !bytes.starts_with(b"MZ")
    {
        return Err("Windows artifact provenance/hash/version mismatch".into());
    }
    inspect::validate_imports(&record.imports)
}
fn windows_package(
    root: &Path,
    options: &PackageOptions,
    commit: &str,
    output: &Path,
) -> Result<PathBuf, String> {
    if options.windows_binary.is_some() {
        return Err("Windows builds its own PE binary; do not pass imported Windows inputs".into());
    }
    wsl::run(root, commit, None)?;
    let binary = build::binary(root, "x86_64-pc-windows-msvc")?;
    let version = inspect::binary_version(&binary)?;
    let imports = inspect::windows(&binary)?;
    unchanged(root, commit)?;
    let record = WindowsBuild {
        commit: commit.into(),
        version,
        target: "x86_64-pc-windows-msvc".into(),
        sha256: archive::digest(&fs::read(&binary).map_err(|e| e.to_string())?),
        imports,
    };
    let metadata = binary.with_extension("exe.build.json");
    fs::write(
        &metadata,
        serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    wsl::run(root, commit, Some((&binary, &metadata, output)))?;
    unchanged(root, commit)?;
    let package = archive::read_archive(output)?;
    if package.commit != commit || package.version != env!("CARGO_PKG_VERSION") {
        return Err("WSL package returned different provenance".into());
    }
    Ok(output.into())
}
fn linux_package(
    root: &Path,
    options: &PackageOptions,
    commit: &str,
    output: &Path,
) -> Result<PathBuf, String> {
    let staged = build::target_dir(root)?.join("package-input");
    fs::create_dir_all(&staged).map_err(|e| e.to_string())?;
    let binary = staged.join("codex-wf.exe");
    let metadata = staged.join("windows.build.json");
    if let (Some(source), Some(provenance)) = (&options.windows_binary, &options.windows_provenance)
    {
        let record: WindowsBuild =
            serde_json::from_slice(&fs::read(provenance).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        verify_windows(source, &record, commit)?;
        fs::copy(source, &binary).map_err(|e| e.to_string())?;
        fs::copy(provenance, &metadata).map_err(|e| e.to_string())?;
    }
    let record:WindowsBuild=serde_json::from_slice(&fs::read(&metadata).map_err(|e|format!("Windows input not staged; run package on Windows first or pass --windows-binary and --windows-provenance: {e}"))?).map_err(|e|e.to_string())?;
    verify_windows(&binary, &record, commit)?;
    let linux = build::binary(root, "x86_64-unknown-linux-musl")?;
    inspect::binary_version(&linux)?;
    let ldd = inspect::linux(&linux)?;
    fs::write(linux.with_extension("ldd.txt"), ldd).map_err(|e| e.to_string())?;
    unchanged(root, commit)?;
    archive::write_archive(
        output,
        env!("CARGO_PKG_VERSION"),
        commit,
        &payload(root, &binary, &linux)?,
    )?;
    archive::read_archive(output)?;
    Ok(output.into())
}
/// # Errors
/// Builds only committed main, validates static native outputs and packages both platforms.
pub fn run(root: &Path, options: &PackageOptions) -> Result<PathBuf, String> {
    let commit = ensure_clean(root)?;
    let output = options.output.clone().unwrap_or_else(|| {
        root.join("dist")
            .join(format!("codex-wf-{}.zip", env!("CARGO_PKG_VERSION")))
    });
    let output = if output.is_absolute() {
        output
    } else {
        root.join(output)
    };
    let path = if cfg!(windows) {
        windows_package(root, options, &commit, &output)?
    } else {
        linux_package(root, options, &commit, &output)?
    };
    let hash = archive::digest(&fs::read(&path).map_err(|e| e.to_string())?);
    fs::write(
        path.with_extension("zip.sha256"),
        format!("{hash}  codex-wf-{}.zip\n", env!("CARGO_PKG_VERSION")),
    )
    .map_err(|e| e.to_string())?;
    println!("Verified package source {commit}; SHA256 {hash}");
    Ok(path)
}
