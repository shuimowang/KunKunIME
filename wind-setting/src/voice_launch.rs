//! Run the saved dictation command for a settings test, without requiring a TSF client.
use serde::Deserialize;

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
        let warning = value
            .get("warning")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        Ok((items, warning))
    });
    Ok(match suggestions {
        Ok((corrections, warning)) => PracticeResult {
            original,
            corrections,
            warning,
        },
        Err(error) => PracticeResult {
            original,
            corrections: vec![],
            warning: Some(format!("校对暂不可用：{error}")),
        },
    })
}
