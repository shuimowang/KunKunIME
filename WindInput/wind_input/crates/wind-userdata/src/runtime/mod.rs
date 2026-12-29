//! 运行时领域 API（设计 §6 的 temp / draft / freq / assoc 四张表在引擎上的替身）。
//!
//! 语义逐条照 `wind-store` 的同名函数（`temp_words.rs` / `draft_words.rs` / `freq.rs` /
//! `assoc_history.rs`），时间单位同为 unix 秒。按键路径上的单条写入走 `apply_batch`；清空、
//! 导入、草稿过期 / 淘汰这类批量操作走 `fold_with`（§3.8）。本模块不依赖 `wind-store`。

mod draft;
mod freq;
mod temp;
mod user;

pub use draft::draft_alive;
pub use freq::FreqRec;
pub use temp::{TEMP_WORD_MAX_WEIGHT, TempWord};
pub use user::{RowEffect, USER_CODE_MAX_CHARS, USER_TEXT_MAX_CHARS, UserImportCounts, UserWord};

use crate::engine::UserData;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// 一次导入涉及的完整集合。空字段表示保留该分段。
#[derive(Default)]
pub struct DictionaryReplacement {
    pub user: Vec<UserWord>,
    pub temp: Vec<TempWord>,
    pub freq: Vec<(String, String, FreqRec)>,
    pub shadow: Option<(
        Arc<crate::text::table::TextTable>,
        crate::text::table::TableImport,
    )>,
}

pub struct Runtime {
    ud: Arc<UserData>,
    words_gen: Mutex<HashMap<String, u64>>,
    count_gen: AtomicU64,
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Runtime {
    pub fn new(ud: Arc<UserData>) -> Runtime {
        Runtime {
            ud,
            words_gen: Mutex::new(HashMap::new()),
            count_gen: AtomicU64::new(0),
        }
    }

    pub fn data(&self) -> &Arc<UserData> {
        &self.ud
    }

    pub fn replace_dictionary(
        &self,
        schema: &str,
        input: DictionaryReplacement,
    ) -> anyhow::Result<UserImportCounts> {
        self.import_dictionary(schema, input, true)
    }

    pub fn import_dictionary(
        &self,
        schema: &str,
        input: DictionaryReplacement,
        replace: bool,
    ) -> anyhow::Result<UserImportCounts> {
        use crate::engine::ImportRows;
        use crate::record::Target;
        let mut counts = UserImportCounts::default();
        let mut tables = Vec::new();
        if !input.user.is_empty() {
            let (rows, stats) = Self::replacement_user_rows(&input.user)?;
            let plan = if replace {
                counts = stats;
                ImportRows::Replace(rows)
            } else {
                ImportRows::MergeWords {
                    rows,
                    classify: Box::new(|base| {
                        let effects = Self::classify_against(&input.user, |code, text| {
                            base.binary_search_by(|e| {
                                (e.code.as_str(), e.text.as_str()).cmp(&(code, text))
                            })
                            .ok()
                            .map(|i| (base[i].weight, base[i].boundary))
                        });
                        for effect in effects {
                            counts.add(effect);
                        }
                    }),
                }
            };
            tables.push((Target::User, plan));
        }
        if !input.temp.is_empty() {
            let merge = |base| Self::merged_temp_rows(base, &input.temp);
            let plan = if replace {
                ImportRows::Replace(merge(vec![]))
            } else {
                ImportRows::MergeTable(Box::new(merge))
            };
            tables.push((Target::Temp, plan));
        }
        if !input.freq.is_empty() {
            let merge = |base| Self::merged_freq_rows(base, &input.freq);
            let plan = if replace {
                ImportRows::Replace(merge(vec![]))
            } else {
                ImportRows::MergeTable(Box::new(merge))
            };
            tables.push((Target::Freq, plan));
        }
        self.ud.commit_import(schema, tables, input.shadow)?;
        if !input.user.is_empty() || !input.temp.is_empty() {
            self.bump_words(schema);
        }
        Ok(counts)
    }

    /// 设置页的批量删除走一次文本提交；只有用户词和临时词影响候选索引代次。
    pub fn remove_selected(
        &self,
        target: crate::record::Target,
        schema: &str,
        keys: &[(&str, &str)],
    ) -> anyhow::Result<usize> {
        use crate::record::Target;
        let removed = self.ud.remove_selected(target, schema, keys)?;
        if removed != 0 && matches!(target, Target::User | Target::Temp) {
            self.bump_words(schema);
        }
        Ok(removed)
    }

    /// 临时词「结构」代次（新增 / 删除 / 清空 / 导入 / 淘汰到 / 草稿转正）。进程内计数，重启归零。
    pub fn words_gen(&self, schema: &str) -> u64 {
        self.words_gen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(schema)
            .copied()
            .unwrap_or(0)
    }

    /// 临时词 count+1 的代次（不分方案，同 `Store::bump_words_count_gen`）。
    pub fn count_gen(&self) -> u64 {
        self.count_gen.load(Ordering::Acquire)
    }

    pub(crate) fn bump_words(&self, schema: &str) {
        *self
            .words_gen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(schema.to_string())
            .or_insert(0) += 1;
    }

    pub(crate) fn bump_count(&self) {
        self.count_gen.fetch_add(1, Ordering::AcqRel);
    }

    /// 有任何运行时数据的数据方案（备份按它逐个导出）。
    pub fn schemas(&self) -> BTreeSet<String> {
        self.ud.keys().into_iter().map(|(_, s)| s).collect()
    }
}
