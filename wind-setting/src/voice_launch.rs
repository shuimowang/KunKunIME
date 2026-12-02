//! Run the saved dictation command for a settings test, without requiring a TSF client.
use std::ffi::OsString;
use std::fs::File;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;

use serde::Deserialize;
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

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Correction {
    pub start: usize,
    pub end: usize,
    pub alternatives: Vec<String>,
}

#[derive(Clone, Default)]
pub(crate) struct PracticeResult {
    pub original: String,
    pub corrections: Vec<Correction>,
    pub warning: Option<String>,
}

pub(crate) fn complete(
    value: serde_json::Value,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<PracticeResult, String> {
    let expression = value
        .get("command")
        .and_then(|v| v.as_str())
        .filter(|_| value.get("started").and_then(|v| v.as_bool()) == Some(true))
        .ok_or_else(|| "输入服务未返回已保存的语音命令。".to_string())?;
    let command =
        wind_cmdbar::voice_capture::VoiceCommand::parse(expression).map_err(|e| e.to_string())?;
    let original = command
        .capture(|| cancelled.load(std::sync::atomic::Ordering::Relaxed))
        .map_err(|e| e.to_string())?;
    if original.is_empty() {
        return Ok(PracticeResult::default());
    }
    let response = crate::rpc::call_core("voice.suggest", &serde_json::json!({ "text": original }));
    let suggestions = response.and_then(|value| {
        let suggestions = value.get("corrections").ok_or("缺少校对结果")?;
        let items: Vec<Correction> =
            serde_json::from_value(suggestions.clone()).map_err(|e| e.to_string())?;
        let mut end = 0;
        for item in &items {
            if item.start < end
                || item.start >= item.end
                || original.get(item.start..item.end).is_none()
                || item.alternatives.is_empty()
                || item.alternatives.iter().any(String::is_empty)
            {
                return Err("校对结果与原文不符".to_string());
            }
            end = item.end;
        }
        Ok(items)
    });
    Ok(match suggestions {
        Ok(corrections) => PracticeResult {
            original,
            corrections,
            warning: None,
        },
        Err(error) => PracticeResult {
            original,
            corrections: vec![],
            warning: Some(error),
        },
    })
}
