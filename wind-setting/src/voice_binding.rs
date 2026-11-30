//! The voice page edits the same global key actions as the custom key editor.
use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use crate::{config::Config, dialogs::key_binding, state::AppState};
use wind_config::hotkey::{
    Compiler, KeyActionRoute, compile_modifier_key_up_hash, parse_hotkey, route_of_key_action,
};

const MAP: &str = "keys.key_actions";
const ACTION: &str = "runaction:97a34a52-d2fd-4505-ab9b-0961e7718c53";

/// Recognize only a literal call with the action's exact voice argument. Other
/// Quicker actions, or expressions that do additional work, remain user-owned.
pub(crate) fn is_voice_command(value: &str) -> bool {
    let wind_config::config::BoundAction::Command(expression) =
        wind_config::config::BoundAction::parse(value)
    else {
        return false;
    };
    let Some(args) = expression
        .strip_prefix("proc.run")
        .and_then(|s| s.trim_start().strip_prefix('('))
        .and_then(|s| s.strip_suffix(')'))
    else {
        return false;
    };
    let Ok([program, arg]) = serde_json::from_str::<[String; 2]>(&format!("[{args}]")) else {
        return false;
    };
    program
        .rsplit(['/', '\\'])
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case("QuickerStarter.exe"))
        && matches!(arg.strip_prefix(ACTION), Some("?voice" | " voice"))
}

pub(crate) fn keys(state: &AppState) -> Vec<String> {
    state
        .schema_mgr
        .key_actions
        .borrow()
        .iter()
        .filter(|(_, v)| is_voice_command(v))
        .map(|(k, _)| k.clone())
        .collect()
}

pub(crate) fn revision(state: &AppState) -> u64 {
    let mut hash = DefaultHasher::new();
    state.schema_mgr.key_actions_loaded.get().hash(&mut hash);
    state.schema_mgr.key_actions.borrow().hash(&mut hash);
    hash.finish()
}

fn starter_path() -> Option<PathBuf> {
    use winreg::{RegKey, enums::HKEY_CLASSES_ROOT};
    // Quicker registers its actual installation path, including custom installs.
    let registered: Option<String> = RegKey::predef(HKEY_CLASSES_ROOT)
        .open_subkey(r"quicker\shell\open\command")
        .ok()
        .and_then(|k| k.get_value("").ok());
    let path = registered.as_deref().and_then(|cmd| {
        let exe = cmd.trim_start().strip_prefix('"')?.split_once('"')?.0;
        Some(PathBuf::from(exe))
    });
    path.into_iter()
        .chain(
            ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(|dir| PathBuf::from(dir).join("Quicker/QuickerStarter.exe")),
        )
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("QuickerStarter.exe"))
                && p.is_file()
        })
}

fn command() -> Result<String, String> {
    let path = starter_path().ok_or("未找到 Quicker 启动程序，请先安装 Quicker。")?;
    let path = path
        .to_str()
        .ok_or("Quicker 安装路径含有无法表示的字符。")?
        .replace('\\', "/");
    Ok(format!(
        r#"command:proc.run({}, "{ACTION}?voice")"#,
        serde_json::Value::String(path)
    ))
}

fn check_key(cfg: &Config, actions: &BTreeMap<String, String>, key: &str) -> Result<(), String> {
    let hash = parse_hotkey(key).ok_or("请输入有效的快捷键，例如 Ctrl+Shift+Y。")?;
    let route = route_of_key_action(key);
    if !matches!(
        route,
        Some(KeyActionRoute::ModifierKeyUp | KeyActionRoute::Hotkey)
    ) {
        return Err("请选择单独的 Ctrl、Shift 或一个组合快捷键。".into());
    }
    if let Some((key_binding::SystemKeyRisk::Unreachable, msg)) =
        key_binding::system_reserved_combo_notice(key)
    {
        return Err(msg);
    }
    let occupied = |owner: &str| {
        Err(format!(
            "{} 已用于{owner}，请选择其他按键。",
            key_binding::key_display(key)
        ))
    };
    // Keep even unknown user-defined verbs. Reassigning a previously unrecognized
    // command would destroy it; aliases such as rcontrol mean the same physical key.
    if actions.iter().any(|(name, verb)| {
        parse_hotkey(name) == Some(hash) && !is_voice_command(verb) && verb != "none"
    }) {
        return occupied("其他自定义按键");
    }
    use crate::key_conflict::{
        HOTKEY_FIELDS, MODE_HOTKEY_FIELDS, QUICK_SELECT_FIELD, expand_hotkey,
    };
    for &(path, label) in HOTKEY_FIELDS
        .iter()
        .chain(MODE_HOTKEY_FIELDS)
        .chain([&QUICK_SELECT_FIELD])
    {
        if expand_hotkey(cfg.get_str(path).unwrap_or(""))
            .iter()
            .any(|k| parse_hotkey(k) == Some(hash))
        {
            return occupied(label);
        }
    }
    if cfg.get_bool("keys.ctrl_space_toggle") == Some(true)
        && parse_hotkey("ctrl+space") == Some(hash)
    {
        return occupied("中英文切换");
    }
    // The engine expands session key groups and resolves modifier taps and
    // comment switches. Use that actual key table so both editors see the same keys.
    let mut parsed = wind_config::Config::default();
    if let Some(keys) = cfg.get_path("keys") {
        parsed.keys = serde_json::from_value(keys.clone())
            .map_err(|_| "当前按键设置无法读取，请重新加载设置后再试。")?;
    }
    if let Some(comment) = cfg.get_path("ui.comment") {
        parsed.ui.comment = serde_json::from_value(comment.clone())
            .map_err(|_| "当前注释设置无法读取，请重新加载设置后再试。")?;
    }
    parsed
        .keys
        .key_actions
        .retain(|_, verb| !is_voice_command(verb));
    let compiled = Compiler::new(parsed).compile();
    let conflict = match route {
        Some(KeyActionRoute::ModifierKeyUp) => compiled
            .key_up
            .iter()
            .find(|e| Some(e.match_hash) == compile_modifier_key_up_hash(hash & 0xffff))
            .map(|e| e.action.as_str()),
        _ => compiled.match_key_down(hash),
    };
    match conflict {
        Some("toggle_mode") => occupied("中英文切换"),
        Some("comment_switch") => occupied("注释切换"),
        Some(_) => occupied("现有按键功能"),
        None => Ok(()),
    }
}

