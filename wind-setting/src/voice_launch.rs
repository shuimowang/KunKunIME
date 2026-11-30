//! Execute the saved command's desktop launches in the settings session that
//! requested the test. A test field need not have an active TSF client.
use std::ffi::OsString;
use std::fs::File;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;

use serde::Deserialize;
use wind_ipc::ShellExecRequest;
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        Pipes::GetNamedPipeServerProcessId,
        Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    UI::{
        Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::{SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL},
    },
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// Only act on replies from this installation's input service, on the same
/// connected pipe that will carry the request and response.
pub(crate) fn verify_service(pipe: &File) -> Result<(), String> {
    let error = |e: windows::core::Error| format!("无法核对语音输入服务：{e}");
    let mut pid = 0;
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    unsafe {
        GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid).map_err(error)?;
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(error)?;
        let _owner = OwnedHandle::from_raw_handle(handle.0);
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
        .map_err(error)?;
    }
    let server = PathBuf::from(OsString::from_wide(&buffer[..size as usize]));
    let local = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| e.to_string())?;
    if server.canonicalize().map_err(|e| e.to_string())? != local {
        return Err("语音输入服务与设置来自不同的安装目录。".to_owned());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceReply {
    started: bool,
    shell_exec: Vec<ShellExecRequest>,
}

fn execute(request: &ShellExecRequest) -> Result<(), String> {
    if request.target.is_empty()
        || [
            &request.target,
            &request.params,
            &request.cwd,
            &request.verb,
        ]
        .iter()
        .any(|s| s.contains('\0'))
    {
        return Err("语音命令的程序路径或参数无效。".to_owned());
    }
    let [file, args, dir, verb] = [
        &request.target,
        &request.params,
        &request.cwd,
        &request.verb,
    ]
    .map(|s| HSTRING::from(s.as_str()));
    let optional = |s: &HSTRING| {
        if s.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(s.as_ptr())
        }
    };
    let show = match request.show.as_str() {
        "" | "normal" => SW_SHOWNORMAL,
        "min" => SW_SHOWMINNOACTIVE,
        "max" => SW_SHOWMAXIMIZED,
        "hidden" => SW_HIDE,
        other => return Err(format!("语音命令的窗口显示方式无效：{other}")),
    };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: optional(&verb),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: optional(&args),
        lpDirectory: optional(&dir),
        nShow: show.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("未能启动 {}：{e}", request.target))
}

pub(crate) fn complete(value: serde_json::Value) -> Result<(), String> {
    let result: VoiceReply =
        serde_json::from_value(value).map_err(|e| format!("无法读取语音试说结果：{e}"))?;
    if !result.started {
        return Err("输入服务未能启动语音命令。".into());
    }
    if result.shell_exec.is_empty() {
        return Ok(());
    }
    // This function runs on a NetTasks worker, never on the UI thread.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
        .ok()
        .map_err(|e| format!("未能初始化语音程序启动器：{e}"))?;
    let outcome = result.shell_exec.iter().try_for_each(execute);
    unsafe { CoUninitialize() };
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reply_without_desktop_launch_results_cannot_report_success() {
        assert!(complete(json!({"started":true})).is_err());
        assert!(complete(json!({"started":false,"shellExec":[]})).is_err());
        assert!(complete(json!({"started":true,"shellExec":[]})).is_ok());
    }
}
