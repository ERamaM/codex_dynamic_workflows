use std::path::Path;

/// Restrict an IPC directory to the current process user.
///
/// # Errors
/// Reports permission updates or verification that fail.
pub fn private_socket_dir(path: &Path) -> Result<(), String> {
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
        let path = path.to_str().ok_or("socket directory must be Unicode")?;
        let owner = process_user_sid().map_err(|error| error.to_string())?;
        let mut sid = string_to_sid(&owner).map_err(|e| format!("socket owner SID: {e}"))?;
        let mut acl = ACL::from_file_path(path, false).map_err(|e| format!("socket ACL: {e}"))?;
        acl.allow(sid.as_mut_ptr().cast(), true, 0x001f_01ff)
            .map_err(|e| format!("socket owner grant: {e}"))?;
        for entry in acl.all().map_err(|e| format!("socket ACL: {e}"))? {
            if entry.string_sid != owner {
                let mut sid =
                    string_to_sid(&entry.string_sid).map_err(|e| format!("socket SID: {e}"))?;
                acl.remove(sid.as_mut_ptr().cast(), None, None)
                    .map_err(|e| format!("socket ACL removal: {e}"))?;
            }
        }
        let entries = acl
            .all()
            .map_err(|e| format!("socket ACL verification: {e}"))?;
        if entries.is_empty()
            || entries
                .iter()
                .any(|e| e.string_sid != owner || e.entry_type != AceType::AccessAllow)
        {
            return Err("socket ACL is not owner-only".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn process_user_sid() -> std::io::Result<String> {
    use winsafe::{HPROCESS, TokenInfo, co};
    let token = HPROCESS::GetCurrentProcess()
        .OpenProcessToken(co::TOKEN::QUERY)
        .map_err(|error| std::io::Error::other(format!("open process token: {error}")))?;
    let information = token
        .GetTokenInformation(co::TOKEN_INFORMATION_CLASS::User)
        .map_err(|error| std::io::Error::other(format!("read process SID: {error}")))?;
    let TokenInfo::User(user) = information else {
        return Err(std::io::Error::other(
            "process token did not return a user SID",
        ));
    };
    let sid = user
        .User
        .Sid()
        .ok_or_else(|| std::io::Error::other("process token user SID missing"))?;
    winsafe::ConvertSidToStringSid(sid)
        .map_err(|error| std::io::Error::other(format!("convert process SID: {error}")))
}
