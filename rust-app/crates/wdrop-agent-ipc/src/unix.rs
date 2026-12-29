use crate::Endpoint;
use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct LocalConnection {
    stream: UnixStream,
}

impl LocalConnection {
    pub fn connect(endpoint: &Endpoint) -> io::Result<Self> {
        let stream = UnixStream::connect(endpoint.name())?;
        if peer_uid(stream.as_raw_fd()) != Some(unsafe { libc::geteuid() }) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self { stream })
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            stream: self.stream.try_clone()?,
        })
    }

    pub fn shutdown(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    pub fn raw_fd(&self) -> i32 {
        self.stream.as_raw_fd()
    }

    pub fn client_pid(&self) -> Option<u32> {
        peer_pid(self.stream.as_raw_fd())
    }

    pub fn peer_uid(&self) -> Option<u32> {
        peer_uid(self.stream.as_raw_fd())
    }
}

impl Read for LocalConnection {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buffer)
    }
}

impl Write for LocalConnection {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub struct LocalListener {
    listener: UnixListener,
    path: PathBuf,
    identity: (u64, u64),
    running: Arc<AtomicBool>,
}

fn socket_identity(path: &std::path::Path) -> io::Result<(u64, u64)> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "Agent 端点已被占用",
        ));
    }
    Ok((metadata.dev(), metadata.ino()))
}

impl LocalListener {
    pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
        let path = PathBuf::from(endpoint.name());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        match socket_identity(&path) {
            Ok(identity) => match UnixStream::connect(&path) {
                Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    if socket_identity(&path).ok() == Some(identity) {
                        fs::remove_file(&path)?;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&path)?;
        let bound = Self {
            listener,
            identity: socket_identity(&path)?,
            path,
            running: Arc::new(AtomicBool::new(true)),
        };
        fs::set_permissions(&bound.path, fs::Permissions::from_mode(0o600))?;
        bound.listener.set_nonblocking(true)?;
        Ok(bound)
    }

    pub fn accept(&self) -> io::Result<Option<LocalConnection>> {
        if !self.running.load(Ordering::SeqCst) {
            return Ok(None);
        }
        match self.listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                Ok(Some(LocalConnection { stream }))
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn wake(&self) {
        self.running.store(false, Ordering::SeqCst);
        if socket_identity(&self.path).ok() == Some(self.identity) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Drop for LocalListener {
    fn drop(&mut self) {
        self.wake();
    }
}

#[cfg(target_os = "linux")]
fn peer_uid(fd: i32) -> Option<u32> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut _ as *mut libc::c_void,
            &mut length,
        )
    };
    (result == 0).then_some(credentials.uid)
}

#[cfg(not(target_os = "linux"))]
fn peer_uid(fd: i32) -> Option<u32> {
    let mut uid = 0;
    let mut gid = 0;
    let result = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
    (result == 0).then_some(uid)
}

#[cfg(target_os = "linux")]
fn peer_pid(fd: i32) -> Option<u32> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut _ as *mut libc::c_void,
            &mut length,
        )
    };
    (result == 0).then_some(credentials.pid as u32)
}

#[cfg(not(target_os = "linux"))]
fn peer_pid(fd: i32) -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        let mut pid: libc::pid_t = 0;
        let mut length = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                &mut pid as *mut _ as *mut libc::c_void,
                &mut length,
            )
        };
        return (result == 0 && pid > 0).then_some(pid as u32);
    }
    #[allow(unreachable_code)]
    None
}
