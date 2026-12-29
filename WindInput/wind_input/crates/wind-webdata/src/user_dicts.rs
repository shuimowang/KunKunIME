//! `userDicts.*`：用户分库（设计 `user-dict-libraries-and-external-edit.md` §3）的列表、条目、
//! 增删改名、导入与开关。文件操作在 `wind_store::user_dicts`，开关与 `schema.setDictEnabled`
//! 同一实现；改了文件或开关都失效用到该数据方案的方案（同 `dict.reload` 的 `dicts:<数据方案>`）。

use super::{WebDataRpc, parse_sort, resolve_engine_type, store_text, str_param, ui_text};
use serde_json::{Value, json};
use wind_store::user_dicts::ID_PREFIX;
use wind_store::user_words::USER_DICTS_CHANGED;

/// 方案 id、它的数据方案（拼音族折叠到 `pinyin`）与 store。混输没有自己的分库（随成员方案走）。
fn target<'a, H: WebDataRpc + ?Sized>(
    h: &'a H,
    params: &'a Value,
) -> anyhow::Result<(&'a str, String, &'a wind_store::Store)> {
    let schema_id = str_param(params, "schemaId")?;
    let s = h
        .engine_mgr()
        .schema_merged(schema_id)
        .ok_or_else(|| anyhow::anyhow!("方案不存在: {schema_id}"))?;
    if resolve_engine_type(&s) == "mixed" {
        anyhow::bail!("混输方案没有自己的分库，请在它的码表 / 拼音方案下管理");
    }
    let store = h
        .user_store()
        .ok_or_else(|| anyhow::anyhow!("无持久化存储"))?;
    Ok((schema_id, h.engine_mgr().data_schema_id(schema_id), store))
}

/// 写操作的前置：只读模式拒绝。
fn writable<'a, H: WebDataRpc + ?Sized>(
    h: &'a H,
    params: &'a Value,
) -> anyhow::Result<(&'a str, String, &'a wind_store::Store)> {
    if let Some(r) = h.storage_readonly_reason() {
        anyhow::bail!("{r}");
    }
    target(h, params)
}

fn changed<H: WebDataRpc + ?Sized>(h: &H, ds: &str) {
    h.apply_user_text_changes(&[format!("{USER_DICTS_CHANGED}{ds}")]);
}

/// `userDicts.list {schemaId}` → `[{name, label, enabled, entries, file, issues?}]`，按名排序。
pub(super) fn list<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (schema_id, ds, store) = target(h, params)?;
    let items: Vec<Value> = store
        .list_user_dicts(&ds, schema_id)?
        .into_iter()
        .map(|l| {
            let mut v = json!({
                "name": l.name,
                "label": l.label,
                "enabled": l.enabled,
                "entries": l.entries,
                "file": l.file,
            });
            if l.unreadable {
                v["issues"] = json!([{ "kind": "isolated" }]);
            } else if l.bad_lines > 0 {
                v["issues"] = json!([{ "kind": "bad_lines", "lines": l.bad_lines }]);
            }
            v
        })
        .collect();
    Ok(Value::Array(items))
}

/// `userDicts.entries {schemaId, name, offset, limit, query?, sortBy?, sortOrder?}` →
/// `{items: [{code, text, weight, enabled}], total}`（同 `dict.listPaged`）。
pub(super) fn entries<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (schema, ds, store) = target(h, params)?;
    let name = str_param(params, "name")?;
    let all = store.user_dict_entries(&ds, name)?;
    let query = params
        .get("query")
        .or_else(|| params.get("prefix"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let limit = super::usize_param(params, "limit", 50);
    let offset = super::usize_param(params, "offset", 0);
    // 同 `dict.listPaged`：编码前缀命中在前，词条内容 / 编码中段包含在后
    let mut rows = if query.is_empty() {
        all
    } else {
        let (code_q, _) = wind_store::wdict::split_spaced_code(query);
        let pinyin = wind_coordinator::user_words_api::target_is_pinyin(h, schema);
        let normalize = |s: String| {
            if pinyin {
                wind_engine::pinyin::spelling::normalize_u_umlaut(&s).into_owned()
            } else {
                s
            }
        };
        let code_q = normalize(code_q.to_lowercase());
        let q = query.to_lowercase();
        let (mut head, mut tail) = (Vec::new(), Vec::new());
        for e in all {
            let code = normalize(e.code.to_lowercase());
            if code.starts_with(&code_q) {
                head.push(e);
            } else if code.contains(&code_q) || e.text.to_lowercase().contains(&q) {
                tail.push(e);
            }
        }
        head.extend(tail);
        head
    };
    if let Some((by, desc)) = parse_sort(params, &["code", "text", "weight"]) {
        rows.sort_by(|a, b| {
            let o = match by {
                "weight" => a.weight.cmp(&b.weight),
                "text" => a.text.cmp(&b.text),
                _ => a.code.cmp(&b.code),
            };
            if desc { o.reverse() } else { o }
        });
    }
    let total = rows.len();
    let items: Vec<Value> = rows
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|e| {
            json!({
                "code": wind_store::wdict::join_code_by_boundary(&e.code, e.boundary),
                "text": ui_text(&e.text),
                "weight": e.weight,
                "enabled": true,
            })
        })
        .collect();
    Ok(json!({ "items": items, "total": total }))
}

/// `userDicts.removeEntry {schemaId, name, code, text}` → `{ok, removed}`。
pub(super) fn remove_entry<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (_, ds, store) = writable(h, params)?;
    let name = str_param(params, "name")?;
    let (code, text) = (str_param(params, "code")?, str_param(params, "text")?);
    let removed = store.remove_user_dict_entry(&ds, name, code, &store_text(text))?;
    if removed {
        changed(h, &ds);
    }
    Ok(json!({ "ok": true, "removed": removed }))
}

