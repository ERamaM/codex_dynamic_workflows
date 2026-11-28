use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};
/// # Errors
/// Detects development tools reachable in the actual reduced child PATH.
pub fn verify(env: &BTreeMap<OsString, OsString>) -> Result<(), String> {
    let path = env.get(OsStr::new("PATH")).ok_or("smoke PATH missing")?;
    for dir in std::env::split_paths(path) {
        for tool in ["cargo", "rustc", "node", "python", "python3", "gcc", "cc"] {
            if dir.join(tool).is_file()
                || dir.join(format!("{tool}.exe")).is_file()
                || dir.join(format!("{tool}.cmd")).is_file()
            {
                return Err(format!("development tool reachable in smoke PATH: {tool}"));
            }
        }
    }
    Ok(())
}
pub(super) fn system_shell() -> Result<PathBuf, String> {
    let root = std::env::var_os("SystemRoot").ok_or("SystemRoot required")?;
    Ok(PathBuf::from(root).join("System32").join("cmd.exe"))
}
pub(super) fn isolated(root: &Path, codex: &Path) -> Result<BTreeMap<OsString, OsString>, String> {
    let mut env = BTreeMap::new();
    for key in [
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "WSL_DISTRO_NAME",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "no_proxy",
    ] {
        if let Some(value) = std::env::var_os(key) {
            env.insert(key.into(), value);
        }
    }
    for (key, relative) in [
        ("HOME", "home"),
        ("USERPROFILE", "home"),
        ("CODEX_HOME", "codex-home"),
        ("CODEX_WF_HOME", "state"),
        ("APPDATA", "home/AppData/Roaming"),
        ("LOCALAPPDATA", "home/AppData/Local"),
        ("TMP", "tmp"),
        ("TEMP", "tmp"),
        ("TMPDIR", "tmp"),
    ] {
        let path = root.join(relative);
        fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        env.insert(key.into(), path.into_os_string());
    }
    env.insert("CODEX_WF_CODEX".into(), codex.as_os_str().into());
    let mut paths = Vec::new();
    #[cfg(windows)]
    {
        let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot required")?)
            .join("System32");
        paths.push(system.clone());
        paths.push(system.join("WindowsPowerShell/v1.0"));
        paths.push(codex.parent().ok_or("Codex parent missing")?.to_path_buf());
    }
    #[cfg(unix)]
    {
        let tools = root.join("system-tools");
        fs::create_dir(&tools).map_err(|e| e.to_string())?;
        for name in ["sh", "bash", "dirname", "uname", "chmod"] {
            let source = ["/usr/bin", "/bin"]
                .iter()
                .map(|base| Path::new(base).join(name))
                .find(|path| path.is_file())
                .ok_or_else(|| format!("system tool unavailable: {name}"))?;
            std::os::unix::fs::symlink(source, tools.join(name)).map_err(|e| e.to_string())?;
        }
        // Native Codex resolution is explicit; no dev-tool directories are inherited.
        paths.push(tools);
    }
    env.insert(
        "PATH".into(),
        std::env::join_paths(paths).map_err(|e| e.to_string())?,
    );
    verify(&env)?;
    Ok(env)
}
pub(super) fn private(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        use windows_acl::{
            acl::{ACL, AceType},
            helper::string_to_sid,
        };
        let path = path.to_str().ok_or("smoke directory must be Unicode")?;
        let owner = process_user_sid()?;
        let mut sid = string_to_sid(&owner).map_err(|e| format!("smoke owner SID: {e}"))?;
        let mut acl = ACL::from_file_path(path, false).map_err(|e| format!("smoke ACL: {e}"))?;
        acl.allow(sid.as_mut_ptr().cast(), true, 0x001f_01ff)
            .map_err(|e| format!("smoke owner grant: {e}"))?;
        for entry in acl.all().map_err(|e| format!("smoke ACL: {e}"))? {
            if entry.string_sid != owner {
                let mut sid =
                    string_to_sid(&entry.string_sid).map_err(|e| format!("smoke SID: {e}"))?;
                acl.remove(sid.as_mut_ptr().cast(), None, None)
                    .map_err(|e| format!("smoke ACL removal: {e}"))?;
            }
        }
        let entries = acl
            .all()
            .map_err(|e| format!("smoke ACL verification: {e}"))?;
        if entries.is_empty()
            || entries
                .iter()
                .any(|e| e.string_sid != owner || e.entry_type != AceType::AccessAllow)
        {
            return Err("smoke ACL is not owner-only".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn process_user_sid() -> Result<String, String> {
    use winsafe::{HPROCESS, TokenInfo, co};
    let token = HPROCESS::GetCurrentProcess()
        .OpenProcessToken(co::TOKEN::QUERY)
        .map_err(|error| format!("open smoke process token: {error}"))?;
    let info = token
        .GetTokenInformation(co::TOKEN_INFORMATION_CLASS::User)
        .map_err(|error| format!("read smoke process SID: {error}"))?;
    let TokenInfo::User(user) = info else {
        return Err("smoke process token did not return a user SID".into());
    };
    let sid = user.User.Sid().ok_or("smoke process user SID missing")?;
    winsafe::ConvertSidToStringSid(sid)
        .map_err(|error| format!("convert smoke process SID: {error}"))
}

#[cfg(windows)]
pub(super) fn process_alive(pid: u32) -> Result<bool, String> {
    use winsafe::{HPROCESS, co};
    let process = match HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, pid) {
        Ok(process) => process,
        Err(co::ERROR::INVALID_PARAMETER) => return Ok(false),
        Err(error) => return Err(format!("open smoke runner process {pid}: {error}")),
    };
    process
        .WaitForSingleObject(Some(0))
        .map(|wait| wait == co::WAIT::TIMEOUT)
        .map_err(|error| format!("probe smoke runner process {pid}: {error}"))
}

#[cfg(unix)]
pub(super) fn process_alive(pid: u32) -> Result<bool, String> {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(") ")
            .and_then(|(_, fields)| fields.chars().next())
            .map(|state| !matches!(state, 'Z' | 'X'))
            .ok_or_else(|| format!("invalid smoke runner process status for {pid}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("probe smoke runner process {pid}: {error}")),
    }
}
