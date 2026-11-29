//! Start the production coordinator against a changed catalog and an isolated profile.
use std::{fs, path::Path, sync::Arc};
use wind_config::Config;
use wind_coordinator::Coordinator;
use wind_store::Store;

fn start(data: &Path, db: &Path) -> Arc<Store> {
    let store = Arc::new(Store::open(db).unwrap());
    let mut config = Config::default();
    config.schema.available.clear();
    let _coord = Coordinator::new_headless_with_store(config, Some(data), store.clone());
    store
}

#[test]
fn catalog_upgrade_keeps_personal_rows_and_explicit_preset_edits() {
    let root = std::env::temp_dir().join(format!("wind_phrase_upgrade_{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let data = root.join("install/data");
    let user = root.join("user");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir(&user).unwrap();
    let conf = root.join("datadir.conf");
    fs::write(&conf, user.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: This integration test has its own process and sets the overrides before starting a coordinator.
    unsafe {
        std::env::set_var("KUNKUN_DATADIR_CONF", conf);
        std::env::set_var("KUNKUN_INSTALL_ROOT", data.parent().unwrap());
    }
    assert_eq!(Config::user_config_dir().as_deref(), Some(user.as_path()));

    let catalog = data.join("system.phrases.toml");
    let db = user.join("user.redb");
    fs::write(
        &catalog,
        r#"phrases = [
        {code="daily", text="keep"},
        {code="opt", text="unchanged preference"},
        {code="opt", text="chosen preference"},
        {code="old", text="explicitly enabled", enabled=false},
        {code="old", text="disabled"},
        {code="old", text="untouched"},
    ]"#,
    )
    .unwrap();
    let store = start(&data, &db);
    store
        .update_phrase("daily", "keep", None, None, Some(4), Some(4567))
        .unwrap();
    store.set_phrase_enabled("daily", "keep", false).unwrap();
    store
        .set_phrase_enabled("opt", "chosen preference", true)
        .unwrap();
    store
        .set_phrase_enabled("old", "explicitly enabled", true)
        .unwrap();
    store.set_phrase_enabled("old", "disabled", false).unwrap();
    store.add_phrase("old", "my phrase", 3, 1234).unwrap();
    let phrase_file = store.phrases_path();
    let initial_file = fs::read(&phrase_file).unwrap();
    let initial_hash = store.phrase_sys_hash().unwrap();
    drop(store);

    fs::write(&catalog, "[[").unwrap();
    let store = start(&data, &db);
    assert_eq!(store.phrase_sys_hash().unwrap(), initial_hash);
    assert_eq!(fs::read(&phrase_file).unwrap(), initial_file);
    drop(store);

    fs::write(
        &catalog,
        r#"phrases = [
        {code="daily", text="keep", weight=17, position=1, category="daily templates"},
        {code="opt", text="unchanged preference", enabled=false},
        {code="opt", text="chosen preference", enabled=false},
        {code="old", text="new default"},
    ]"#,
    )
    .unwrap();
    let store = start(&data, &db);
    let rows = store.list_phrases().unwrap();
    assert_eq!(rows.len(), 7);
    let row = |text: &str| rows.iter().find(|p| p.text == text).unwrap();
    let kept = row("keep");
    assert!(kept.is_system && !kept.enabled);
    assert_eq!(kept.category, "daily templates");
    assert_eq!((kept.position, kept.weight), (4, 4567));
    assert!(row("chosen preference").is_system && row("chosen preference").enabled);
    assert!(row("unchanged preference").is_system && !row("unchanged preference").enabled);
    assert!(!row("explicitly enabled").is_system && row("explicitly enabled").enabled);
    assert!(!row("disabled").is_system && !row("disabled").enabled);
    assert_eq!(
        (row("my phrase").position, row("my phrase").weight),
        (3, 1234)
    );
    assert!(row("new default").is_system && !rows.iter().any(|p| p.text == "untouched"));
    let upgraded = fs::read(&phrase_file).unwrap();
    drop(store);
    assert_eq!(start(&data, &db).list_phrases().unwrap(), rows);
    assert_eq!(fs::read(&phrase_file).unwrap(), upgraded);

    fs::write(&catalog, "phrases = []").unwrap();
    let store = start(&data, &db);
    assert!(store.list_system_phrases().unwrap().is_empty());
    assert_eq!(store.list_user_phrases_paged(None, 0, 10).unwrap().1, 5);
    assert_eq!(store.enabled_phrases_for_input().unwrap().len(), 3);
    drop(store);
    fs::remove_dir_all(&root).unwrap();
}
