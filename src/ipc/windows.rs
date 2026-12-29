use super::{daemon_command, handle_client, read_frame, write_frame, IpcRequest, IpcResponse};
use crate::config::{WINDOWS_MUTEX_NAME, WINDOWS_PIPE_NAME};
use ::windows::{
    core::{Error, PCWSTR},
    Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::{Pipes::*, Threading::*, IO::*},
    },
};
use anyhow::{bail, Result};
use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

const TIMEOUT: u32 = 1200;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub struct IpcServer {
    mutex: Handle,
    owned: bool,
}

// SAFETY: bind releases thread ownership before returning. Only serve can
// reacquire the mutex, and it consumes self on the serving thread.
unsafe impl Send for IpcServer {}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if self.owned {
            unsafe {
                let _ = ReleaseMutex(self.mutex.0);
            }
        }
    }
}

impl IpcServer {
    pub fn bind() -> Result<Self> {
        let name = wide(WINDOWS_MUTEX_NAME);
        unsafe {
            let mutex = Handle(CreateMutexW(None, true, PCWSTR(name.as_ptr()))?);
            if GetLastError() == ERROR_ALREADY_EXISTS {
                bail!("loq-ambience daemon is already running");
            }
            // The open handle keeps the name reserved across the thread handoff.
            ReleaseMutex(mutex.0)?;
            Ok(Self {
                mutex,
                owned: false,
            })
        }
    }

    pub fn serve<F>(mut self, running: Arc<AtomicBool>, handler: F)
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        self.owned = unsafe { WaitForSingleObject(self.mutex.0, 0) } == WAIT_OBJECT_0;
        let name = wide(WINDOWS_PIPE_NAME);
        while running.load(Ordering::Relaxed) {
            let raw = unsafe {
                CreateNamedPipeW(
                    PCWSTR(name.as_ptr()),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    65536,
                    65536,
                    TIMEOUT,
                    None,
                )
            };
            if raw.is_invalid() {
                eprintln!("Cannot create daemon pipe: {}", io::Error::last_os_error());
                break;
            }
            let mut pipe = Pipe {
                handle: Handle(raw),
                asynchronous: true,
            };
            match pipe.connect(&running) {
                Ok(()) => {
                    let _ = handle_client(&mut pipe, &handler);
                    unsafe {
                        let _ = DisconnectNamedPipe(raw);
                    }
                }
                Err(_) if !running.load(Ordering::Relaxed) => break,
                Err(_) => continue,
            }
        }
    }
}

struct Pipe {
    handle: Handle,
    asynchronous: bool,
}

impl Pipe {
    fn connect(&self, running: &AtomicBool) -> io::Result<()> {
        let pipe = self.handle.0;
        self.overlapped(Some(running), |op| unsafe {
            match ConnectNamedPipe(pipe, Some(op)) {
                Err(e) if WIN32_ERROR::from_error(&e) == Some(ERROR_PIPE_CONNECTED) => Ok(()),
                result => result,
            }
        })?;
        Ok(())
    }

    fn overlapped(
        &self,
        running: Option<&AtomicBool>,
        start: impl FnOnce(&mut OVERLAPPED) -> Result<(), Error>,
    ) -> io::Result<usize> {
        let pipe = self.handle.0;
        let event = Handle(
            unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(io::Error::other)?,
        );
        let mut op = OVERLAPPED {
            hEvent: event.0,
            ..Default::default()
        };
        let mut count = 0;
        if let Err(e) = start(&mut op) {
            if WIN32_ERROR::from_error(&e) != Some(ERROR_IO_PENDING) {
                return Err(io::Error::other(e));
            }
            let timeout = if running.is_some() { 150 } else { TIMEOUT };
            loop {
                let error = match unsafe { WaitForSingleObject(event.0, timeout) } {
                    WAIT_OBJECT_0 => break,
                    WAIT_TIMEOUT if running.is_some_and(|flag| flag.load(Ordering::Relaxed)) => {
                        continue
                    }
                    WAIT_TIMEOUT => io::ErrorKind::TimedOut.into(),
                    _ => io::Error::last_os_error(),
                };
                // Cancellation is asynchronous. Keep op, event and the borrowed
                // buffer alive until the kernel confirms completion.
                unsafe {
                    let _ = CancelIo(pipe);
                    let _ = GetOverlappedResult(pipe, &op, &mut count, true);
                }
                return Err(error);
            }
        } else if running.is_some() {
            // ERROR_PIPE_CONNECTED has no pending operation to inspect.
            return Ok(0);
        }
        unsafe { GetOverlappedResult(pipe, &op, &mut count, false) }.map_err(io::Error::other)?;
        Ok(count as usize)
    }
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pipe = self.handle.0;
        if self.asynchronous {
            return self.overlapped(None, |op| unsafe {
                ReadFile(pipe, Some(buf), None, Some(op))
            });
        }
        let mut count = 0;
        unsafe { ReadFile(pipe, Some(buf), Some(&mut count), None) }.map_err(io::Error::other)?;
        Ok(count as usize)
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let pipe = self.handle.0;
        if self.asynchronous {
            return self.overlapped(None, |op| unsafe {
                WriteFile(pipe, Some(buf), None, Some(op))
            });
        }
        let mut count = 0;
        unsafe { WriteFile(pipe, Some(buf), Some(&mut count), None) }.map_err(io::Error::other)?;
        Ok(count as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.asynchronous {
            unsafe { FlushFileBuffers(self.handle.0) }.map_err(io::Error::other)?;
        }
        Ok(())
    }
}

pub fn send_request(req: &IpcRequest) -> Result<IpcResponse> {
    let wide_name = wide(WINDOWS_PIPE_NAME);
    let name = PCWSTR(wide_name.as_ptr());
    let deadline = Instant::now() + Duration::from_millis(TIMEOUT.into());
    let mut retries = 0;
    let handle = loop {
        let result = unsafe {
            CreateFileW(
                name,
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        retries += 1;
        match result {
            Ok(handle) => break Handle(handle),
            Err(e) if retries >= 6 || Instant::now() >= deadline => return Err(e.into()),
            // A single-instance pipe briefly disappears between clients.
            Err(e) if WIN32_ERROR::from_error(&e) == Some(ERROR_FILE_NOT_FOUND) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) if WIN32_ERROR::from_error(&e) == Some(ERROR_PIPE_BUSY) => {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis();
                if remaining == 0 {
                    return Err(e.into());
                }
                unsafe {
                    let _ = WaitNamedPipeW(name, remaining.min(500) as u32);
                }
            }
            Err(e) => return Err(e.into()),
        }
    };
    let mut pipe = Pipe {
        handle,
        asynchronous: false,
    };
    write_frame(&mut pipe, req)?;
    read_frame(pipe)
}

pub fn spawn_detached_daemon(extra_args: &[&str]) -> Result<()> {
    daemon_command(extra_args)?
        .creation_flags(0x0800_0000 | 0x0000_0008 | 0x0000_0200)
        .spawn()?;
    Ok(())
}
