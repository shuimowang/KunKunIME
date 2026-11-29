//! Create a literal text shortcut in the user's global phrase list.
use super::Backend;
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use wind_store::phrases::{MAX_LITERAL_CODE, MAX_LITERAL_TEXT, validate_literal_phrase};

pub(super) const CREATE: &str = "phrase_create";

pub(super) fn create_tool() -> Value {
    json!({
        "name": CREATE,
        "description": "创建全局用户文字短语，输入自选触发码即可选用整段文字。同码可有多条内容，已有同款个人或系统项保持原样。created 表示本次是否新增。",
        "inputSchema": {"type":"object","required":["code","text"],"additionalProperties":false,
            "properties":{
                "code":{"type":"string","minLength":1,"maxLength":MAX_LITERAL_CODE,"pattern":"^[a-z]+$",
                    "description":"用小写英文字母组成的触发码，例如 fj（附件的拼音首字母）。"},
                "text":{"type":"string","minLength":1,"maxLength":MAX_LITERAL_TEXT,
                    "description":"实际要输入的文字，可含换行。日期变量、花括号和命令示例也会按字面输入。"}
            }
        },
        "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

pub(super) fn create(args: &Map<String, Value>, rpc: &mut Backend<'_>) -> Result<Value> {
    let code = args
        .get("code")
        .and_then(Value::as_str)
        .context("请提供字符串 code")?;
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .context("请提供字符串 text")?;
    ensure!(
        args.len() == 2,
        "phrase_create 只接受 code 和 text 两个参数"
    );
    validate_literal_phrase(code, text)?;
    rpc("phrase.createUser", json!({"code":code, "text":text}))
}
