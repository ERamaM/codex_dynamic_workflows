use std::{io::Write, path::Path, process::Command};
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
    let parent = output.parent().ok_or("package output has no parent")?;
    archive::safe_output(output)?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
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
    verify_leeme(&root.join("packaging/LEEME.md"))?;
    verify_install_wrappers(root)?;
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
    write_sidecar(&path, &hash)?;
    println!("Verified package source {commit}; SHA256 {hash}");
    Ok(path)
}

fn verify_leeme(path: &Path) -> Result<(), String> {
    let contents = fs::read_to_string(path).map_err(|error| error.to_string())?;
    let expected = concat!("# codex-wf ", env!("CARGO_PKG_VERSION"));
    if contents.lines().next() != Some(expected) {
        return Err(format!("{} must start with {expected}", path.display()));
    }
    if !contents.contains("--plugin") || !contents.contains(".codex-plugin/plugin.json") {
        return Err(format!(
            "{} must document the local plugin installation path",
            path.display()
        ));
    }
    Ok(())
}

fn verify_install_wrappers(root: &Path) -> Result<(), String> {
    let cmd = fs::read_to_string(root.join("packaging/install.cmd"))
        .map_err(|error| error.to_string())?;
    if !cmd.contains(" install %*") {
        return Err("install.cmd must forward explicit install arguments".into());
    }
    let sh =
        fs::read_to_string(root.join("packaging/install.sh")).map_err(|error| error.to_string())?;
    if !sh.contains(" install \"$@\"") {
        return Err("install.sh must forward explicit install arguments".into());
    }
    Ok(())
}

fn write_sidecar(path: &Path, hash: &str) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("package filename must be Unicode")?;
    if name.contains(['\n', '\r']) {
        return Err("package filename must fit on one line".into());
    }
    let mut sidecar = path.as_os_str().to_os_string();
    sidecar.push(".sha256");
    let sidecar = std::path::absolute(Path::new(&sidecar)).map_err(|error| error.to_string())?;
    archive::safe_output(&sidecar)?;
    let parent = sidecar
        .parent()
        .ok_or("sidecar must have a parent directory")?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    // GNU checksum format escapes backslashes in Unix filenames.
    if name.contains('\\') {
        writeln!(temporary, "\\{hash}  {}", name.replace('\\', "\\\\"))
            .map_err(|error| error.to_string())?;
    } else {
        writeln!(temporary, "{hash}  {name}").map_err(|error| error.to_string())?;
    }
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temporary
        .persist(sidecar)
        .map_err(|error| error.to_string())?;
    Ok(())
}
#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests use temporary package outputs.
mod tests {
    #[test]
    fn package_verifies_leeme_version_matches_workspace() {
        let root = tempfile::tempdir().unwrap();
        let leeme = root.path().join("LEEME.md");
        std::fs::write(&leeme, "# codex-wf 9.9.9\n").unwrap();
        assert!(super::verify_leeme(&leeme).is_err());
        std::fs::write(
            &leeme,
            concat!(
                "# codex-wf ",
                env!("CARGO_PKG_VERSION"),
                "\ninstall --plugin DIR .codex-plugin/plugin.json\n"
            ),
        )
        .unwrap();
        super::verify_leeme(&leeme).unwrap();
    }

    #[test]
    fn package_verifies_install_wrappers_forward_plugin_arguments() {
        let root = tempfile::tempdir().unwrap();
        let packaging = root.path().join("packaging");
        std::fs::create_dir_all(&packaging).unwrap();
        std::fs::write(packaging.join("install.cmd"), "codex-wf install %*\n").unwrap();
        std::fs::write(packaging.join("install.sh"), "\"$binary\" install \"$@\"\n").unwrap();
        super::verify_install_wrappers(root.path()).unwrap();
        std::fs::write(packaging.join("install.sh"), "\"$binary\" install\n").unwrap();
        assert!(super::verify_install_wrappers(root.path()).is_err());
    }

    #[test]
    fn package_sidecar_uses_actual_output_filename_and_handles_extensionless_path() {
        let root = tempfile::tempdir().unwrap();
        for filename in ["custom.zip", "custom"] {
            let output = root.path().join(filename);
            super::write_sidecar(&output, "hash").unwrap();
            let contents =
                std::fs::read_to_string(root.path().join(format!("{filename}.sha256"))).unwrap();
            assert_eq!(contents, format!("hash  {filename}\n"));
        }
    }
}