pub(crate) fn set_key(state: &AppState, key: Option<&str>) -> Result<(), String> {
    if !state.schema_mgr.key_actions_loaded.get() {
        return Err("按键设置尚未载入，请稍后再试。".into());
    }
    let mut cfg = state.draft_config();
    let mut actions = state.schema_mgr.key_actions.borrow_mut();
    let replacement = match key {
        Some(key) => {
            check_key(&cfg, &actions, key)?;
            let prior = actions.values().find(|v| is_voice_command(v)).cloned();
            Some((
                key.to_owned(),
                match prior {
                    Some(v) => v,
                    None => command()?,
                },
            ))
        }
        None => None,
    };
    actions.retain(|_, v| !is_voice_command(v));
    if let Some((k, v)) = replacement {
        actions.insert(k, v);
    }
    cfg.set_path(MAP, serde_json::json!(&*actions));
    drop(actions);
    if let Some(load) = state.fields.loaders.borrow().get(MAP) {
        load(&cfg);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const VOICE: &str = r#"command:proc.run("C:/Program Files/Quicker/QuickerStarter.exe", "runaction:97a34a52-d2fd-4505-ab9b-0961e7718c53?voice")"#;

    #[test]
    fn recognizes_the_installed_voice_action_without_claiming_other_commands() {
        assert!(is_voice_command(VOICE));
        assert!(is_voice_command(&format!(
            "   {}   ",
            VOICE.replace("command:proc.run(", "COMMAND:  proc.run (")
        )));
        assert!(is_voice_command(
            &VOICE.replace("C:/Program Files/Quicker/", r"D:\\软件\\Quicker\\")
        ));
        for other in [
            VOICE.replace("?voice", "?voices"),
            VOICE.replace("?voice", ""),
            VOICE.replace("QuickerStarter.exe", "another.exe"),
            VOICE.replace("97a34a52", "00000000"),
            format!("{VOICE}, proc.run(\"other.exe\")"),
        ] {
            assert!(!is_voice_command(&other), "{other}");
        }
    }

    #[test]
    fn changing_and_disabling_voice_leave_the_other_key_actions_intact() {
        let _guard = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mut state = AppState::empty();
        state.current_config = Config::from_value(
            json!({"keys":{"select_key_groups":[],"toggle_mode_keys":["lshift","rshift"]}}),
        );
        state.schema_mgr.key_actions_loaded.set(true);
        let other = "command:proc.run(\"notepad.exe\")";
        let installed = VOICE.replace("C:/Program Files/Quicker", "D:/我的软件/Quicker 安装");
        *state.schema_mgr.key_actions.borrow_mut() = BTreeMap::from([
            ("RCtrl".into(), installed.clone()),
            ("f5".into(), other.into()),
        ]);
        assert_eq!(keys(&state), ["RCtrl"]);
        assert!(set_key(&state, Some("f5")).is_err());
        assert!(set_key(&state, Some("rshift")).is_err());
        assert_eq!(keys(&state), ["RCtrl"]);
        set_key(&state, Some("ctrl+shift+y")).unwrap();
        assert_eq!(keys(&state), ["ctrl+shift+y"]);
        assert_eq!(
            state
                .draft_config()
                .get_str("keys.key_actions.ctrl+shift+y"),
            Some(installed.as_str())
        );
        set_key(&state, None).unwrap();
        assert!(keys(&state).is_empty());
        assert_eq!(
            *state.schema_mgr.key_actions.borrow(),
            BTreeMap::from([("f5".into(), other.into())])
        );
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    #[test]
    fn checks_actual_modifier_candidate_groups_and_aliases_before_rebinding() {
        let mut cfg = Config::from_value(json!({"keys":{
            "toggle_mode_keys": [], "select_key_groups":["lrctrl"], "open_settings":"ctrl+shift+i"
        }}));
        assert!(check_key(&cfg, &BTreeMap::new(), "rctrl").is_err());
        assert!(check_key(&cfg, &BTreeMap::new(), "shift+ctrl+i").is_err());
        cfg.set_path("keys.select_key_groups", json!([]));
        assert!(check_key(&cfg, &BTreeMap::new(), "rctrl").is_ok());
        let actions = BTreeMap::from([("rcontrol".into(), "unknown:keep".into())]);
        assert!(check_key(&cfg, &actions, "rctrl").is_err());
    }
}
