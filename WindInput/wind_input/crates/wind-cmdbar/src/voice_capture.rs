//! The voice provider returns one final transcript through stdout.
use crate::{Expr, Phrase, ast::StringPart};
use anyhow::{Result, anyhow, bail, ensure};
use std::path::{Path, PathBuf};

/// Budget the 64 KiB frame for the bound editor action, not just the inner
/// commit. The coordinator checks this limit against the actual wire encoder.
pub const MAX_COMMIT_BYTES: usize = 64 * 1024;
const EDITOR_ENVELOPE_BYTES: usize = 8 + 4 + "editor.action".len() + 4 + 4;
pub const MAX_TEXT_BYTES: usize = MAX_COMMIT_BYTES - EDITOR_ENVELOPE_BYTES - 8 - 12;
pub const TEXT_TOO_LONG: &str = "听写文本过长，请分段听写。校对后每段最多 65,483 个 UTF-8 字节。";
#[cfg(any(windows, test))]
const QUICKER_PREFIX: &[u8] = b"KKVOICE/2:";
#[cfg(any(windows, test))]
const UTF8_BOM: &[u8] = &[0xef, 0xbb, 0xbf];

#[cfg(any(windows, test))]
fn max_stdout_bytes(quicker: bool) -> usize {
    let payload = if quicker {
        QUICKER_PREFIX.len() + MAX_TEXT_BYTES.div_ceil(3) * 4
    } else {
        MAX_TEXT_BYTES
    };
    payload + UTF8_BOM.len() + 2 // optional stdout BOM and terminal CRLF
}

#[derive(Debug, PartialEq)]
pub struct VoiceCommand {
    program: PathBuf,
    args: Vec<String>,
    cwd: Option<PathBuf>,
}

fn literal(expr: &Expr) -> Result<String> {
    let Expr::StringLit(parts) = expr else {
        bail!("语音命令的程序和参数必须是引号内的文字。")
    };
    let mut text = String::new();
    for part in parts {
        let StringPart::Text(s) = part else {
            bail!("语音命令的参数不支持插值。")
        };
        text.push_str(s);
    }
    ensure!(!text.contains('\0'), "语音命令含有无效字符。");
    Ok(text)
}

impl VoiceCommand {
    pub fn program(&self) -> &Path {
        &self.program
    }

