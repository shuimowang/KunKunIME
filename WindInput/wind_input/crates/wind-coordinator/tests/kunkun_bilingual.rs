//! Use the shipped Chinese/English defaults and a disposable user profile. No Windows
//! service, TSF registration or live desktop connection is needed for this test.
use std::path::{Path, PathBuf};
use std::process::Command;
use wind_bridge::handler::{KeyAction, KeyEventData, MessageHandler};
use wind_config::Config;
use wind_coordinator::Coordinator;
use wind_ipc::protocol::{EVENT_KEY_DOWN, EVENT_KEY_UP, MOD_SHIFT};
use wind_webdata::WebDataRpc;

fn key(vk: u32, modifiers: u32) -> KeyEventData {
    KeyEventData {
        key_code: vk,
        scan_code: 0,
        modifiers,
        event_type: EVENT_KEY_DOWN,
        toggles: 0,
        event_seq: 0,
        prev_char: 0,
        seq_char: 0,
    }
}

fn tap(c: &Coordinator, vk: u32) -> KeyAction {
    let down = key(vk, 0);
    let action = c.handle_key_event(&down);
    let up = KeyEventData {
        event_type: EVENT_KEY_UP,
        ..down
    };
    c.handle_key_event(&up);
    action
}

fn select(c: &Coordinator, spelling: &str, word: &str, committed: &str) {
    for ch in spelling.bytes() {
        tap(c, ch.to_ascii_uppercase().into());
    }
    let candidates = c.debug_all_candidate_texts();
    let page = &candidates[..candidates.len().min(7)];
    let index = page
        .iter()
        .position(|w| w == word)
        .unwrap_or_else(|| panic!("{spelling}: expected {word:?} among {page:?}"));
    let vk = if index == 0 {
        0x20
    } else {
        u32::from(b'1') + index as u32
    };
    match tap(c, vk) {
        KeyAction::InsertText { text, .. }
        | KeyAction::CommitThenDeferComposition {
            commit_text: text, ..
        } => assert_eq!(text, committed),
        other => panic!(
            "{spelling}: expected {word:?} at {} on {page:?}, got {other:?}",
            index + 1
        ),
    }
    println!("{spelling} -> {committed:?} (candidate {})", index + 1);
}

