//! Native local IPC. Windows ACL manipulation stays inside the MIT licensed wrapper.
use std::io;
use tokio::io::{AsyncRead, AsyncWrite};
pub(crate) trait Channel: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug> Channel for T {}
pub(crate) type Stream = Box<dyn Channel>;

#[cfg(windows)]
mod platform {
    use super::{Stream, io};
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
    use windows_acl::{
        acl::{ACL, AceType},
        helper::string_to_sid,
    };
    #[derive(Debug)]
    pub(crate) struct Listener {
        next: NamedPipeServer,
        endpoint: String,
    }

    fn create(endpoint: &str, first: bool) -> io::Result<NamedPipeServer> {
        let pipe = ServerOptions::new()
            .write_dac(true)
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create(endpoint)?;
        let mut acl = ACL::from_object_handle(pipe.as_raw_handle().cast(), false)
            .map_err(|code| io::Error::other(format!("read Windows pipe ACL: error {code}")))?;
        let mut owner = string_to_sid("S-1-3-4")
            .map_err(|code| io::Error::other(format!("parse owner SID: error {code}")))?;
        acl.allow(owner.as_mut_ptr().cast(), false, 0x001f_01ff)
            .map_err(|code| io::Error::other(format!("grant owner pipe rights: error {code}")))?;
        for entry in acl
            .all()
            .map_err(|code| io::Error::other(format!("Windows ACL error {code}")))?
        {
            if entry.string_sid != "S-1-3-4" {
                let mut sid = string_to_sid(&entry.string_sid)
                    .map_err(|code| io::Error::other(format!("Windows ACL error {code}")))?;
                acl.remove(sid.as_mut_ptr().cast(), None, None)
                    .map_err(|code| io::Error::other(format!("Windows ACL error {code}")))?;
            }
        }
        let entries = acl
            .all()
            .map_err(|code| io::Error::other(format!("Windows ACL error {code}")))?;
        if entries.len() != 1
            || entries[0].string_sid != "S-1-3-4"
            || entries[0].entry_type != AceType::AccessAllow
            || entries[0].mask != 0x001f_01ff
        {
            return Err(io::Error::other(
                "control pipe DACL is not restricted to its owner",
            ));
        }
        // Discard any connection established during initial ACL setup, before publication.
        if let Err(error) = pipe.disconnect()
            && error.raw_os_error() != Some(233)
        {
            return Err(error);
        }
        Ok(pipe)
    }
    impl Listener {
        pub(crate) fn bind(endpoint: String) -> io::Result<Self> {
            Ok(Self {
                next: create(&endpoint, true)?,
                endpoint,
            })
        }
        pub(crate) async fn accept(&mut self) -> io::Result<Stream> {
            self.next.connect().await?;
            let next = create(&self.endpoint, false)?;
            Ok(Box::new(std::mem::replace(&mut self.next, next)))
        }
    }
    pub(crate) async fn connect(endpoint: &str) -> io::Result<Stream> {
        loop {
            match ClientOptions::new().open(endpoint) {
                Ok(client) => return Ok(Box::new(client)),
                Err(error) if error.raw_os_error() == Some(231) => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
}
#[cfg(unix)]
mod platform {
    use super::{Stream, io};
    use std::{os::unix::fs::PermissionsExt, path::PathBuf};
    #[derive(Debug)]
    pub(crate) struct Listener {
        inner: tokio::net::UnixListener,
        path: PathBuf,
        _directory: Option<tempfile::TempDir>,
    }
    impl Listener {
        pub(crate) fn bind(endpoint: String) -> io::Result<Self> {
            Self::bind_owned(endpoint, None)
        }
        fn bind_owned(endpoint: String, directory: Option<tempfile::TempDir>) -> io::Result<Self> {
            let path = PathBuf::from(endpoint);
            let inner = tokio::net::UnixListener::bind(&path)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self {
                inner,
                path,
                _directory: directory,
            })
        }
        pub(crate) fn bind_temporary() -> io::Result<(Self, String)> {
            let directory = tempfile::Builder::new().prefix("wf-ipc-").tempdir()?;
            std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
            let endpoint = directory
                .path()
                .join("control.sock")
                .to_str()
                .ok_or_else(|| io::Error::other("IPC directory must be UTF-8"))?
                .to_owned();
            let listener = Self::bind_owned(endpoint.clone(), Some(directory))?;
            Ok((listener, endpoint))
        }
        pub(crate) async fn accept(&mut self) -> io::Result<Stream> {
            Ok(Box::new(self.inner.accept().await?.0))
        }
    }
    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
    pub(crate) async fn connect(endpoint: &str) -> io::Result<Stream> {
        Ok(Box::new(tokio::net::UnixStream::connect(endpoint).await?))
    }
}
pub(crate) use platform::{Listener, connect};