    fn quicker_action(&self) -> bool {
        self.program
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("QuickerStarter.exe"))
            && self.args.iter().any(|arg| {
                arg.eq_ignore_ascii_case("runaction:97a34a52-d2fd-4505-ab9b-0961e7718c53?voice")
            })
    }

    pub fn parse(expression: &str) -> Result<Self> {
        let Phrase::Command(phrase) = crate::parse(&crate::command_source(expression.trim()))?
        else {
            bail!("请填写单个返回文字的 EXE 命令。")
        };
        let [Expr::Call { name, args, named }] = phrase.actions.as_slice() else {
            bail!("语音识别只执行一个 proc.run 命令。")
        };
        ensure!(
            name == "proc.run" && !args.is_empty(),
            "请使用 proc.run 指定语音识别程序。"
        );
        let program = PathBuf::from(literal(&args[0])?);
        ensure!(
            program
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe")),
            "语音识别程序须为 EXE。"
        );
        let args = args[1..].iter().map(literal).collect::<Result<Vec<_>>>()?;
        let mut cwd = None;
        for (key, value) in named {
            let value = literal(value)?;
            match key.as_str() {
                "cwd" => cwd = Some(PathBuf::from(value)),
                "verb" if value.is_empty() || value == "open" => {}
                "show" if value.is_empty() || value == "hidden" => {}
                _ => bail!("语音命令不支持参数 {key}。"),
            }
        }
        Ok(Self { program, args, cwd })
    }

    #[cfg(windows)]
    pub fn capture(&self, cancelled: impl Fn() -> bool) -> Result<String> {
        use std::io::Read;
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        use windows::Win32::{
            Foundation::{ERROR_BROKEN_PIPE, HANDLE},
            System::Pipes::PeekNamedPipe,
        };

        let quicker = self.quicker_action();
        let limit = max_stdout_bytes(quicker);
        if quicker {
            ensure!(
                self.args.iter().any(|a| a
                    .strip_prefix("-c")
                    .is_some_and(|s| s.parse::<u16>().is_ok_and(|n| n > 0))),
                "请在语音设置中点「使用 Quicker 动作」，或在启动命令中加入 -c120 以返回结果。"
            );
        }
        ensure!(!cancelled(), "已取消语音输入。");
        let mut command = Command::new(&self.program);
        if let Some(cwd) = self
            .cwd
            .as_deref()
            .or_else(|| self.program.parent().filter(|p| p.is_absolute()))
        {
            command.current_dir(cwd);
        }
        let mut child = command
            .args(&self.args)
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| anyhow!("无法启动语音识别程序：{e}"))?;
        let mut pipe = child.stdout.take().expect("piped stdout");
        let handle = HANDLE(pipe.as_raw_handle());
        let mut bytes = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(135);
        let result = (|| -> Result<String> {
            loop {
                ensure!(!cancelled(), "已取消语音输入。");
                ensure!(Instant::now() < deadline, "等待语音识别结果超时。");
                // Observe exit before the pipe so that the final write cannot fall between a
                // zero-byte observation and a successful exit. Do not wait for inherited writers.
                let exit = child.try_wait()?;
                let mut available = 0;
                if let Err(e) =
                    unsafe { PeekNamedPipe(handle, None, 0, None, Some(&mut available), None) }
                {
                    if e.code() != ERROR_BROKEN_PIPE.to_hresult() {
                        return Err(e.into());
                    }
                }
                if available > 0 {
                    ensure!(available as usize <= limit - bytes.len(), "{TEXT_TOO_LONG}");
                    let mut chunk = [0u8; 8192];
                    let len = chunk.len().min(available as usize);
                    let n = pipe.read(&mut chunk[..len])?;
                    bytes.extend_from_slice(&chunk[..n]);
                    continue;
                }
                if let Some(status) = exit {
                    ensure!(status.success(), "语音识别程序退出异常（{status}）。");
                    return decode(&bytes, quicker);
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

#[cfg(any(windows, test))]
fn decode(bytes: &[u8], quicker_action: bool) -> Result<String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let bytes = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let record = bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(bytes);
    let text = if quicker_action {
        // Encode in the action, before the launcher's console can lose Unicode characters.
        if record
            .get(..6)
            .is_some_and(|tag| tag.eq_ignore_ascii_case(b"error:"))
        {
            bail!("Quicker 未完成听写，可能是动作运行失败或等待超时。请在 Quicker 中检查后重试。");
        }
        let payload = record.strip_prefix(QUICKER_PREFIX).ok_or_else(|| {
            anyhow!("Quicker 未返回配套动作的听写结果，请检查 Quicker 的运行状态和「困困输入法」动作版本。")
        })?;
        let decoded = STANDARD
            .decode(payload)
            .map_err(|_| anyhow!("Quicker 返回的听写数据不完整，请重试。"))?;
        String::from_utf8(decoded)
            .map_err(|_| anyhow!("Quicker 动作返回了无效听写文本，请更新配套动作。"))?
    } else {
        std::str::from_utf8(record)
            .map_err(|_| anyhow!("自定义语音命令需要以 UTF-8 返回文本。"))?
            .to_owned()
    };
    ensure!(text.len() <= MAX_TEXT_BYTES, "{TEXT_TOO_LONG}");
    ensure!(!text.contains('\0'), "语音识别返回了无效文本。");
    Ok(if text.trim().is_empty() {
        String::new()
    } else {
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_capture_only_runs_the_saved_executable_and_arguments() {
        let cmd = VoiceCommand::parse(r#"proc.run("D:/My Tools/voice.exe", "-c120", "two words")"#)
            .unwrap();
        assert_eq!(cmd.args, ["-c120", "two words"]);
        assert!(VoiceCommand::parse(r#"proc.run("voice.exe"), type("late write")"#).is_err());
        assert!(VoiceCommand::parse(r#"proc.run("voice.exe", verb="runas")"#).is_err());
    }
    #[test]
    fn voice_capture_keeps_paragraphs_and_accepts_empty_cancellation() {
        assert_eq!(
            decode("\u{feff}沈燕\n  第二行\r\n".as_bytes(), false).unwrap(),
            "沈燕\n  第二行"
        );
        assert_eq!(decode(b"\r\n", false).unwrap(), "");
        assert!(decode(b"bad\xff", false).is_err());
        assert_eq!(decode(b"KKVOICE/2:T0s=", true).unwrap(), "OK");
        assert_eq!(decode(b"KKVOICE/2:", true).unwrap(), "");
        assert!(decode(b"OK", true).is_err());
    }

    #[test]
    fn voice_capture_quicker_transports_unicode_independently_of_the_console() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        // Identical bytes captured from QuickerStarter under CP936 and CP65001.
        assert_eq!(
            decode(b"KKVOICE/2:5rKI56Ca8KCut/CfkqwgQUJD77yM56ys5LqM6KGM", true).unwrap(),
            "沈砚𠮷💬 ABC，第二行"
        );
        let text = "沈砚与𠮷🙂\r\n第二行\n";
        let record = format!("KKVOICE/2:{}\r\n", STANDARD.encode(text));
        assert!(record.is_ascii());
        assert_eq!(decode(record.as_bytes(), true).unwrap(), text);
        assert!(decode(b"KKVOICE/2:////", true).is_err());
        assert!(decode(b"KKVOICE/2:bad!", true).is_err());
        assert!(decode(b"KKVOICE/2:AA==", true).is_err());
        // An unframed error in the system code page must not be treated as speech.
        assert!(
            decode(b"\xb4\xed\xce\xf3", true)
                .unwrap_err()
                .to_string()
                .contains("Quicker")
        );
        assert_eq!(decode(b"KKVOICE/2:T0s=", false).unwrap(), "KKVOICE/2:T0s=");
    }

    #[test]
    fn voice_capture_quicker_timeout_is_not_an_encoding_error() {
        for error in [
            b"Error:\xb3\xac\xca\xb1\xce\xb4\xca\xd5\xb5\xbd\xcf\xec\xd3\xa6\r\n".as_slice(),
            "Error:超时未收到响应\r\n".as_bytes(),
        ] {
            assert!(
                decode(error, true)
                    .unwrap_err()
                    .to_string()
                    .contains("超时")
            );
        }
    }

    #[test]
    fn voice_capture_bounds_apply_to_the_decoded_transcript() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        assert_eq!(MAX_TEXT_BYTES, 65_483);
        for n in [MAX_TEXT_BYTES, MAX_TEXT_BYTES + 1] {
            let raw = "x".repeat(n);
            assert_eq!(decode(raw.as_bytes(), false).is_ok(), n == MAX_TEXT_BYTES);
            let payload = STANDARD.encode("x".repeat(n));
            let record = [UTF8_BOM, QUICKER_PREFIX, payload.as_bytes(), b"\r\n"].concat();
            if n == MAX_TEXT_BYTES {
                assert_eq!(record.len(), max_stdout_bytes(true));
            }
            assert_eq!(decode(&record, true).is_ok(), n == MAX_TEXT_BYTES);
        }
    }
}