fn check_phrase_presets(config: &Config, data: &Path, fixture: &Path) {
    let store =
        std::sync::Arc::new(wind_store::Store::open(&fixture.join("phrase-test.redb")).unwrap());
    let c = Coordinator::new_headless_with_store(config.clone(), Some(data), store);
    let list = c
        .web_data_rpc("phrase.listSystem", &serde_json::json!({}))
        .unwrap();
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 16);
    assert!(rows.iter().all(|r| r["enabled"] == true));
    assert!(!config.input.phrase.prefix_match);
    let retired = [
        "cobd", "coca", "cono", "cohm", "coen", "coss", "cots", "zzxe",
        "xiaoxieewen", "zzhb", "quanzimu", "heiquanshuzi",
    ];
    for removed in retired {
        assert!(rows.iter().all(|r| r["code"] != removed), "{removed} is retired");
    }
    let numbering = rows.iter().find(|r| r["code"] == "bianhao").unwrap();
    assert_eq!(numbering["preview"], "① · ② · ③ · …");

    let type_candidates = |code: &str| {
        tap(&c, wind_keys::keymap::VK_ESCAPE);
        for letter in code.bytes() {
            tap(&c, letter.to_ascii_uppercase().into());
        }
        c.debug_all_candidate_texts()
    };
    let today = chrono::Local::now().format("%Y年%-m月%-d日").to_string();
    assert!(!type_candidates("da").contains(&today));
    assert!(type_candidates("date").iter().any(|s| s == &today || s == &chrono::Local::now().format("%Y年%-m月%-d日").to_string()));
    let minute = chrono::Local::now().format("%H:%M").to_string();
    assert!(
        type_candidates("time")
            .iter()
            .any(|s| s == &minute || s == &chrono::Local::now().format("%H:%M").to_string())
    );
    assert!(type_candidates("week").iter().any(|s| matches!(
        s.as_str(),
        "星期一" | "星期二" | "星期三" | "星期四" | "星期五" | "星期六" | "星期日"
    )));

    let currency = rows.iter().find(|r| r["code"] == "huobi").unwrap();
    assert_eq!(currency["preview"], "￥ · $ · € · …");
    assert!(!type_candidates("zzhb").iter().any(|s| s == "￥"));
    // The full spelling must not predict extra syllables, yet the exact
    // word must still keep the competing currency group collapsed.
    assert_eq!(config.schema.pinyin.completion.max_extra_syllables, 0);
    let words = type_candidates("wenxue");
    assert_eq!(words.first().map(String::as_str), Some("文学"));
    assert!(!words.iter().any(|s| s == "文学家" || s == "文学史"));
    let wen = words.iter().take(7).position(|s| s == "稳").unwrap();
    tap(&c, u32::from(b'1') + wen as u32);
    let rest = c.debug_all_candidate_texts();
    let blood = rest.iter().take(7).position(|s| s == "血").unwrap();
    match tap(&c, u32::from(b'1') + blood as u32) {
        KeyAction::InsertText { text, .. }
        | KeyAction::CommitThenDeferComposition { commit_text: text, .. } => {
            assert_eq!(text, "稳血");
        }
        other => panic!("unexpected segmented selection: {other:?}"),
    }
    assert!(type_candidates("wenxuej").iter().take(7).any(|s| s == "文学家"));
    let ordinary = type_candidates("huobi");
    assert!(ordinary.iter().any(|s| s == "货币"));
    assert!(ordinary.iter().any(|s| s == "货币符号"));
    assert!(!ordinary.iter().any(|s| s == "￥"));
    for enabled in [false, true] {
        c.web_data_rpc(
            "phrase.setEnabled",
            &serde_json::json!({
                "code":"huobi", "text":currency["text"], "enabled":enabled
            }),
        )
        .unwrap();
        let candidates = type_candidates("huobi");
        let group = candidates.iter().position(|s| s == "货币符号");
        assert_eq!(group.is_some(), enabled, "{candidates:?}");
        assert!(candidates.iter().any(|s| s == "货币"));
        if let Some(index) = group {
            assert!(index < 7, "expected the symbol group on the first page");
            tap(&c, u32::from(b'1') + index as u32);
            assert!(c.debug_all_candidate_texts().iter().any(|s| s == "￥"));
        }
    }
}

