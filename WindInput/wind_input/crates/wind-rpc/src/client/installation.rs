//! A single Windows session can have both a registered and a portable copy.
//! Check the executable and the actual data roots before sending any user payload.
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use serde_json::Value;
use wind_config::Config;
use wind_ipc::rpc::{PROTOCOL_VERSION, Request, encode_message};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};
use windows::core::PWSTR;

/// A different copy owns the singleton. This is not an offline service.
#[derive(Debug)]
pub struct OtherInstallation {
    kind: &'static str,
    expected: PathBuf,
    actual: PathBuf,
}

impl fmt::Display for OtherInstallation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "困困输入法的{}不一致。当前请求「{}」，运行中的服务使用「{}」。已拒绝读写，请退出另一份输入服务或使用与其一致的程序。",
            self.kind,
            self.expected.display(),
            self.actual.display()
        )
    }
}

impl std::error::Error for OtherInstallation {}

fn check_path(kind: &'static str, expected: &Path, actual: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        expected.is_absolute() && actual.is_absolute(),
        "无法核对困困输入法的{kind}，已拒绝读写。"
    );
    if expected == actual
        || expected
            .canonicalize()
            .is_ok_and(|a| actual.canonicalize().is_ok_and(|b| a == b))
    {
        return Ok(());
    }
    Err(OtherInstallation {
        kind,
        expected: expected.to_owned(),
        actual: actual.to_owned(),
    }
    .into())
}

/// Verify the server on an already-open pipe, including the read-only events pipe.
pub fn verify_process(pipe: &File) -> anyhow::Result<()> {
    let failure =
        |e: windows::core::Error| anyhow::anyhow!("无法核对输入服务的程序路径，已拒绝读写。{e}");
    let mut pid = 0;
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    unsafe {
        GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid).map_err(failure)?;
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(failure)?;
        let _owner = OwnedHandle::from_raw_handle(handle.0);
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
        .map_err(failure)?;
    }
    let server = PathBuf::from(OsString::from_wide(&buffer[..size as usize]));
    let local = std::env::current_exe()
        .map_err(|e| anyhow::anyhow!("无法确定当前程序位置，已拒绝读写。{e}"))?;
    check_path("程序路径", &local, &server)
}

fn probe<S: Read + Write>(stream: &mut S, method: &str, id: u64) -> anyhow::Result<Value> {
    let req = Request {
        version: PROTOCOL_VERSION,
        id,
        method: method.into(),
        params: serde_json::json!({}),
    };
    stream.write_all(&encode_message(&req)?)?;
    let reply = super::read_response(stream)?;
    anyhow::ensure!(reply.id == id, "无法核对输入服务的响应，已拒绝读写。");
    super::finish(reply)
}

fn verify_roots<S: Read + Write>(
    stream: &mut S,
    data: &Path,
    user: &Path,
) -> anyhow::Result<Value> {
    let info = probe(stream, "system.info", 2)?;
    let server_data = info["dataDir"].as_str().unwrap_or_default();
    check_path("程序数据目录", data, Path::new(server_data))?;
    if let Some(server_user) = info.get("userConfigDir") {
        check_path(
            "用户数据目录",
            user,
            Path::new(server_user.as_str().unwrap_or_default()),
        )?;
    } else {
        // A still-running service from before this update can identify its
        // live store with data.locate. Stay on the very same connection.
        let location = probe(stream, "data.locate", 3)?;
        check_path(
            "词库目录",
            &user.join("data"),
            Path::new(location["path"].as_str().unwrap_or_default()),
        )?;
    }
    Ok(info)
}

pub fn verify_control_pipe(pipe: &mut File) -> anyhow::Result<Value> {
    verify_process(pipe)?;
    let data = Config::data_dir().ok_or_else(|| anyhow::anyhow!("无法确定程序数据目录"))?;
    let user = Config::user_config_dir().ok_or_else(|| anyhow::anyhow!("无法确定用户数据目录"))?;
    verify_roots(pipe, &data, &user)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Cursor, Result as IoResult};
    use wind_ipc::rpc::Response;

    #[derive(Default)]
    struct Pipe {
        sent: Vec<u8>,
        replies: Cursor<Vec<u8>>,
    }
    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> IoResult<usize> {
            self.sent.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> IoResult<()> {
            Ok(())
        }
    }
    impl Read for Pipe {
        fn read(&mut self, bytes: &mut [u8]) -> IoResult<usize> {
            self.replies.read(bytes)
        }
    }
    impl Pipe {
        fn reply(&mut self, id: u64, value: Value) {
            self.replies
                .get_mut()
                .extend(encode_message(&Response::success(id, value)).unwrap());
        }
        fn methods(&self) -> Vec<String> {
            let mut raw = self.sent.as_slice();
            let mut results = Vec::new();
            while !raw.is_empty() {
                let n = u32::from_be_bytes(raw[..4].try_into().unwrap()) as usize;
                results.push(
                    serde_json::from_slice::<Request>(&raw[4..4 + n])
                        .unwrap()
                        .method,
                );
                raw = &raw[4 + n..];
            }
            results
        }
    }

    #[test]
    fn installation_handshake_refuses_a_different_program_and_a_changed_store() {
        let data = Path::new(r"C:\kk-test-a\data");
        let user = Path::new(r"C:\kk-test-a\userdata");
        let running = Path::new(r"C:\kk-test-b\KunKunIME.exe");
        let e = check_path(
            "程序路径",
            Path::new(r"C:\kk-test-a\KunKunIME.exe"),
            running,
        )
        .unwrap_err();
        assert!(e.is::<OtherInstallation>() && e.to_string().contains("kk-test-b"));
        let mut a = Pipe::default();
        a.reply(2, json!({"dataDir":data,"userConfigDir":user}));
        assert!(verify_roots(&mut a, data, user).is_ok());
        assert_eq!(a.methods(), ["system.info"]);
        for wrong in [
            json!({"dataDir":r"C:\kk-test-b\data","userConfigDir":user}),
            json!({"dataDir":data,"userConfigDir":r"C:\kk-test-b\userdata"}),
            json!({"dataDir":data,"userConfigDir":r"C:\other-profile"}),
        ] {
            let mut b = Pipe::default();
            b.reply(2, wrong);
            let err = verify_roots(&mut b, data, user).unwrap_err();
            assert!(err.is::<OtherInstallation>());
            assert_eq!(b.methods(), ["system.info"]);
        }
    }

    #[test]
    fn installation_handshake_checks_previous_release_store_on_the_same_stream() {
        let data = Path::new(r"C:\kk-test-a\data");
        let user = Path::new(r"C:\kk-test-a\userdata");
        for (actual, ok) in [
            (r"C:\kk-test-a\userdata\data", true),
            (r"C:\different\data", false),
            ("", false),
        ] {
            let mut pipe = Pipe::default();
            pipe.reply(2, json!({"dataDir":data}));
            pipe.reply(3, json!({"path":actual}));
            assert_eq!(verify_roots(&mut pipe, data, user).is_ok(), ok);
            assert_eq!(pipe.methods(), ["system.info", "data.locate"]);
        }
        let mut stale = Pipe::default();
        stale.reply(1, json!({"dataDir":data,"userConfigDir":user}));
        assert!(verify_roots(&mut stale, data, user).is_err());
    }
}
