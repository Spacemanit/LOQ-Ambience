use super::{Capture, SpectrumProcessor, CHUNK_SAMPLES};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::Ordering;

pub(super) fn interrupt(capture: &Capture) {
    // Serialize signaling with clearing the PID before wait() can release it for reuse.
    let _guard = capture.state.lock().unwrap();
    let pid = capture.child_pid.load(Ordering::Relaxed);
    if pid > 0 {
        // SAFETY: This is our unreaped recorder child, never a process group.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

fn recorder() -> Result<(Child, String), String> {
    // Pulse resolves this at connection time, without a blocking pactl subprocess.
    const MONITOR: &str = "@DEFAULT_MONITOR@";
    let spawn = |name: &str, args: &[&str]| {
        Command::new(name)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    };
    match spawn(
        "parec",
        &[
            "--device",
            MONITOR,
            "--format=s16le",
            "--rate=44100",
            "--channels=1",
            "--latency-msec=20",
        ],
    ) {
        Ok(child) => Ok((child, format!("Live (parec: {MONITOR})"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => spawn(
            "pw-record",
            &[
                "--raw",
                "--format=s16",
                "--rate=44100",
                "--channels=1",
                "-P",
                "stream.capture.sink=true",
                "-",
            ],
        )
        .map(|child| (child, "Live (pw-record)".into()))
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                "Install pipewire-pulse (parec) or pipewire-utils (pw-record)".into()
            } else {
                format!("pw-record: {e}")
            }
        }),
        Err(e) => Err(format!("parec: {e}")),
    }
}

pub(super) fn run(capture: &Capture) {
    while capture.running() {
        match recorder() {
            Ok((mut child, status)) => {
                capture
                    .child_pid
                    .store(child.id() as i32, Ordering::Relaxed);
                capture.status(status);
                if let Some(stdout) = child.stdout.take() {
                    read_stream(capture, stdout);
                }
                {
                    let _guard = capture.state.lock().unwrap();
                    capture.child_pid.store(0, Ordering::Relaxed);
                }
                let _ = child.kill();
                let _ = child.wait();
                capture.status("Recorder disconnected, retrying".into());
            }
            Err(error) => capture.status(error),
        }
        capture.retry_delay();
    }
}

fn read_stream(capture: &Capture, mut stdout: ChildStdout) {
    let mut processor = SpectrumProcessor::new();
    let mut fd = libc::pollfd {
        fd: stdout.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut chunk = [0u8; CHUNK_SAMPLES * 2];
    let mut filled = 0;
    while capture.running() {
        // SAFETY: fd is one writable pollfd and stdout owns its descriptor throughout.
        let rc = unsafe { libc::poll(&mut fd, 1, 100) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if !capture.running() {
            break;
        }
        if rc == 0 {
            capture.publish(processor.decay_silence());
            continue;
        }
        match stdout.read(&mut chunk[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        if filled == chunk.len() {
            let samples: [f32; CHUNK_SAMPLES] = std::array::from_fn(|i| {
                i16::from_le_bytes([chunk[2 * i], chunk[2 * i + 1]]) as f32 / 32768.0
            });
            capture.publish(processor.push_samples(&samples));
            filled = 0;
        }
    }
}
