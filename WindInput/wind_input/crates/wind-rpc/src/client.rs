//! 最小同步 RPC 客户端：连 core 的控制通道（named pipe / unix socket），
//! 发一条 JSON-RPC 请求、读一条响应。供 `wind_input config` CLI 触发运行中 core 热重载。
//!
//! 连接失败和目标不匹配必须区分。目标不匹配时，禁止把错误降级为离线写入。

use std::io::{Read, Write};

#[cfg(windows)]
mod installation;
#[cfg(windows)]
pub use installation::{OtherInstallation, verify_control_pipe, verify_process};

use serde_json::Value;
use wind_ipc::rpc::{PROTOCOL_VERSION, Request, Response, encode_message};

/// 只有在发送请求前，确认本机服务端点不存在时才能离线写入。
/// 底层 I/O 错误也可能发生在握手期间，甚至服务已经成功落盘之后。
#[derive(Debug)]
pub struct EndpointMissing;

impl std::fmt::Display for EndpointMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "未找到输入法服务的控制通道")
    }
}

#[cfg(any(unix, windows))]
fn connect_error(err: std::io::Error) -> anyhow::Error {
    let missing = matches!(err.kind(), std::io::ErrorKind::NotFound)
        || (cfg!(unix) && err.kind() == std::io::ErrorKind::ConnectionRefused);
    if missing {
        anyhow::Error::new(err).context(EndpointMissing)
    } else {
        anyhow::Error::new(err).context("连接输入法服务失败")
    }
}

/// 向运行中的 core 发一条请求并取结果。连接失败或 core 返回 error 均为 Err。
pub fn call(suffix: &str, method: &str, params: Value) -> anyhow::Result<Value> {
    let endpoint = crate::server::ctrl_endpoint(suffix);
    let req = Request {
        version: PROTOCOL_VERSION,
        id: 1,
        method: method.to_string(),
        params,
    };
    let frame = encode_message(&req)?;

    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let mut stream = UnixStream::connect(&endpoint).map_err(connect_error)?;
        exchange(&mut stream, &frame, req.id)
    }
    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        let mut stream = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&endpoint)
            .map_err(connect_error)?;
        // MCP and CLI open one pipe per call. Verification must be tied to
        // this handle, including after an input-service restart.
        let info = verify_control_pipe(&mut stream)?;
        if method == "system.info" {
            return Ok(info);
        }
        exchange(&mut stream, &frame, req.id)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = frame;
        anyhow::bail!("RPC 客户端不支持本平台（endpoint={endpoint}）")
    }
}

#[cfg(any(unix, windows))]
fn exchange<S: Read + Write>(stream: &mut S, frame: &[u8], id: u64) -> anyhow::Result<Value> {
    stream.write_all(frame)?;
    let reply = read_response(stream)?;
    anyhow::ensure!(reply.id == id, "输入服务响应编号不匹配，请先查询实际结果。");
    finish(reply)
}

#[cfg(any(unix, windows))]
fn read_response<S: Read>(stream: &mut S) -> anyhow::Result<Response> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > wind_ipc::rpc::MAX_MESSAGE_SIZE {
        anyhow::bail!("响应过大: {len} 字节");
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    Ok(serde_json::from_slice(&payload)?)
}

#[cfg(any(unix, windows))]
fn finish(resp: Response) -> anyhow::Result<Value> {
    if let Some(err) = resp.error {
        anyhow::bail!("{err}");
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::io::{Cursor, Error, ErrorKind};

    #[test]
    fn offline_requires_a_missing_endpoint_before_connecting() {
        assert!(connect_error(Error::from(ErrorKind::NotFound)).is::<EndpointMissing>());
        for kind in [ErrorKind::PermissionDenied, ErrorKind::WouldBlock, ErrorKind::BrokenPipe] {
            assert!(!connect_error(Error::from(kind)).is::<EndpointMissing>());
        }
        #[cfg(windows)]
        assert!(!connect_error(Error::from_raw_os_error(231)).is::<EndpointMissing>());
    }

    #[test]
    fn a_lost_reply_or_wrong_id_never_authorizes_offline_replay() {
        // Cursor appends the request at its current position, then reads any remaining reply.
        let mut lost = Cursor::new(Vec::<u8>::new());
        let error = exchange(&mut lost, b"request", 1).unwrap_err();
        assert_eq!(lost.into_inner(), b"request");
        assert!(!error.is::<EndpointMissing>());

        let reply = encode_message(&Response::success(2, serde_json::json!({}))).unwrap();
        let mut stale = Cursor::new(reply);
        let error = exchange(&mut stale, &[], 1).unwrap_err();
        assert!(error.to_string().contains("编号"));
        assert!(!error.is::<EndpointMissing>());
    }
}