#[test]
fn pinyin_english_and_literal_typing() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let fixture_env = "KUNKUN_BILINGUAL_TEST_CHILD";
    if std::env::var_os(fixture_env).is_none() {
        let tmp = std::env::temp_dir().join(format!("kunkun-bilingual-{}", std::process::id()));
        std::fs::create_dir(&tmp).unwrap();
        std::fs::write(tmp.join("portable_mode"), "").unwrap();
        std::fs::create_dir(tmp.join("data_custom")).unwrap();
        for file in ["config.toml", "custom.toml", "system.phrases.toml"] {
            std::fs::copy(
                engine.join("data_custom").join(file),
                tmp.join("data_custom").join(file),
            )
            .unwrap();
        }
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pinyin_english_and_literal_typing",
                "--nocapture",
            ])
            .env("KUNKUN_INSTALL_ROOT", &tmp)
            .env(fixture_env, &tmp)
            .status();
        std::fs::remove_dir_all(tmp).unwrap();
        assert!(status.unwrap().success());
        return;
    }

    let fixture = PathBuf::from(std::env::var_os(fixture_env).unwrap());
    assert!(fixture.join("portable_mode").is_file());
    assert_eq!(Config::user_config_dir(), Some(fixture.join("userdata")));
    let data = engine.join("data");
    let config = Config::load(Some(&data)).unwrap();
    assert_eq!(config.schema.active, "pinyin");
    assert_eq!(config.schema.available, ["pinyin", "shuangpin", "english"]);
    check_phrase_presets(&config, &data, &fixture);
    assert!(!config.input.association.backspace_cancels_only);
    let user_config = fixture.join("userdata/config.toml");
    std::fs::create_dir_all(user_config.parent().unwrap()).unwrap();
    std::fs::write(&user_config, "[input.association]\nbackspace_cancels_only = true\n").unwrap();
    assert!(Config::load(Some(&data)).unwrap().input.association.backspace_cancels_only);
    std::fs::remove_file(user_config).unwrap();
    let mut url_config = config.clone();
    url_config.input.url.enabled = true;
    let c = Coordinator::new_headless(config, Some(&data));
    c.debug_assoc_suggest("今天");
    assert!(c.debug_wait_assoc_bigram(std::time::Duration::from_secs(10)));
    select(&c, "jintian", "今天", "今天");
    assert!(!c.debug_all_candidate_texts().is_empty(), "预计出现下一词联想");
    assert!(matches!(tap(&c, wind_keys::keymap::VK_BACK), KeyAction::ClearCompositionThenPassThrough));
    for letter in b"ha" {
        tap(&c, u32::from(letter.to_ascii_uppercase()));
    }
    assert!(matches!(tap(&c, wind_keys::keymap::VK_BACK), KeyAction::UpdateComposition { .. }));
    assert_eq!(c.debug_input_buffer(), "h");
    tap(&c, wind_keys::keymap::VK_ESCAPE);
    for (spelling, expected) in [("", "；"), ("ni", "你；")] {
        for ch in spelling.bytes() {
            tap(&c, u32::from(ch.to_ascii_uppercase()));
        }
        match tap(&c, wind_keys::keymap::VK_SEMICOLON) {
            KeyAction::InsertText { text, .. }
            | KeyAction::CommitThenDeferComposition {
                commit_text: text, ..
            } => {
                assert_eq!(text, expected);
            }
            other => {
                panic!("Expected a single semicolon press to commit {expected:?}, got {other:?}")
            }
        }
    }
    select(&c, "beijingdaxue", "北京大学", "北京大学");
    select(&c, "github", "GitHub", "GitHub");
    select(&c, "templa", "template", "template");
    select(&c, "haoyong", "好用", "好用");

    c.handle_key_event(&key(0x1b, 0));
    let (state, _) = c.handle_toggle_mode();
    assert!(!state.unwrap().chinese_mode);
    for (vk, mods) in [
        (0x47, MOD_SHIFT),
        (0x49, 0),
        (0x54, 0),
        (0x20, 0),
        (0x31, 0),
        (0xBE, 0),
    ] {
        assert!(matches!(
            c.handle_key_event(&key(vk, mods)),
            KeyAction::PassThrough | KeyAction::NotHandled
        ));
    }
    assert!(c.debug_input_buffer().is_empty());
    println!(
        "Literal English mode passes letters, uppercase, spaces, digits and punctuation to the host"
    );
    assert!(c.handle_toggle_mode().0.unwrap().chinese_mode);

    let response = c
        .web_data_rpc("schema.setActive", &serde_json::json!({"id":"english"}))
        .unwrap();
    assert_eq!(response["ok"], true);
    select(&c, "keyboar", "keyboard", "keyboard ");
    select(&c, "hello", "hello", "hello ");
    select(&c, "templa", "template", "template ");

    // A partial conversion belongs to the host composition until the whole text commits.
    // A URL prefix in its unconverted remainder must not take ownership of just that tail.
    drop(c);
    let c = Coordinator::new_headless(url_config, Some(&data));
    for ch in b"nihaowww" {
        tap(&c, u32::from(ch.to_ascii_uppercase()));
    }
    let page = c.debug_all_candidate_texts();
    let idx = page.iter().take(7).position(|w| w == "你好").unwrap();
    assert!(matches!(tap(&c, u32::from(b'1') + idx as u32),
        KeyAction::UpdateComposition { text, .. } if text.starts_with("你好")));
    assert!(matches!(tap(&c, wind_keys::keymap::VK_PERIOD),
        KeyAction::InsertText { text, .. } | KeyAction::CommitThenDeferComposition {commit_text: text, ..}
        if text.starts_with("你好") && text.ends_with("。")));
}
