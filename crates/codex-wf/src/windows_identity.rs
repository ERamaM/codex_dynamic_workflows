use winsafe::{HPROCESS, TokenInfo, co};

pub(crate) fn process_user_sid() -> std::io::Result<String> {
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
