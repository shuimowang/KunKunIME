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

// Each coordinator has its own store in the existing child process's portable directory.
fn check_learning_boundaries(config: &Config, data: &Path, fixture: &Path) {
    use std::sync::Arc;
    use wind_keys::keymap::{VK_BACK, VK_ESCAPE, VK_NUMPAD0, VK_RETURN};
    use wind_store::Store;

    let type_code = |c: &Coordinator, code: &str| {
        tap(c, VK_ESCAPE);
        for letter in code.bytes() {
            tap(c, u32::from(letter.to_ascii_uppercase()));
        }
        c.debug_page_texts()
    };
    let choose_prefix = |c: &Coordinator, code: &str, word: &str, tail: &str| {
        let page = type_code(c, code);
        let pos = page
            .iter()
            .position(|s| s == word)
            .unwrap_or_else(|| panic!("{code}: missing {word} on {page:?}"));
        assert!(matches!(
            tap(c, u32::from(b'1') + pos as u32),
            KeyAction::UpdateComposition { text, .. } if text.starts_with(word)
        ));
        assert_eq!(c.debug_input_buffer(), tail);
    };
    let history = |c: &Coordinator| {
        let ctx = c
            .web_data_rpc("dict.addWordContext", &serde_json::json!({}))
            .unwrap();
        ctx["recentText"].as_str().unwrap().to_owned()
    };

    {
        let store = Arc::new(Store::open(fixture.join("commit-boundaries.redb")).unwrap());
        let c = Coordinator::new_headless_with_store(config.clone(), Some(data), store.clone());
        c.debug_capture_stat_events();

        for undo in [VK_ESCAPE, VK_BACK] {
            choose_prefix(&c, "wenxue", "稳", "xue");
            tap(&c, undo);
            if undo == VK_BACK {
                assert_eq!(c.debug_input_buffer(), "wenxue");
                tap(&c, VK_ESCAPE);
            }
            assert!(c.debug_input_buffer().is_empty());
            assert!(
                history(&c).is_empty(),
                "uncommitted selection leaked to recent text"
            );
            assert!(c.debug_take_stat_events().is_empty());
            assert_eq!(store.list_freq_paged("pinyin", "", 0, 1).unwrap().1, 0);
            assert_eq!(store.count_temp_words("pinyin").unwrap(), 0);
        }

        choose_prefix(&c, "wenxue", "稳", "xue");
        select(&c, "", "血", "稳血");
        tap(&c, VK_ESCAPE);
        assert_eq!(history(&c), "稳血");
        let events = c.debug_take_stat_events();
        assert_eq!(
            events.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(),
            ["稳", "血"]
        );
        for (code, word) in [("wen", "稳"), ("xue", "血")] {
            assert_eq!(
                store.get_freq("pinyin", code, word).unwrap().unwrap().count,
                1
            );
        }
        assert_eq!(
            store.get_temp_word("pinyin", "wenxue", "稳血").unwrap(),
            Some(1)
        );

        // The clock is a dynamic command. Select its actual value rather than
        // calculating it again, which would make the test race a minute change.
        choose_prefix(&c, "nitime", "你", "time");
        let page = c.debug_page_texts();
        let clock = page
            .iter()
            .find(|s| chrono::NaiveTime::parse_from_str(s, "%H:%M").is_ok())
            .unwrap_or_else(|| panic!("time: no HH:mm candidate on {page:?}"));
        let n = store.count_temp_words("pinyin").unwrap();
        select(&c, "", clock, &format!("你{clock}"));
        tap(&c, VK_ESCAPE);
        assert_eq!(store.count_temp_words("pinyin").unwrap(), n);

        choose_prefix(&c, "wenxue", "稳", "xue");
        assert!(matches!(
            tap(&c, VK_RETURN),
            KeyAction::InsertText { text, .. } if text == "稳xue"
        ));
        let recent = history(&c);
        assert!(
            recent.ends_with("稳xue") && !recent.ends_with("稳稳xue"),
            "{recent}"
        );

        // A direct numeric keypad key finishes the selection and appends the
        // digit. Counting only the prefix would suppress the fallback statistic.
        c.debug_capture_stat_events();
        choose_prefix(&c, "wenxue", "稳", "xue");
        let head = c.debug_page_texts()[0].clone();
        assert!(matches!(
            tap(&c, VK_NUMPAD0 + 1),
            KeyAction::InsertText { text, .. } if text == format!("稳{head}1")
        ));
        let events = c.debug_take_stat_events();
        assert_eq!(
            events.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(),
            ["稳", head.as_str(), "1"]
        );
    }

    {
        let mut cfg = config.clone();
        cfg.input.alt_commit = "pinyin_plain".into();
        cfg.keys.select_char_keys = vec!["comma_period".into()];
        cfg.keys
            .key_actions
            .insert("semicolon".into(), "mix:quick_mix".into());
        cfg.schema.mix_modes[0].members = vec!["pinyin".into()];
        cfg.schema.mix_modes[0].free_input = wind_config::config::FreeInputMode::Off;
        cfg.schema.pinyin.frequency.enabled = false;
        cfg.schema.pinyin.frequency.record_always = true;
        cfg.schema.pinyin.auto_learn.enabled = false;
        cfg.schema.pinyin.auto_learn.promote_count = 2;
        let store = Arc::new(Store::open(fixture.join("record-only.redb")).unwrap());
        // Simulate a word learned once before learning was switched off.
        assert_eq!(
            store
                .learn_temp_word("pinyin", "wenxue", "稳血", 200, 0b1001)
                .unwrap(),
            1
        );
        let c = Coordinator::new_headless_with_store(cfg, Some(data), store.clone());
        let before = type_code(&c, "bus");
        assert_eq!(before.first().map(String::as_str), Some("不是"));
        select(&c, "", "bus", "bus");
        assert_eq!(
            store
                .get_freq("pinyin", "bus", "bus")
                .unwrap()
                .unwrap()
                .count,
            1
        );
        assert_eq!(
            type_code(&c, "bus"),
            before,
            "record-only mode changed the order"
        );
        tap(&c, VK_ESCAPE);
        select(&c, "wenxue", "稳血", "稳血");
        tap(&c, VK_ESCAPE);
        assert_eq!(
            store.get_temp_word("pinyin", "wenxue", "稳血").unwrap(),
            Some(1)
        );
        assert!(
            store
                .get_user_words("pinyin", "wenxue")
                .unwrap()
                .iter()
                .all(|w| w.text != "稳血")
        );
        // Picking a character, or its spelling, must not lose the last piece
        // just because the prefix already emitted an explicit statistic.
        for spell in [false, true] {
            c.debug_capture_stat_events();
            choose_prefix(&c, "wenxue", "稳", "xue");
            let head = c.debug_page_texts()[0].clone();
            let (event, suffix) = if spell {
                (key(0x31, wind_ipc::protocol::MOD_ALT), "xue".to_owned())
            } else {
                (key(wind_keys::keymap::VK_COMMA, 0), head)
            };
            let act = c.handle_key_event(&event);
            c.handle_key_event(&KeyEventData {
                event_type: EVENT_KEY_UP,
                ..event
            });
            assert!(
                matches!(act, KeyAction::InsertText { ref text, .. } if text == &format!("稳{suffix}")),
                "{act:?}"
            );
            let events = c.debug_take_stat_events();
            assert_eq!(
                events.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(),
                ["稳", suffix.as_str()]
            );
        }

        c.debug_capture_stat_events();
        tap(&c, wind_keys::keymap::VK_SEMICOLON);
        assert_eq!(c.debug_active_mode(), Some("mix"));
        for ch in b"WENXUE" {
            tap(&c, u32::from(*ch));
        }
        let page = c.debug_page_texts();
        let index = page
            .iter()
            .position(|word| word == "稳")
            .unwrap_or_else(|| panic!("missing 稳 on {page:?}"));
        assert!(matches!(
            tap(&c, u32::from(b'1') + index as u32),
            KeyAction::UpdateComposition { .. }
        ));
        assert!(c.debug_take_stat_events().is_empty());
        assert!(
            matches!(tap(&c, VK_RETURN), KeyAction::InsertText { text, .. } if text == "稳xue")
        );
        let events = c.debug_take_stat_events();
        assert_eq!(
            events.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(),
            ["稳", "xue"]
        );
    }

    {
        let mut cfg = config.clone();
        cfg.schema.active = "shuangpin".into();
        cfg.schema.pinyin.separator = "quote".into();
        let c = Coordinator::new_headless(cfg, Some(data));
        for vk in [
            u32::from(b'B'),
            wind_keys::keymap::VK_QUOTE,
            u32::from(b'Z'),
            wind_keys::keymap::VK_QUOTE,
            u32::from(b'D'),
        ] {
            tap(&c, vk);
        }
        assert_eq!(c.debug_input_buffer(), "b'z'd");
        for _ in 0..20 {
            let page = c.debug_page_texts();
            if let Some(pos) = page.iter().position(|text| text == "标准") {
                assert!(matches!(
                    tap(&c, u32::from(b'1') + pos as u32),
                    KeyAction::UpdateComposition { .. }
                ));
                break;
            }
            tap(&c, wind_keys::keymap::VK_NEXT);
        }
        assert_eq!(c.debug_input_buffer(), "d");
        tap(&c, VK_BACK);
        assert_eq!(c.debug_input_buffer(), "b'z'd");
        tap(&c, VK_ESCAPE);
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
    check_learning_boundaries(&config, &data, &fixture);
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
