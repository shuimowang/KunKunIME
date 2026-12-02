//! Voice shortcuts stay ordinary command bindings in the global key editor.
//! The saved expression is independent of the active key and the recognition provider.
use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

use crate::{config::Config, dialogs::key_binding, state::AppState};
use wind_config::config::VoiceInputConfig;
use wind_config::hotkey::{
    Compiler, KeyActionRoute, VOICE_CTRL_WIN, compile_modifier_key_up_hash, is_voice_ctrl_win,
    parse_hotkey, route_of_key_action,
};

const MAP: &str = "keys.key_actions";
const VOICE: &str = "keys.voice_input";

fn metadata(cfg: &Config) -> VoiceInputConfig {
    cfg.get_path(VOICE)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

pub(crate) fn register(state: &AppState) {
    let value = windui::prelude::signal(metadata(&state.current_config));
    state.fields.writers.borrow_mut().push(Box::new(move |cfg| {
        // Keep an untouched profile sparse; opening the page must never adopt a shortcut.
        let saved = value.get();
        if saved.command.is_some() {
            cfg.set_path(VOICE, serde_json::json!(saved));
        }
    }));
    state.fields.getters.borrow_mut().insert(
        VOICE.into(),
        Box::new(move || serde_json::json!(value.get())),
    );
    state
        .fields
        .loaders
        .borrow_mut()
        .insert(VOICE.into(), Box::new(move |cfg| value.set(metadata(cfg))));
}

fn saved(state: &AppState) -> VoiceInputConfig {
    state
        .fields
        .getters
        .borrow()
        .get(VOICE)
        .and_then(|get| serde_json::from_value(get()).ok())
        .unwrap_or_else(|| metadata(&state.current_config))
}

pub(crate) fn command(state: &AppState) -> String {
    saved(state)
        .expression(&state.schema_mgr.key_actions.borrow())
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn keys(state: &AppState) -> Vec<String> {
    let saved = saved(state);
    state
        .schema_mgr
        .key_actions
        .borrow()
        .iter()
        .filter(|(k, v)| saved.owns(k, v))
        .map(|(k, _)| k.clone())
        .collect()
}

pub(crate) fn revision(state: &AppState) -> u64 {
    let mut hash = DefaultHasher::new();
    state.schema_mgr.key_actions_loaded.get().hash(&mut hash);
    state.schema_mgr.key_actions.borrow().hash(&mut hash);
    let metadata = saved(state);
    metadata.command.hash(&mut hash);
    metadata.bindings.hash(&mut hash);
    hash.finish()
}

/// A pasted Windows executable command line is normalized to the exact expression
/// used by both the shortcut and the test field. Let Windows split quoted arguments.
fn executable_expression(text: &str) -> Option<String> {
    use windows::{
        Win32::{
            Foundation::{HLOCAL, LocalFree},
            UI::Shell::CommandLineToArgvW,
        },
        core::HSTRING,
    };
    let first = if let Some(rest) = text.strip_prefix('"') {
        rest.split_once('"')?.0
    } else {
        text.split_ascii_whitespace().next()?
    };
    if !first.to_ascii_lowercase().ends_with(".exe") || text.contains('\0') {
        return None;
    }
    let mut argc = 0;
    unsafe {
        let args = CommandLineToArgvW(&HSTRING::from(text), &mut argc);
        if args.is_null() || argc < 1 {
            return None;
        }
        let words = std::slice::from_raw_parts(args, argc as usize)
            .iter()
            .map(|s| {
                let literal = s.to_string().ok()?;
                let quoted = serde_json::to_string(&literal).ok()?;
                Some(
                    quoted
                        .replace('{', "\\{")
                        .replace('}', "\\}")
                        .replace('$', "\\$"),
                )
            })
            .collect::<Option<Vec<_>>>();
        let _ = LocalFree(Some(HLOCAL(args.cast())));
        words.map(|a| format!("proc.run({})", a.join(", ")))
    }
}

fn normalize_expression(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    let expr = VoiceInputConfig::bound_expression(trimmed).unwrap_or(trimmed);
    let command = executable_expression(expr).unwrap_or_else(|| expr.to_owned());
    if command.is_empty() {
        return Ok(command);
    }
    if command.contains('\0') {
        return Err("运行命令中不能含有空字符。".into());
    }
    wind_cmdbar::voice_capture::VoiceCommand::parse(&command)
        .map_err(|e| format!("命令格式有误：{e}"))?;
    Ok(command)
}

pub(crate) fn quicker_command(current: &str) -> String {
    let existing = normalize_expression(current)
        .ok()
        .and_then(|expr| wind_cmdbar::voice_capture::VoiceCommand::parse(&expr).ok())
        .map(|command| command.program().to_owned())
        .filter(|path| {
            path.is_absolute()
                && path
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("QuickerStarter.exe"))
        });
    let program = existing.unwrap_or_else(|| {
        std::path::PathBuf::from(
            std::env::var_os("ProgramW6432")
                .or_else(|| std::env::var_os("ProgramFiles"))
                .unwrap_or_else(|| r"C:\Program Files".into()),
        )
        .join(r"Quicker\QuickerStarter.exe")
    });
    format!(
        r#""{}" -c120 "runaction:97a34a52-d2fd-4505-ab9b-0961e7718c53?voice""#,
        program.display()
    )
}

fn check_key(cfg: &Config, actions: &BTreeMap<String, String>, key: &str) -> Result<(), String> {
    let parsed = parse_hotkey(key);
    let uses_win = match parsed {
        Some(hash) => {
            hash >> 16 & wind_ipc::protocol::MOD_WIN != 0 || matches!(hash & 0xffff, 0x5b | 0x5c)
        }
        // With only generic modifiers (Ctrl+Win), the engine has no main key to parse.
        None => key.split('+').any(|part| {
            let part = part.trim();
            part.eq_ignore_ascii_case("win") || part.eq_ignore_ascii_case("super")
        }),
    };
    if uses_win && !is_voice_ctrl_win(key) {
        return Err("语音输入可选「左 Ctrl + Win」。其他 Win 组合可能由 Windows 使用，请换一个快捷键。".into());
    }
    const MISSING_KEY: &str =
        "组合键需要一个普通键，例如 Ctrl+Shift+Y。也可以选择「轻点右 Ctrl」。";
    let hash = parsed.ok_or(MISSING_KEY)?;
    let occupied = |owner: &str| {
        Err(format!(
            "{} 已用于{owner}，请选择其他按键。",
            key_binding::key_display(key)
        ))
    };
    // Catch a pre-existing binding even when it uses a different spelling.
    if actions
        .iter()
        .any(|(name, verb)| parse_hotkey(name) == Some(hash) && verb != "none")
    {
        return occupied("其他自定义按键");
    }
    if is_voice_ctrl_win(key) {
        // The service recognizes the chord on release. Keep the TSF client's
        // independent left-Ctrl tap free, even when the shell consumes Win.
        return check_key(cfg, actions, "lctrl");
    }
    // A modifier tap is dispatched on release. Putting a modifier in the main-key
    // slot of a key-down chord would instead consume the start of other shortcuts.
    if hash >> 16 != 0 && matches!(hash & 0xffff, 0x10..=0x12 | 0xa0..=0xa5) {
        return Err(MISSING_KEY.into());
    }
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
    parsed.keys.key_actions = actions.clone();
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

fn write(
    state: &AppState,
    cfg: &mut Config,
    settings: VoiceInputConfig,
    actions: BTreeMap<String, String>,
) {
    cfg.set_path(VOICE, serde_json::json!(settings));
    cfg.set_path(MAP, serde_json::json!(&actions));
    *state.schema_mgr.key_actions.borrow_mut() = actions;
    let loaders = state.fields.loaders.borrow();
    for key in [VOICE, MAP] {
        if let Some(load) = loaders.get(key) {
            load(cfg);
        }
    }
}

pub(crate) fn set_key(state: &AppState, key: Option<&str>) -> Result<(), String> {
    if !state.schema_mgr.key_actions_loaded.get() {
        return Err("按键设置尚未载入，请稍后再试。".into());
    }
    let mut cfg = state.draft_config();
    let old = saved(state);
    let mut actions = state.schema_mgr.key_actions.borrow().clone();
    let expr = old.expression(&actions).unwrap_or_default().to_string();
    actions.retain(|k, v| !old.owns(k, v));
    let mut bindings = Vec::new();
    if let Some(key) = key {
        if expr.is_empty() {
            return Err("请先填写并保存运行命令。".into());
        }
        let key = if is_voice_ctrl_win(key) { VOICE_CTRL_WIN } else { key };
        check_key(&cfg, &actions, key)?;
        actions.insert(key.to_owned(), format!("command:{expr}"));
        bindings.push(key.to_owned());
    }
    write(
        state,
        &mut cfg,
        VoiceInputConfig {
            command: Some(expr),
            bindings,
        },
        actions,
    );
    Ok(())
}

pub(crate) fn set_command(state: &AppState, input: &str) -> Result<(), String> {
    if !state.schema_mgr.key_actions_loaded.get() {
        return Err("按键设置尚未载入，请稍后再试。".into());
    }
    let mut cfg = state.draft_config();
    let expr = normalize_expression(input)?;
    let old = saved(state);
    let mut actions = state.schema_mgr.key_actions.borrow().clone();
    let mut bindings = Vec::new();
    for (key, verb) in &mut actions {
        if old.owns(key, verb) {
            if expr.is_empty() {
                return Err("请先关闭语音快捷键，再清空命令。".into());
            }
            *verb = format!("command:{expr}");
            bindings.push(key.clone());
        }
    }
    write(
        state,
        &mut cfg,
        VoiceInputConfig {
            command: Some(expr),
            bindings,
        },
        actions,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const VOICE: &str = r#"command:proc.run("C:/Program Files/Quicker/QuickerStarter.exe", "runaction:97a34a52-d2fd-4505-ab9b-0961e7718c53?voice")"#;

    #[test]
    fn accepts_windows_executables_and_native_command_expressions() {
        let raw = r#""C:\My Tools\Speech.exe" "{a b}" --go"#;
        assert_eq!(
            normalize_expression(raw).unwrap(),
            r#"proc.run("C:\\My Tools\\Speech.exe", "\{a b\}", "--go")"#
        );
        let example = r#"proc.run("D:/My Tools/Dictate.exe","--trigger")"#;
        assert_eq!(normalize_expression(example).unwrap(), example);
        assert!(normalize_expression("proc.run(\"unfinished\"").is_err());
        assert!(normalize_expression("open(\"https://example.com\")").is_err());
        let old = r#"proc.run("D:/Tools/QuickerStarter.exe", "runaction:example?voice")"#;
        let new = quicker_command(old);
        assert!(new.contains("D:/Tools/QuickerStarter.exe"));
        assert!(normalize_expression(&new).unwrap().contains("\"-c120\""));
    }

    #[test]
    fn old_voice_calls_are_only_adopted_in_an_unconfigured_profile() {
        let unset = VoiceInputConfig::default();
        assert!(unset.owns("rctrl", VOICE));
        assert!(unset.owns(
            "RCtrl",
            &VOICE.replace("command:proc.run(", " COMMAND: proc.run (")
        ));
        let other = VOICE.replace("?voice", "?other");
        assert!(!unset.owns("rctrl", &other));
        let configured = VoiceInputConfig {
            command: Some("open(\"myapp:\")".into()),
            bindings: vec!["F5".into()],
        };
        assert!(!configured.owns("rctrl", VOICE));
        assert!(!configured.owns("f5", &other));
        assert!(configured.owns("f5", "command:open(\"myapp:\")"));
        assert!(!configured.owns("f6", "command:open(\"myapp:\")"));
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
        register(&state);
        let other = "command:proc.run(\"notepad.exe\")";
        let installed = VOICE.replace("C:/Program Files/Quicker", "D:/我的软件/Quicker 安装");
        *state.schema_mgr.key_actions.borrow_mut() = BTreeMap::from([
            ("RCtrl".into(), installed.clone()),
            ("f5".into(), other.into()),
        ]);
        assert_eq!(keys(&state), ["RCtrl"]);
        assert!(set_key(&state, Some("f5")).is_err());
        assert!(set_key(&state, Some("rshift")).is_err());
        assert!(set_key(&state, Some("super+rctrl")).is_err());
        assert_eq!(keys(&state), ["RCtrl"]);
        set_key(&state, Some("Win + LControl")).unwrap();
        assert_eq!(keys(&state), [VOICE_CTRL_WIN]);
        assert_eq!(
            state.draft_config().get_str("keys.key_actions.lctrl+win"),
            Some(installed.as_str())
        );
        set_key(&state, Some("ctrl+shift+y")).unwrap();
        assert_eq!(keys(&state), ["ctrl+shift+y"]);
        assert_eq!(
            state
                .draft_config()
                .get_str("keys.key_actions.ctrl+shift+y"),
            Some(installed.as_str())
        );
        let own = r#"proc.run("D:/OtherApp/Speech.exe","--listen")"#;
        set_command(&state, own).unwrap();
        assert_eq!(command(&state), own);
        // The same expression assigned independently must survive subsequent edits.
        state
            .schema_mgr
            .key_actions
            .borrow_mut()
            .insert("f8".into(), format!("command:{own}"));
        set_key(&state, None).unwrap();
        assert!(keys(&state).is_empty());
        assert_eq!(command(&state), own);
        set_key(&state, Some("rctrl")).unwrap();
        assert_eq!(keys(&state), ["rctrl"]);
        // Another editor repurposed our old key. Don't adopt or remove it.
        state
            .schema_mgr
            .key_actions
            .borrow_mut()
            .insert("rctrl".into(), other.into());
        let other_command = "proc.run(\"D:/voice/other.exe\")";
        set_command(&state, other_command).unwrap();
        assert!(keys(&state).is_empty());
        assert_eq!(command(&state), other_command);
        assert_eq!(
            state.draft_config().get_str("keys.voice_input.command"),
            Some(other_command)
        );

        assert_eq!(
            *state.schema_mgr.key_actions.borrow(),
            BTreeMap::from([
                ("f5".into(), other.into()),
                ("f8".into(), format!("command:{own}")),
                ("rctrl".into(), other.into())
            ])
        );
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    #[test]
    fn checks_actual_modifier_candidate_groups_and_aliases_before_rebinding() {
        let mut cfg = Config::from_value(json!({"keys":{
            "toggle_mode_keys": [], "select_key_groups":["lrctrl"], "open_settings":"ctrl+shift+i"
        }}));
        assert!(check_key(&cfg, &BTreeMap::new(), "rctrl").is_err());
        assert!(check_key(&cfg, &BTreeMap::new(), VOICE_CTRL_WIN).is_err());
        assert!(check_key(&cfg, &BTreeMap::new(), "shift+ctrl+i").is_err());
        cfg.set_path("keys.select_key_groups", json!([]));
        assert!(check_key(&cfg, &BTreeMap::new(), "rctrl").is_ok());
        assert!(check_key(&cfg, &BTreeMap::new(), VOICE_CTRL_WIN).is_ok());
        for existing in ["lcontrol", "super+lctrl"] {
            let actions = BTreeMap::from([(existing.into(), "command:other()".into())]);
            assert!(check_key(&cfg, &actions, VOICE_CTRL_WIN).is_err(), "{existing}");
        }
        let actions = BTreeMap::from([("rcontrol".into(), "unknown:keep".into())]);
        assert!(check_key(&cfg, &actions, "rctrl").is_err());
    }

    #[test]
    fn voice_reserves_other_windows_and_modifier_only_chords() {
        let cfg =
            Config::from_value(json!({"keys":{"toggle_mode_keys":[],"select_key_groups":[]}}));
        let actions = BTreeMap::new();
        for key in [
            "ctrl+win",
            "rctrl+win",
            "lctrl+shift+win",
            "ctrl+win+d",
            "ctrl+0x5c",
            "super+y",
        ] {
            assert!(
                check_key(&cfg, &actions, key)
                    .unwrap_err()
                    .contains("Win 组合"),
                "{key}"
            );
        }
        for key in ["ctrl+shift", "ctrl+rshift", "alt+0x11", "shift+0xa2"] {
            assert!(
                check_key(&cfg, &actions, key)
                    .unwrap_err()
                    .contains("普通键"),
                "{key}"
            );
        }
        for key in ["rctrl", "lctrl", "lshift", "rshift", "ctrl+shift+y", VOICE_CTRL_WIN] {
            assert!(check_key(&cfg, &actions, key).is_ok(), "{key}");
        }
    }
}
