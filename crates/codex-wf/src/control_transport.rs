//! Native local IPC. Windows ACL manipulation stays inside the MIT licensed wrapper.
use std::{
    io,
    path::{Path, PathBuf},
};
use tokio::io::{AsyncRead, AsyncWrite};
pub(crate) trait Channel: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug> Channel for T {}
pub(crate) type Stream = Box<dyn Channel>;

fn socket_endpoint(path: &Path) -> io::Result<&str> {
    let path = path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path must be UTF-8"))?;
    if path.len() >= 100 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socket path must be shorter than 100 bytes",
        ));
    }
    Ok(path)
}

pub(crate) fn temporary_socket(
    prefix: &str,
    filename: &str,
) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let directory = builder.tempdir()?;
    let path = directory.path().join(filename);
    #[cfg(unix)]
    if socket_endpoint(&path).is_err() {
        let directory = builder.tempdir_in("/tmp")?;
        let path = directory.path().join(filename);
        socket_endpoint(&path)?;
        return Ok((directory, path));
    }
    socket_endpoint(&path)?;
    Ok((directory, path))
}

#[cfg(windows)]
mod platform {
    use super::{Stream, io};
    use std::ffi::OsStr;
    use tokio::net::windows::named_pipe::NamedPipeServer;
    use weida_winpipe::{OwnerOnlyDacl, create_instance, is_pipe_busy, open_client};
    #[derive(Debug)]
    pub(crate) struct Listener {
        next: NamedPipeServer,
        endpoint: String,
        dacl: OwnerOnlyDacl,
    }

    impl Listener {
        pub(crate) fn bind(endpoint: String) -> io::Result<Self> {
            let dacl = OwnerOnlyDacl::for_current_user()?;
            let next = create_instance(OsStr::new(&endpoint), &dacl, true)?;
            Ok(Self {
                next,
                endpoint,
                dacl,
            })
        }
        pub(crate) async fn accept(&mut self) -> io::Result<Stream> {
            self.next.connect().await?;
            let next = match create_instance(OsStr::new(&self.endpoint), &self.dacl, false) {
                Ok(next) => next,
                Err(error) => {
                    self.next.disconnect()?;
                    return Err(error);
                }
            };
            Ok(Box::new(std::mem::replace(&mut self.next, next)))
        }
    }
    pub(crate) async fn connect(endpoint: &str) -> io::Result<Stream> {
        if !endpoint.starts_with(r"\\.\pipe\codex-wf-") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid local codex-wf pipe",
            ));
        }
        loop {
            match open_client(OsStr::new(endpoint)) {
                Ok(client) => return Ok(Box::new(client)),
                Err(error) if is_pipe_busy(&error) => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
}
#[cfg(unix)]
mod platform {
    use super::{Stream, io, socket_endpoint, temporary_socket};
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
            socket_endpoint(&path)?;
            let inner = tokio::net::UnixListener::bind(&path)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self {
                inner,
                path,
                _directory: directory,
            })
        }
        pub(crate) fn bind_temporary() -> io::Result<(Self, String)> {
            let (directory, path) = temporary_socket("wf-ipc-", "control.sock")?;
            let endpoint = socket_endpoint(&path)?.to_owned();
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

#[cfg(test)]
mod tests {
    #[test]
    fn unix_socket_path_enforces_sun_path_byte_limit() {
        let valid = "é".repeat(49);
        let oversized = "é".repeat(50);
        assert!(super::socket_endpoint(std::path::Path::new(&valid)).is_ok());
        assert!(super::socket_endpoint(std::path::Path::new(&oversized)).is_err());
    }
}