pub(super) fn remove_entries<H: WebDataRpc + ?Sized>(
    h: &H,
    params: &Value,
    keys: &[(&str, &str)],
) -> anyhow::Result<usize> {
    let (_, ds, store) = writable(h, params)?;
    let name = str_param(params, "name")?;
    let removed = store.remove_user_dict_entries(&ds, name, keys)?;
    if removed != 0 {
        changed(h, &ds);
    }
    Ok(removed)
}

/// Move a single batch by stable keys only. JSON null explicitly names the main
/// dictionary; a missing library name must never silently select it.
pub(super) fn move_entries<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (_, ds, store) = writable(h, params)?;
    let library = |field: &str| match params.get(field) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.as_str())),
        _ => anyhow::bail!("未指定词库：{field}"),
    };
    let (from, to) = (library("from")?, library("to")?);
    let entries = params["entries"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("词条列表不能为空"))?;
    let rows = entries
        .iter()
        .map(|item| {
            Ok((
                str_param(item, "code")?,
                store_text(str_param(item, "text")?),
            ))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let keys = rows
        .iter()
        .map(|(code, text)| (*code, text.as_str()))
        .collect::<Vec<_>>();
    let moved = store.move_user_dict_entries(&ds, from, to, &keys);
    // Even when a concurrent file edit invalidates the request, reload the library
    // before the next key so persisted external changes become visible too.
    changed(h, &ds);
    let moved = moved?;
    if to.is_none() {
        let flat = rows
            .iter()
            .map(|(code, _)| wind_store::wdict::split_spaced_code(code).0)
            .collect::<Vec<_>>();
        let visible = flat
            .iter()
            .zip(&rows)
            .map(|(code, (_, text))| (code.as_str(), text.as_str()))
            .collect::<Vec<_>>();
        wind_coordinator::user_words_api::clear_deleted_for_added(h, &ds, &visible);
    }
    Ok(json!({"ok": true, "moved": moved}))
}

/// `userDicts.addEntry {schemaId, name, text, code, weight?}` → `{ok}`。按 (词, 码) 去重：已有的
/// 改成给的权重，没给权重就不动；新词没给权重时权重列留空（按方案默认）。
pub(super) fn add_entry<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (schema_id, ds, store) = writable(h, params)?;
    let name = str_param(params, "name")?;
    let text = store_text(str_param(params, "text")?);
    let code = str_param(params, "code")?;
    let weight = match params.get("weight") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .and_then(|w| i32::try_from(w).ok())
                .ok_or_else(|| anyhow::anyhow!("权重须是整数：{v}"))?,
        ),
    };
    // 拼音码同加词界面：ü 归一、补音节边界（码表原样）
    let (code, boundary) = if code.contains(['\t', '\n', '\r']) {
        (code.to_string(), 0)
    } else {
        wind_coordinator::user_words_api::normalize_add_code(h, schema_id, code, &text)
    };
    if store.add_user_dict_entry(&ds, name, &code, &text, boundary, weight)? {
        changed(h, &ds);
    }
    Ok(json!({ "ok": true }))
}

/// The settings table edits one logical key. Existing add/update RPCs retain their upsert semantics.
pub(super) fn edit_entry<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (schema, ds, store) = writable(h, params)?;
    let orig_code = str_param(params, "oldCode")?;
    let orig_text = store_text(str_param(params, "oldText")?);
    let input = str_param(params, "code")?;
    let text = store_text(str_param(params, "text")?);
    let weight = params["weight"]
        .as_i64()
        .and_then(|w| i32::try_from(w).ok())
        .ok_or_else(|| anyhow::anyhow!("权重须为整数"))?;
    let (code, boundary) =
        wind_coordinator::user_words_api::normalize_add_code(h, schema, input, &text);
    let edit = wind_store::WordEdit {
        old: (orig_code, &orig_text),
        old_weight: params
            .get("oldWeight")
            .map(|v| {
                v.as_i64()
                    .and_then(|w| i32::try_from(w).ok())
                    .ok_or_else(|| anyhow::anyhow!("原权重须为整数"))
            })
            .transpose()?,
        new: (&code, &text),
        boundary,
        weight,
    };
    if params.get("name").is_some() {
        store.edit_user_dict_entry(&ds, str_param(params, "name")?, &edit)?;
        changed(h, &ds);
    } else {
        store.edit_user_word(&ds, &edit)?;
        wind_coordinator::user_words_api::clear_deleted_for_added(h, &ds, &[(&code, &text)]);
    }
    Ok(json!({"ok":true}))
}

/// `userDicts.clear {schemaId, name}` → `{ok, removed}`：删光词条，保留文件头。
pub(super) fn clear<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (_, ds, store) = writable(h, params)?;
    let removed = store.clear_user_dict(&ds, str_param(params, "name")?)?;
    if removed > 0 {
        changed(h, &ds);
    }
    Ok(json!({ "ok": true, "removed": removed }))
}

/// `userDicts.create {schemaId, name}` → `{ok, file}`。
pub(super) fn create<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (_, ds, store) = writable(h, params)?;
    let name = str_param(params, "name")?;
    store.create_user_dict(&ds, name)?;
    changed(h, &ds);
    Ok(
        json!({ "ok": true, "file": format!("{ds}/{}/{name}.dict.yaml", wind_store::user_dicts::LIBS_DIR) }),
    )
}

/// `userDicts.rename {schemaId, name, newName}` → `{ok}`。
pub(super) fn rename<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (_, ds, store) = writable(h, params)?;
    let r = store.rename_user_dict(
        &ds,
        str_param(params, "name")?,
        str_param(params, "newName")?,
    );
    // 失败也失效：文件可能已改名、只是后面同步开关时出错，引擎不能留着旧路径
    changed(h, &ds);
    r?;
    Ok(json!({ "ok": true }))
}

