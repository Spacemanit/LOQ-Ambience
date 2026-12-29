use super::{daemon_command, handle_client, read_frame, write_frame, IpcRequest, IpcResponse};
use crate::config::{lock_path, socket_path};
use anyhow::{bail, Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::{
    fs::{OpenOptionsExt, PermissionsExt},
    net::{UnixListener, UnixStream},
    process::CommandExt,
};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

pub fn send_request(req: &IpcRequest) -> Result<IpcResponse> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path)
        .with_context(|| format!("Cannot connect to daemon at {}", path.display()))?;
    let timeout = Some(Duration::from_millis(1200));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    write_frame(&mut stream, req)?;
    read_frame(stream)
}

pub fn spawn_detached_daemon(extra_args: &[&str]) -> Result<()> {
    let mut cmd = daemon_command(extra_args)?;
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 || libc::signal(libc::SIGHUP, libc::SIG_IGN) == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()?;
    Ok(())
}

pub struct IpcServer {
    listener: UnixListener,
    path: PathBuf,
    _lock: File,
}

impl IpcServer {
    pub fn bind() -> Result<Self> {
        let path = lock_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::WouldBlock {
                bail!("loq-ambience daemon is already running");
            }
            return Err(error.into());
        }
        let path = socket_path();
        if let Err(error) = fs::remove_file(&path) {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
        let server = Self {
            listener: UnixListener::bind(&path)?,
            path,
            _lock: lock,
        };
        fs::set_permissions(&server.path, fs::Permissions::from_mode(0o600))?;
        server.listener.set_nonblocking(true)?;
        Ok(server)
    }

    pub fn serve<F>(self, running: Arc<AtomicBool>, handler: F)
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        let mut fd = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = Some(Duration::from_millis(500));
        while running.load(Ordering::Relaxed) {
            let result = unsafe { libc::poll(&mut fd, 1, 150) };
            if result < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if result == 0 {
                continue;
            }
            if fd.revents & libc::POLLIN == 0 {
                break;
            }
            if let Ok((stream, _)) = self.listener.accept() {
                if stream.set_read_timeout(timeout).is_ok()
                    && stream.set_write_timeout(timeout).is_ok()
                {
                    let _ = handle_client(stream, &handler);
                }
            }
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        // Keep the lock inode in place so every startup locks the same file.
        let _ = fs::remove_file(&self.path);
    }
}
