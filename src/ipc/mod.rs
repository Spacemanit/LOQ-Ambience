use crate::config::{Config, DaemonSnapshot, LightMode};
use anyhow::{ensure, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{send_request, spawn_detached_daemon, IpcServer};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{send_request, spawn_detached_daemon, IpcServer};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    GetState,
    SetConfig { config: Config, save: bool },
    SetMode { mode: LightMode, save: bool },
    SaveConfig,
    ReloadMatugen,
    ReconnectHid,
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    State { snapshot: Box<DaemonSnapshot> },
    Ok { message: String },
    Error { message: String },
}

pub fn daemon_is_running() -> bool {
    matches!(
        send_request(&IpcRequest::GetState),
        Ok(IpcResponse::State { .. })
    )
}

fn daemon_command(extra_args: &[&str]) -> Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("daemon")
        .args(extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}

// Each connection carries exactly one request and one response.
fn read_frame<T: DeserializeOwned>(reader: impl Read) -> Result<T> {
    let mut bytes = Vec::new();
    BufReader::new(reader.take(4 * 1024 * 1024)).read_until(b'\n', &mut bytes)?;
    ensure!(
        bytes.last() == Some(&b'\n'),
        "Incomplete or oversized IPC frame"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

fn write_frame(mut writer: impl Write, value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

fn handle_client(
    mut stream: impl Read + Write,
    handler: &impl Fn(IpcRequest) -> IpcResponse,
) -> Result<()> {
    let response = match read_frame(&mut stream) {
        Ok(request) => handler(request),
        Err(error) if error.is::<std::io::Error>() => return Err(error),
        Err(error) => IpcResponse::Error {
            message: error.to_string(),
        },
    };
    write_frame(stream, &response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T: Serialize + DeserializeOwned>(value: T) {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &value).unwrap();
        let decoded: T = read_frame(bytes.as_slice()).unwrap();
        assert_eq!(
            serde_json::to_value(value).unwrap(),
            serde_json::to_value(decoded).unwrap()
        );
    }

    #[test]
    fn requests_round_trip() {
        for req in [
            IpcRequest::GetState,
            IpcRequest::SetConfig {
                config: Config::default(),
                save: true,
            },
            IpcRequest::SetMode {
                mode: LightMode::Audio,
                save: false,
            },
            IpcRequest::SaveConfig,
            IpcRequest::ReloadMatugen,
            IpcRequest::ReconnectHid,
            IpcRequest::Stop,
        ] {
            round_trip(req);
        }
    }

    #[test]
    fn responses_round_trip() {
        let snapshot = DaemonSnapshot {
            running: true,
            pid: 42,
            uptime_secs: 1,
            config: Config::default(),
            hid_connected: false,
            hid_device_name: String::new(),
            hid_protocol: String::new(),
            hid_path: String::new(),
            hid_error: Some("offline".into()),
            lamp_count: 0,
            lamps: vec![],
            zone_colors: vec![],
            actual_fps: 30.0,
            capture_ok: true,
            capture_status: "ok".into(),
            screen_strip: vec![],
            audio_bars: vec![0.25],
            audio_peaks: vec![],
            audio_active: false,
            matugen_colors: vec![],
            matugen_source: String::new(),
            update_available: None,
            logs: vec![],
        };
        round_trip(IpcResponse::State {
            snapshot: Box::new(snapshot),
        });
        round_trip(IpcResponse::Ok {
            message: "done".into(),
        });
        round_trip(IpcResponse::Error {
            message: "bad\nrequest".into(),
        });
    }
}