/// `userDicts.delete {schemaId, name}` → `{ok}`。
pub(super) fn delete<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (_, ds, store) = writable(h, params)?;
    let r = store.delete_user_dict(&ds, str_param(params, "name")?);
    // 失败也失效：文件可能已删、只是后面改开关时出错，引擎不能拿着已删文件的旧数据
    changed(h, &ds);
    r?;
    Ok(json!({ "ok": true }))
}

/// `userDicts.importAs {schemaId, name, (path, sourceSha256) | content}` → `{ok, imported, skipped, format}`。
/// 第三方 / 自有文件（Rime、TSV、WindDict 的 words 段）转成分库的 Rime 格式整写。纯词表
/// （无编码）先经 `dict.encodeWords` 出码、拼成 TSV 再以 `content` 传进来。
pub(super) fn import_as<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    import_library(h, params, None)
}

pub(super) fn revision<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let (_, ds, store) = target(h, params)?;
    Ok(json!({"revision": store.user_dict_revision(&ds, str_param(params, "name")?)?}))
}

pub(super) fn append_import<H: WebDataRpc + ?Sized>(
    h: &H,
    params: &Value,
) -> anyhow::Result<Value> {
    import_library(h, params, Some(str_param(params, "revision")?))
}

fn import_library<H: WebDataRpc + ?Sized>(
    h: &H,
    params: &Value,
    revision: Option<&str>,
) -> anyhow::Result<Value> {
    let (schema_id, ds, store) = writable(h, params)?;
    let name = str_param(params, "name")?;
    wind_store::user_dicts::validate_name(name)?;
    let (content, _) = super::dict_source_text(params, true)?;
    let content = content.as_ref();
    let (fmt, rows, skipped) = wind_store::import_formats::parse_words_auto(
        content,
        super::dict_transfer_api::code_policy_for(h, schema_id),
    )
    .map_err(|e| anyhow::anyhow!(e))?;
    if fmt == wind_store::import_formats::DictFormat::WindDict
        && let Some(src) = wind_store::wdict::read_header_field(content, "engine_type")
        && !src.is_empty()
        && Some(src.as_str())
            != h.engine_mgr()
                .schema_merged(schema_id)
                .as_ref()
                .map(resolve_engine_type)
    {
        anyhow::bail!("该文件的词库类型与当前方案不一致，导入会导致编码错乱，已阻止。");
    }
    let parsed = rows.len();
    let (rows, st) =
        super::dict_transfer_api::apply_pinyin_entry_contract(h, schema_id, rows, true);
    let imported = if let Some(expected) = revision {
        store.append_user_dict(&ds, name, expected, &rows)?
    } else {
        store.import_user_dict(&ds, name, &rows)?
    };
    if imported != 0 || revision.is_none() {
        changed(h, &ds);
    }
    Ok(json!({
        "ok": true,
        "imported": imported,
        "skipped": skipped + (parsed - imported),
        "format": fmt.as_str(),
        "rejected": st.rejected,
    }))
}

/// `userDicts.setEnabled {schemaId, name, enabled}`：`schema.setDictEnabled` 的薄封装。
pub(super) fn set_enabled<H: WebDataRpc + ?Sized>(h: &H, params: &Value) -> anyhow::Result<Value> {
    let p = json!({
        "id": str_param(params, "schemaId")?,
        "dictId": format!("{ID_PREFIX}{}", str_param(params, "name")?),
        "enabled": params.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
    });
    h.web_schema_set_dict_enabled(&p)
}

pub(super) fn voice_selection<H: WebDataRpc + ?Sized>(
    h: &H,
    params: &Value,
) -> anyhow::Result<Value> {
    let (_, ds, store) = target(h, params)?;
    anyhow::ensure!(ds == "pinyin", "语音校对使用拼音词库");
    Ok(serde_json::to_value(store.voice_dictionary_selection()?)?)
}

