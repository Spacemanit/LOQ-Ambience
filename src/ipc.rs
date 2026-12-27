use crate::config::{socket_path, Config, DaemonSnapshot, LightMode};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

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
    State { snapshot: DaemonSnapshot },
    Ok { message: String },
    Error { message: String },
}

pub fn send_request(req: &IpcRequest) -> Result<IpcResponse> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path)
        .with_context(|| format!("Cannot connect to daemon at {}", path.display()))?;
    stream.set_read_timeout(Some(Duration::from_millis(1200)))?;
    stream.set_write_timeout(Some(Duration::from_millis(1200)))?;

    let mut payload = serde_json::to_string(req)?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(anyhow!("Daemon closed connection without replying"));
    }
    let resp: IpcResponse = serde_json::from_str(&line)?;
    Ok(resp)
}

pub fn daemon_is_running() -> bool {
    matches!(send_request(&IpcRequest::GetState), Ok(IpcResponse::State { .. }))
}
