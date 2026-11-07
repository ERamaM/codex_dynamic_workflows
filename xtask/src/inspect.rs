use std::{
    path::{Path, PathBuf},
    process::Command,
};
pub(crate) fn binary_version(binary: &Path) -> Result<String, String> {
    let output = Command::new(binary)
        .arg("--version")
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let version = text
        .trim()
        .strip_prefix("codex-wf ")
        .ok_or("unexpected native binary version output")?;
    if !output.status.success() || version != env!("CARGO_PKG_VERSION") {
        return Err(format!("native binary version mismatch: {text}"));
    }
    Ok(version.into())
}
pub(crate) fn dumpbin() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("DUMPBIN") {
        return Ok(path.into());
    }
    if let Ok(output) = Command::new("where.exe").arg("dumpbin.exe").output()
        && output.status.success()
        && let Some(path) = String::from_utf8_lossy(&output.stdout)
            .lines()
            .find(|p| Path::new(p.trim()).is_file())
    {
        return Ok(PathBuf::from(path.trim()));
    }
    let base = std::env::var_os("ProgramFiles(x86)")
        .ok_or("DUMPBIN or Visual Studio Build Tools required for package inspection")?;
    let locator = PathBuf::from(base).join("Microsoft Visual Studio/Installer/vswhere.exe");
    let output = Command::new(locator)
        .args([
            "-latest",
            "-products",
            "*",
            "-find",
            r"VC/Tools/MSVC/**/bin/Hostx64/x64/dumpbin.exe",
            "-utf8",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|path| Path::new(path).is_file())
        .map(PathBuf::from)
        .ok_or_else(|| "dumpbin.exe not found; set DUMPBIN to the installed native tool".into())
}
pub(crate) fn validate_imports(imports: &[String]) -> Result<(), String> {
    const SYSTEM: &[&str] = &[
        "kernel32.dll",
        "kernelbase.dll",
        "ntdll.dll",
        "user32.dll",
        "advapi32.dll",
        "oleaut32.dll",
        "ole32.dll",
        "shell32.dll",
        "bcryptprimitives.dll",
        "bcrypt.dll",
        "ws2_32.dll",
        "userenv.dll",
        "secur32.dll",
        "crypt32.dll",
        "gdi32.dll",
        "combase.dll",
        "comdlg32.dll",
        "powrprof.dll",
        "dbghelp.dll",
        "setupapi.dll",
        "cfgmgr32.dll",
    ];
    if imports.is_empty() {
        return Err("no PE dependency list obtained".into());
    }
    for name in imports {
        let lower = name.to_ascii_lowercase();
        if !(SYSTEM.contains(&lower.as_str())
            || lower.starts_with("api-ms-win-")
            || lower.starts_with("ext-ms-win-"))
        {
            return Err(format!("non-system/C-runtime DLL dependency: {name}"));
        }
    }
    Ok(())
}
pub(crate) fn windows(binary: &Path) -> Result<Vec<String>, String> {
    let output = Command::new(dumpbin()?)
        .arg("/dependents")
        .arg(binary)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "dumpbin failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let imports: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|s| s.to_ascii_lowercase().ends_with(".dll"))
        .map(str::to_string)
        .collect();
    validate_imports(&imports)?;
    Ok(imports)
}
pub(crate) fn linux(binary: &Path) -> Result<String, String> {
    let output = Command::new("ldd")
        .arg(binary)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| e.to_string())?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !(text.contains("not a dynamic executable") || text.contains("statically linked")) {
        return Err(format!("ldd did not confirm a static binary: {text}"));
    }
    Ok(text)
}