pub(super) fn set_voice_enabled<H: WebDataRpc + ?Sized>(
    h: &H,
    params: &Value,
) -> anyhow::Result<Value> {
    let (_, ds, store) = writable(h, params)?;
    anyhow::ensure!(ds == "pinyin", "语音校对使用拼音词库");
    let enabled = params
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow::anyhow!("enabled 须为布尔值"))?;
    let name = params
        .get("name")
        .map(|_| str_param(params, "name"))
        .transpose()?;
    store.set_voice_dictionary_enabled(name, enabled)?;
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use crate::WebDataRpc;
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::sync::Arc;
    use wind_config::Config;
    use wind_coordinator::Coordinator;
    use wind_coordinator::web_host::WebDataHost;
    use wind_store::Store;

    struct Fx {
        dir: PathBuf,
        ct: String,
        py: String,
        c: Arc<Coordinator>,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            if let Some(cache) = Config::cache_dir() {
                let _ = std::fs::remove_dir_all(cache.join(&self.ct));
                let _ = std::fs::remove_dir_all(cache.join(&self.py));
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// 码表方案 `ct`（工 a / 式 aa）与拼音方案 `py`（你好 ni hao）。
    fn fx(tag: &str) -> Fx {
        let pid = std::process::id();
        let (ct, py) = (
            format!("zz_wdudl_ct_{tag}_{pid}"),
            format!("zz_wdudl_py_{tag}_{pid}"),
        );
        let dir = std::env::temp_dir().join(format!("wind_wdudl_{tag}_{pid}"));
        let _ = std::fs::remove_dir_all(&dir);
        let s = dir.join("schemas");
        for (id, ty, dty, body) in [
            (
                &ct,
                "codetable",
                "rime_codetable",
                "工\ta\t100\n式\taa\t10\n",
            ),
            (
                &py,
                "pinyin",
                "rime_pinyin",
                "你好\tni hao\t100\n后\thou\t100\n",
            ),
        ] {
            std::fs::create_dir_all(s.join(id)).unwrap();
            std::fs::write(
                s.join(format!("{id}.schema.toml")),
                format!(
                    "[schema]\nid = \"{id}\"\nname = \"测\"\n[engine]\ntype = \"{ty}\"\n\
                     [engine.codetable]\nmax_code_length = 4\n\
                     [[dictionaries]]\nid = \"main\"\npath = \"{id}/main.dict.yaml\"\ntype = \"{dty}\"\ndefault = true\n"
                ),
            )
            .unwrap();
            std::fs::write(
                s.join(format!("{id}/main.dict.yaml")),
                format!("---\nname: main\ncolumns: [text, code, weight]\n...\n{body}"),
            )
            .unwrap();
        }
        let store = Arc::new(Store::open(dir.join("u.redb")).unwrap());
        let mut cfg = Config::default();
        cfg.schema.available = vec![ct.clone(), py.clone()];
        cfg.schema.active = ct.clone();
        let c = Coordinator::new_headless_with_store_override(
            cfg,
            Some(&dir),
            store,
            Some(dir.join("ov")),
        );
        Fx { dir, ct, py, c }
    }

    impl Fx {
        fn rpc(&self, m: &str, p: Value) -> anyhow::Result<Value> {
            self.c.web_data_rpc(m, &p)
        }
        fn texts(&self, id: &str, input: &str) -> Vec<String> {
            self.c
                .engine_mgr()
                .convert_with(id, input, 20)
                .candidates
                .into_iter()
                .map(|c| c.text)
                .collect()
        }
        fn root(&self) -> PathBuf {
            self.c.user_store().unwrap().user_text_dir().to_path_buf()
        }
    }

    /// 端到端：建分库 → 外部写入词 → 查到（同权排在系统库前）→ 关掉查不到 → 改文件 + reload 后新词可查。
    #[test]
    fn create_write_query_toggle_reload() {
        let f = fx("e2e");
        let ct = f.ct.clone();
        let r = f
            .rpc("userDicts.create", json!({"schemaId": ct, "name": "我的"}))
            .unwrap();
        let file = f.root().join(r["file"].as_str().unwrap());
        assert!(file.is_file(), "{r}");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str("a\t戈\t100\n");
        std::fs::write(&file, &text).unwrap();
        f.rpc("dict.reload", json!({"paths": [file.to_string_lossy()]}))
            .unwrap();
        assert_eq!(f.texts(&ct, "a")[..2], ["戈", "工"]);

        f.rpc(
            "userDicts.setEnabled",
            json!({"schemaId": ct, "name": "我的", "enabled": false}),
        )
        .unwrap();
        assert!(!f.texts(&ct, "a").contains(&"戈".to_string()));
        let l = f.rpc("userDicts.list", json!({"schemaId": ct})).unwrap();
        assert_eq!(l[0]["enabled"], false, "{l}");
        f.rpc(
            "schema.setDictEnabled",
            json!({"id": ct, "dictId": "user:我的", "enabled": true}),
        )
        .unwrap();
        assert_eq!(f.texts(&ct, "a")[0], "戈");
        let ov = f.dir.join("ov").join(format!("{ct}.toml"));
        assert!(
            !std::fs::read_to_string(&ov)
                .unwrap_or_default()
                .contains("user:"),
            "分库开关不进 schema_overrides"
        );

        text.push_str("b\t新词\t5\n");
        std::fs::write(&file, &text).unwrap();
        let r = f.rpc("dict.reload", json!({})).unwrap();
        assert!(
            r["reloaded"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("dicts:{ct}"))),
            "{r}"
        );
        assert_eq!(f.texts(&ct, "b"), ["新词"]);
    }

    #[test]
    fn list_entries_remove_and_paging() {
        let f = fx("entries");
        let ct = f.ct.clone();
        let tsv = f.dir.join("in.txt");
        use sha2::{Digest, Sha256};
        std::fs::write(&tsv, "jj\t甲\t3\nyy\t乙\t9\nbb\t丙\t1\n坏行\n").unwrap();
        let r = f
            .rpc(
                "userDicts.importAs",
                json!({"schemaId": ct, "name": "导入", "path": tsv.to_string_lossy(),
                        "sourceSha256": format!("{:x}", Sha256::digest(std::fs::read(&tsv).unwrap()))}),
            )
            .unwrap();
        assert_eq!(
            (r["imported"].clone(), r["format"].clone()),
            (json!(3), json!("tsv")),
            "{r}"
        );
        assert!(
            f.rpc(
                "userDicts.importAs",
                json!({"schemaId": ct, "name": "导入", "path": tsv.to_string_lossy(),
                        "sourceSha256": format!("{:x}", Sha256::digest(std::fs::read(&tsv).unwrap()))}),
            )
            .is_err(),
            "已存在"
        );
        assert_eq!(f.texts(&ct, "yy"), ["乙"], "导入后即可查");

        let l = f.rpc("userDicts.list", json!({"schemaId": ct})).unwrap();
        assert_eq!(
            l,
            json!([{"name": "导入", "label": "导入", "enabled": true, "entries": 3,
                    "file": format!("{ct}/dicts/导入.dict.yaml")}])
        );
        let page = |p: Value| {
            let mut p = p;
            p["schemaId"] = json!(ct);
            p["name"] = json!("导入");
            f.rpc("userDicts.entries", p).unwrap()
        };
        let r = page(json!({"offset": 0, "limit": 2, "sortBy": "weight", "sortOrder": "desc"}));
        assert_eq!(r["total"], 3);
        assert_eq!(
            r["items"][0],
            json!({"code": "yy", "text": "乙", "weight": 9, "enabled": true})
        );
        assert_eq!(r["items"].as_array().unwrap().len(), 2);
        assert_eq!(
            page(json!({"offset": 5, "limit": 2}))["items"],
            json!([]),
            "越界给空页"
        );
        assert_eq!(page(json!({"query": "甲"}))["items"][0]["text"], "甲");

        let r = f
            .rpc(
                "userDicts.removeEntry",
                json!({"schemaId": ct, "name": "导入", "code": "yy", "text": "乙"}),
            )
            .unwrap();
        assert_eq!(r["removed"], true);
        assert!(f.texts(&ct, "yy").is_empty(), "删词后失效重建");
        assert_eq!(page(json!({}))["total"], 2);
        assert!(
            f.rpc(
                "userDicts.entries",
                json!({"schemaId": ct, "name": "无", "offset": 0, "limit": 10}),
            )
            .is_err(),
            "不存在"
        );
    }

    #[test]
    fn library_import_binds_create_and_append_to_the_reviewed_source() {
        let f = fx("libhash");
        let path = f.dir.join("input.tsv");
        let target = json!({"schemaId": f.ct, "name": "人物"});
        let mut params = target.clone();
        params["path"] = json!(path);
        std::fs::write(&path, "a\t甲\t5\n").unwrap();
        let preview = f.rpc("dict.previewImport", params.clone()).unwrap();
        assert!(f.rpc("userDicts.importAs", params.clone()).is_err());
        params["sourceSha256"] = preview["sourceSha256"].clone();
        std::fs::write(&path, "b\t乙\t8\n").unwrap();
        assert!(f.rpc("userDicts.importAs", params.clone()).is_err());
        // Nothing was created, so a fresh import to that name must succeed.
        std::fs::write(&path, "a\t甲\t5\n").unwrap();
        f.rpc("userDicts.importAs", params.clone()).unwrap();
        let revision = || f.rpc("userDicts.revision", target.clone()).unwrap()["revision"].clone();
        let rev = revision();
        params["revision"] = rev.clone();
        std::fs::write(&path, "b\t乙\t8\n").unwrap();
        assert!(f.rpc("userDicts.appendImport", params.clone()).is_err());
        assert_eq!(revision(), rev);
        let mut preview_params = target.clone();
        preview_params["path"] = json!(path);
        params["sourceSha256"] = f.rpc("dict.previewImport", preview_params).unwrap()["sourceSha256"].clone();
        assert_eq!(f.rpc("userDicts.appendImport", params).unwrap()["imported"], 1);
        let result = f.rpc("userDicts.entries", target).unwrap();
        assert_eq!(result["total"], 2);
    }

    #[test]
    fn append_import_keeps_existing_rows_and_rejects_stale_or_missing_targets() {
        let f = fx("append");
        let target = json!({"schemaId": f.ct, "name": "小说"});
        f.rpc(
            "userDicts.importAs",
            json!({"schemaId":f.ct,"name":"小说","content":"a\t甲\t17\na\t乙\t8\n"}),
        )
        .unwrap();
        let revision = || f.rpc("userDicts.revision", target.clone()).unwrap()["revision"].clone();
        let old = revision();
        let mut p = json!({"schemaId":f.ct,"name":"小说","revision":old,
            "content":"a\t甲\t999\na\t丙\t13\na\t丙\t9\nb\t甲\t5\n"});
        let added = f.rpc("userDicts.appendImport", p.clone()).unwrap();
        assert_eq!(added["imported"], 2);
        assert_eq!(added["skipped"], 2);
        let list = f.rpc("userDicts.entries", target.clone()).unwrap();
        let rows = list["items"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        for (code, text, weight) in [
            ("a", "甲", 17),
            ("a", "乙", 8),
            ("a", "丙", 13),
            ("b", "甲", 5),
        ] {
            assert!(
                rows.iter()
                    .any(|r| r["code"] == code && r["text"] == text && r["weight"] == weight)
            );
        }
        assert!(f.rpc("userDicts.appendImport", p.clone()).is_err());
        p["revision"] = revision();
        assert_eq!(
            f.rpc("userDicts.appendImport", p.clone()).unwrap()["imported"],
            0
        );
        assert_eq!(p["revision"], revision());
        f.rpc("userDicts.delete", target.clone()).unwrap();
        assert!(f.rpc("userDicts.appendImport", p.clone()).is_err());
        f.rpc("userDicts.create", target.clone()).unwrap();
        assert!(f.rpc("userDicts.appendImport", p).is_err());
        assert_eq!(f.rpc("userDicts.entries", target).unwrap()["total"], 0);
    }

    #[test]
    fn move_entries_uses_saved_weights_and_rejects_stale_keys_as_a_batch() {
        let f = fx("move-keys");
        let words = [("沈砚", 10), ("沈燕", 33), ("沈妍", 7)];
        for (text, weight) in words {
            f.rpc(
                "dict.add",
                json!({"schemaId": f.py, "code":"shen yan", "text":text, "weight":weight}),
            )
            .unwrap();
        }
        for name in ["甲", "乙"] {
            f.rpc("userDicts.create", json!({"schemaId": f.py, "name":name}))
                .unwrap();
        }
        f.rpc("dict.editEntry", json!({"schemaId": f.py,
            "oldCode":"shen yan", "oldText":"沈砚", "code":"shen yan", "text":"沈砚", "weight":99
        })).unwrap();
        let request = json!({"schemaId":f.py, "from":null, "to":"甲",
            "entries":[{"code":"shen yan","text":"沈砚"}, {"code":"shen yan","text":"沈妍"}]});
        let main = || f.rpc("dict.listPaged", json!({"schemaId": f.py})).unwrap();
        let sub = |name| {
            f.rpc("userDicts.entries", json!({"schemaId": f.py, "name":name}))
                .unwrap()
        };
        let mut stale = request.clone();
        stale["entries"][1]["text"] = json!("旧名字");
        assert!(f.rpc("userDicts.moveEntries", stale).is_err());
        assert_eq!(main()["total"], 3);
        assert_eq!(sub("甲")["total"], 0);
        assert_eq!(
            f.rpc("userDicts.moveEntries", request.clone()).unwrap()["moved"],
            2
        );
        assert_eq!(main()["total"], 1);
        assert_eq!(main()["items"][0]["text"], "沈燕");
        for (from, to) in [("甲", Some("乙")), ("乙", None)] {
            let src = sub(from);
            assert!(
                src["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["code"] == "shen yan" && r["text"] == "沈砚" && r["weight"] == 99)
            );
            let mut req = request.clone();
            req["from"] = json!(from);
            req["to"] = json!(to);
            assert_eq!(f.rpc("userDicts.moveEntries", req).unwrap()["moved"], 2);
            assert_eq!(sub(from)["total"], 0);
        }
        assert_eq!(main()["total"], 3);
        assert!(
            main()["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["code"] == "shen yan" && r["text"] == "沈砚" && r["weight"] == 99)
        );
    }

    #[test]
    fn edit_keeps_equivalent_spelling_and_rejects_collisions_in_both_libraries() {
        let f = fx("edit-spelling");
        for lib in [None, Some("人物")] {
            let mut scope = json!({"schemaId": f.py});
            let (add, list) = if let Some(name) = lib {
                scope["name"] = json!(name);
                f.rpc("userDicts.create", scope.clone()).unwrap();
                ("userDicts.addEntry", "userDicts.entries")
            } else {
                ("dict.add", "dict.listPaged")
            };
            let word = |text: &str, weight: i32| {
                let mut p = scope.clone();
                p["code"] = json!("xue yao");
                p["text"] = json!(text);
                p["weight"] = json!(weight);
                p
            };
            f.rpc(add, word("薛瑶", 88)).unwrap();
            f.rpc(add, word("雪遥", 61)).unwrap();
            let mut query = scope.clone();
            query["query"] = json!(if lib.is_some() { "xve" } else { "xue" });
            assert_eq!(f.rpc(list, query).unwrap()["total"], 2, "{list}");
            let mut p = word("薛瑶", 12);
            p["oldCode"] = json!("xue yao");
            p["oldText"] = json!("薛瑶");
            p["code"] = json!(if lib.is_some() { "xveyao" } else { "xueyao" });
            f.rpc("dict.editEntry", p.clone()).unwrap();
            let mut stale = p.clone();
            stale["oldWeight"] = json!(88);
            stale["weight"] = json!(44);
            let err = f.rpc("dict.editEntry", stale).unwrap_err().to_string();
            assert!(err.contains("权重已变化"), "{err}");
            let rows = || {
                f.rpc(list, scope.clone()).unwrap()["items"]
                    .as_array()
                    .unwrap()
                    .clone()
            };
            assert_eq!(rows().len(), 2);
            assert!(
                rows()
                    .iter()
                    .any(|r| r["text"] == "薛瑶" && r["code"] == "xue yao" && r["weight"] == 12)
            );
            p["text"] = json!("雪遥");
            assert!(
                f.rpc("dict.editEntry", p.clone())
                    .unwrap_err()
                    .to_string()
                    .contains("已有")
            );
            assert!(
                rows()
                    .iter()
                    .any(|r| r["text"] == "雪遥" && r["weight"] == 61)
            );
            p["text"] = json!("雪瑶");
            f.rpc("dict.editEntry", p.clone()).unwrap();
            assert!(
                f.rpc("dict.editEntry", p).is_err(),
                "the original row is gone"
            );
            assert_eq!(rows().len(), 2);
            assert!(
                rows()
                    .iter()
                    .any(|r| r["text"] == "雪瑶" && r["weight"] == 12)
            );
        }
    }

    #[test]
    fn batch_delete_in_a_sublibrary_keeps_unselected_same_code() {
        let f = fx("batch_sublibrary");
        let schema = f.ct.clone();
        f.rpc(
            "userDicts.importAs",
            json!({"schemaId": schema, "name": "批量", "content": "jj\t甲\t3\njj\t乙\t9\njj\t丙\t1\n"}),
        ).unwrap();
        let deleted = f
            .rpc(
                "dict.removeSelected",
                json!({
                    "target": "userDicts.removeEntry", "schemaId": schema, "name": "批量",
                    "entries": [{"code": "jj", "text": "甲"}, {"code": "jj", "text": "丙"}]
                }),
            )
            .unwrap();
        assert_eq!(deleted, json!({"ok": true, "removed": 2}));
        assert_eq!(f.texts(&schema, "jj"), ["乙"]);
    }

    /// 界面加词 / 清空：改文件、失效重建；外部编辑中拒绝。
    #[test]
    fn add_entry_and_clear() {
        let f = fx("add");
        let ct = f.ct.clone();
        f.rpc("userDicts.create", json!({"schemaId": ct, "name": "我的"}))
            .unwrap();
        let add = |p: Value| {
            let mut p = p;
            p["schemaId"] = json!(ct);
            p["name"] = json!("我的");
            f.rpc("userDicts.addEntry", p)
        };
        assert_eq!(
            add(json!({"code": "a", "text": "戈", "weight": 100})).unwrap(),
            json!({"ok": true})
        );
        assert_eq!(f.texts(&ct, "a")[..2], ["戈", "工"], "加词后失效重建");
        add(json!({"code": "a", "text": "戈", "weight": 1})).unwrap();
        add(json!({"code": "b", "text": "新"})).unwrap();
        let e = f
            .rpc(
                "userDicts.entries",
                json!({"schemaId": ct, "name": "我的", "offset": 0, "limit": 10, "sortBy": "code"}),
            )
            .unwrap();
        assert_eq!(e["total"], 2);
        assert_eq!(e["items"][0]["weight"], 1, "{e}");
        assert!(add(json!({"code": "a\tb", "text": "x"})).is_err());
        for w in [json!("5"), json!(1.5), json!(1u64 << 40)] {
            assert!(
                add(json!({"code": "z", "text": "x", "weight": w})).is_err(),
                "{w}"
            );
        }
        assert!(add(json!({"code": "", "text": "x"})).is_err());

        f.rpc(
            "data.beginEdit",
            json!({"kind": "user_dict", "schemaId": ct, "name": "我的"}),
        )
        .unwrap();
        let err = add(json!({"code": "c", "text": "丙"}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("正在外部编辑"), "{err}");
        assert!(
            f.rpc("userDicts.clear", json!({"schemaId": ct, "name": "我的"}))
                .is_err()
        );
        f.rpc(
            "data.endEdit",
            json!({"kind": "user_dict", "schemaId": ct, "name": "我的"}),
        )
        .unwrap();

        let r = f
            .rpc("userDicts.clear", json!({"schemaId": ct, "name": "我的"}))
            .unwrap();
        assert_eq!(r, json!({"ok": true, "removed": 2}));
        assert_eq!(f.texts(&ct, "b"), Vec::<String>::new(), "清空后失效重建");
        assert_eq!(f.texts(&ct, "a")[0], "工");
    }

    /// 删除方案的全部用户数据：用户词、分库、方案覆盖都没了、引擎随之重建；拼音族共用数据拒绝。
    #[test]
    fn purge_schema_removes_user_data_and_refuses_shared() {
        let f = fx("purge");
        let ct = f.ct.clone();
        let store = f.c.user_store().cloned().unwrap();
        f.rpc("userDicts.create", json!({"schemaId": ct, "name": "我的"}))
            .unwrap();
        f.rpc(
            "userDicts.addEntry",
            json!({"schemaId": ct, "name": "我的", "code": "a", "text": "戈", "weight": 100}),
        )
        .unwrap();
        store.add_user_word(&ct, "aa", "域", 999, 0).unwrap();
        let ov = f.dir.join("ov").join(format!("{ct}.toml"));
        std::fs::create_dir_all(ov.parent().unwrap()).unwrap();
        std::fs::write(&ov, "[engine.codetable]\nmax_code_length = 4\n").unwrap();
        assert_eq!(f.texts(&ct, "a")[0], "戈");
        let r = f
            .rpc("userdata.purgeSchema", json!({"schemaId": ct}))
            .unwrap();
        let removed: Vec<String> = serde_json::from_value(r["removed"].clone()).unwrap();
        assert!(
            removed.contains(&format!("{ct}/dicts/我的.dict.yaml")),
            "{removed:?}"
        );
        assert!(
            removed.contains(&format!("schema_overrides/{ct}.toml")),
            "{removed:?}"
        );
        assert_eq!(r["ok"], true);
        assert!(!f.root().join(&ct).exists());
        assert!(!ov.exists());
        assert_eq!(f.texts(&ct, "a"), ["工", "式"], "{:?}", f.texts(&ct, "a"));

        // 第二个拼音方案与 py 共用 `pinyin` 数据
        let py2 = format!("{}_2", f.py);
        std::fs::write(
            f.dir.join("schemas").join(format!("{py2}.schema.toml")),
            format!("[schema]\nid = \"{py2}\"\nname = \"拼二\"\n[engine]\ntype = \"pinyin\"\n"),
        )
        .unwrap();
        let e = f
            .rpc("userdata.purgeSchema", json!({"schemaId": f.py}))
            .unwrap_err()
            .to_string();
        assert!(e.contains("共用数据，不能单独删除"), "{e}");
        if let Some(cache) = Config::cache_dir() {
            let _ = std::fs::remove_dir_all(cache.join(&py2));
        }
    }

    /// 混输把码表数据写进主方案的数据方案、拼音数据写进 `pinyin`：两头都不能单删；混输自身也不能删
    /// （数据不在它名下）。`data.locate {schemaId}` 的 purgeable / reason 与 purge 同一判据。
    #[test]
    fn purge_schema_guards_mixed_both_ways() {
        let f = fx("purge_mx");
        let (ct, py) = (f.ct.clone(), f.py.clone());
        let loc = |id: &str| f.rpc("data.locate", json!({"schemaId": id})).unwrap();
        assert_eq!(loc(&ct)["purgeable"], true, "{}", loc(&ct));
        assert!(loc(&ct).get("reason").is_none());

        let mx = format!("zz_wdudl_mx_purge_{}", std::process::id());
        std::fs::write(
            f.dir.join("schemas").join(format!("{mx}.schema.toml")),
            format!(
                "[schema]\nid = \"{mx}\"\nname = \"混\"\n[engine]\ntype = \"mixed\"\n\
                 [engine.mixed]\nprimary_schema = \"{ct}\"\nsecondary_schema = \"{py}\"\n"
            ),
        )
        .unwrap();
        let purge = |id: &str| {
            f.rpc("userdata.purgeSchema", json!({"schemaId": id}))
                .unwrap_err()
                .to_string()
        };
        for id in [&ct, &py] {
            let e = purge(id);
            assert!(e.contains("与「混」共用数据，不能单独删除"), "{id}: {e}");
            let l = loc(id);
            assert_eq!(l["purgeable"], false, "{l}");
            assert_eq!(l["reason"], e, "locate 与 purge 同一句");
        }
        let e = purge(&mx);
        assert_eq!(e, "混输方案的数据在「测」和拼音里，请在那里删除");
        assert_eq!(loc(&mx)["purgeable"], false);
        assert_eq!(loc(&mx)["reason"], e);
        if let Some(cache) = Config::cache_dir() {
            let _ = std::fs::remove_dir_all(cache.join(&mx));
        }
    }

    /// 保留目录（统计 / 字符分类 / .backup）与未安装的 id 不能拿来删。
    #[test]
    fn purge_schema_rejects_reserved_and_unknown() {
        let f = fx("purge_rsv");
        let stats = f.root().join("stats");
        std::fs::create_dir_all(&stats).unwrap();
        std::fs::write(stats.join("2026-10.toml"), "a = 1\n").unwrap();
        for id in ["stats", "Stats", "charsets", "CHARSETS", ".backup", "nope"] {
            assert!(
                f.rpc("userdata.purgeSchema", json!({"schemaId": id}))
                    .is_err(),
                "{id}"
            );
            assert_eq!(
                f.rpc("data.locate", json!({"schemaId": id}))
                    .map(|v| v["purgeable"].clone())
                    .unwrap_or(json!(false)),
                false,
                "{id}"
            );
        }
        assert!(stats.join("2026-10.toml").exists());
    }

    #[test]
    fn create_rename_delete_and_bad_names() {
        let f = fx("names");
        let ct = f.ct.clone();
        for bad in ["", "a/b", ".x", "a:b", "x."] {
            assert!(
                f.rpc("userDicts.create", json!({"schemaId": ct, "name": bad}))
                    .is_err(),
                "{bad:?}"
            );
        }
        f.rpc("userDicts.create", json!({"schemaId": ct, "name": "a"}))
            .unwrap();
        f.rpc("userDicts.create", json!({"schemaId": ct, "name": "b"}))
            .unwrap();
        assert!(
            f.rpc("userDicts.create", json!({"schemaId": ct, "name": "a"}))
                .is_err(),
            "重名"
        );
        f.rpc(
            "userDicts.setEnabled",
            json!({"schemaId": ct, "name": "a", "enabled": false}),
        )
        .unwrap();
        assert!(
            f.rpc(
                "userDicts.rename",
                json!({"schemaId": ct, "name": "a", "newName": "b"}),
            )
            .is_err(),
            "改成已有的名字"
        );
        f.rpc(
            "userDicts.rename",
            json!({"schemaId": ct, "name": "a", "newName": "甲 乙"}),
        )
        .unwrap();
        let l = f.rpc("userDicts.list", json!({"schemaId": ct})).unwrap();
        let names: Vec<(&str, &str, bool)> = l
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["name"].as_str().unwrap(),
                    v["label"].as_str().unwrap(),
                    v["enabled"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [("b", "b", true), ("甲 乙", "甲 乙", false)],
            "开关随改名"
        );
        f.rpc("userDicts.delete", json!({"schemaId": ct, "name": "甲 乙"}))
            .unwrap();
        assert!(
            f.rpc("userDicts.delete", json!({"schemaId": ct, "name": "甲 乙"}))
                .is_err()
        );
        assert_eq!(
            f.rpc("userDicts.list", json!({"schemaId": ct}))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(
            f.rpc("userDicts.list", json!({"schemaId": "不存在的方案"}))
                .is_err()
        );
    }

    /// 拼音族折叠到 `pinyin`；开关按方案 id 记。
    #[test]
    fn pinyin_libs_fold_and_switch_per_schema() {
        let f = fx("py");
        let py = f.py.clone();
        let tsv = "hou ji bo fa\t厚积薄发\t5\n";
        let r = f
            .rpc(
                "userDicts.importAs",
                json!({"schemaId": py, "name": "成语", "content": tsv}),
            )
            .unwrap();
        assert_eq!(r["imported"], 1, "{r}");
        assert!(f.root().join("pinyin/dicts/成语.dict.yaml").is_file());
        let l = f.rpc("userDicts.list", json!({"schemaId": py})).unwrap();
        assert_eq!(l[0]["file"], "pinyin/dicts/成语.dict.yaml");
        assert_eq!(f.texts(&py, "houjibofa")[0], "厚积薄发");
        let e = f
            .rpc(
                "userDicts.entries",
                json!({"schemaId": py, "name": "成语", "offset": 0, "limit": 10}),
            )
            .unwrap();
        assert_eq!(e["items"][0]["code"], "hou ji bo fa");
        f.rpc(
            "userDicts.setEnabled",
            json!({"schemaId": py, "name": "成语", "enabled": false}),
        )
        .unwrap();
        assert!(!f.texts(&py, "houjibofa").contains(&"厚积薄发".to_string()));
        let meta = std::fs::read_to_string(f.root().join("pinyin/dicts.toml")).unwrap();
        assert!(meta.contains(&format!("[schemas.{py}]")), "{meta}");
    }

    /// 删分库时文件已删、后面改开关文件失败：照样失效，引擎不能拿着已删文件的旧数据。
    #[test]
    fn delete_invalidates_even_when_switch_file_fails() {
        let f = fx("del_fail");
        let ct = f.ct.clone();
        f.rpc(
            "userDicts.importAs",
            json!({"schemaId": ct, "name": "删", "content": "zz\t自造\t1\n"}),
        )
        .unwrap();
        assert_eq!(f.texts(&ct, "zz"), ["自造"]);
        // 开关文件读不了（是个目录）
        std::fs::create_dir_all(f.root().join(&ct).join("dicts.toml")).unwrap();
        assert!(
            f.rpc("userDicts.delete", json!({"schemaId": ct, "name": "删"}))
                .is_err()
        );
        assert!(!f.root().join(&ct).join("dicts/删.dict.yaml").exists());
        assert!(f.texts(&ct, "zz").is_empty(), "{:?}", f.texts(&ct, "zz"));
    }

    /// 备份还原把分库写回后，用到它的方案失效重建（还原出的词立即可查）。
    #[test]
    fn restore_brings_libs_back_and_rebuilds() {
        let f = fx("restore");
        let ct = f.ct.clone();
        f.rpc(
            "userDicts.importAs",
            json!({"schemaId": ct, "name": "备", "content": "zz\t自造\t1\n"}),
        )
        .unwrap();
        let pkg = f.dir.join("b.zip");
        f.rpc("backup.create", json!({"path": pkg.to_string_lossy()}))
            .unwrap();
        f.rpc("userDicts.delete", json!({"schemaId": ct, "name": "备"}))
            .unwrap();
        assert!(f.texts(&ct, "zz").is_empty());
        f.rpc(
            "backup.restore",
            json!({"path": pkg.to_string_lossy(), "sections": ["dict"], "strategy": "merge"}),
        )
        .unwrap();
        assert_eq!(f.texts(&ct, "zz"), ["自造"]);
    }
}
