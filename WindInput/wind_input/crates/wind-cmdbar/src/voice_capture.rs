//! The voice provider returns one final transcript through stdout.
use crate::{Expr, Phrase, ast::StringPart};
use anyhow::{Result, anyhow, bail, ensure};
use std::path::{Path, PathBuf};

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

        const LIMIT: usize = 65536 + 16; // allow room for the provider's status header
        if self.quicker_action() {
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
                    ensure!(
                        bytes.len() + available as usize <= LIMIT,
                        "语音识别返回的文本超过 64 KiB。"
                    );
                    let mut chunk = [0u8; 8192];
                    let len = chunk.len().min(available as usize);
                    let n = pipe.read(&mut chunk[..len])?;
                    bytes.extend_from_slice(&chunk[..n]);
                    continue;
                }
                if let Some(status) = exit {
                    ensure!(status.success(), "语音识别程序退出异常（{status}）。");
                    return decode(&bytes, self.quicker_action());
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
    let s = std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
        .map_err(|_| anyhow!("语音识别命令需要以 UTF-8 返回文本。"))?;
    ensure!(!s.contains('\0'), "语音识别返回了无效文本。");
    // A console program typically terminates its result with WriteLine.
    let s = if quicker_action {
        s.strip_prefix("KKVOICE/1\r\n")
            .or_else(|| s.strip_prefix("KKVOICE/1\n"))
            .ok_or_else(|| anyhow!("Quicker 动作没有返回听写结果，请检查动作版本和运行状态。"))?
    } else {
        s.strip_suffix("\r\n")
            .or_else(|| s.strip_suffix('\n'))
            .unwrap_or(s)
    };
    ensure!(s.len() <= 65536, "语音识别返回的文本超过 64 KiB。");
    Ok(if s.trim().is_empty() {
        String::new()
    } else {
        s.to_owned()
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
        assert_eq!(decode(b"KKVOICE/1\nOK", true).unwrap(), "OK");
        assert_eq!(decode(b"KKVOICE/1\r\n", true).unwrap(), "");
        assert!(decode(b"OK", true).is_err());
    }
}
