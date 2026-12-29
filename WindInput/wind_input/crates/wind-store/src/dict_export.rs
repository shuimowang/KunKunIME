//! 词库多段导入导出编排（用户词库 / 临时词库 / 词频 / 候选调整）。
//!
//! 把 store 各数据域原语组合成「一个 .wdict 文件多段、按类型可选」的导入导出，对齐旧 Go
//! wind_dict 一文件多段的形态。段与引擎类型的适用关系（码表四段 / 混输仅候选调整 /
//! 拼音三段）由调用方（RPC / UI）决定，本模块只按传入的 sections 处理。

use crate::store::Store;
use crate::user_words::WordsImportCounts;
use crate::wdict::{self, DictWdict, FreqIo, WordIo};

/// 词库数据段类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictSection {
    /// 用户词库
    UserWords,
    /// 临时词库
    TempWords,
    /// 词频
    Freq,
    /// 候选调整（shadow）
    Shadow,
}

impl DictSection {
    /// RPC/UI 稳定标识（camelCase）。
    pub fn key(&self) -> &'static str {
        match self {
            DictSection::UserWords => "userWords",
            DictSection::TempWords => "tempWords",
            DictSection::Freq => "freq",
            DictSection::Shadow => "shadow",
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::UserWords => "用户词库",
            Self::TempWords => "临时词库",
            Self::Freq => "词频",
            Self::Shadow => "候选调整",
        }
    }

    /// wdict 段标签（`--- !<tag>`）。
    pub fn tag(&self) -> &'static str {
        match self {
            DictSection::UserWords => "words",
            DictSection::TempWords => "temp_words",
            DictSection::Freq => "freq",
            DictSection::Shadow => "shadow",
        }
    }

    /// 从 RPC key / wdict 段名解析（宽松：兼容多种写法）。
    pub fn from_key(k: &str) -> Option<Self> {
        match k {
            "userWords" | "words" | "user_words" => Some(DictSection::UserWords),
            "tempWords" | "temp_words" => Some(DictSection::TempWords),
            "freq" => Some(DictSection::Freq),
            "shadow" => Some(DictSection::Shadow),
            _ => None,
        }
    }
}

/// 单段导入结果（供 RPC 序列化）。
#[derive(Debug, Clone, Default)]
pub struct SectionImport {
    pub key: &'static str,
    /// 用户词库分类计数（仅 UserWords）。
    pub words: Option<WordsImportCounts>,
    /// 其余段的导入条数。
    pub imported: usize,
    pub skipped: usize,
}

/// 多段导入结果。
#[derive(Debug, Clone, Default)]
pub struct DictImportReport {
    pub sections: Vec<SectionImport>,
}

/// 先完成整份导入的解析和准入检查，再开始写入，不能边清旧段边解析下一段。
enum ImportRows {
    User(Vec<WordIo>),
    Temp(Vec<WordIo>),
    Freq(Vec<FreqIo>),
    Shadow(Vec<wdict::ShadowActionIo>),
}

impl ImportRows {
    fn len(&self) -> usize {
        match self {
            Self::User(v) | Self::Temp(v) => v.len(),
            Self::Freq(v) => v.len(),
            Self::Shadow(v) => v.len(),
        }
    }
}

impl Store {
    /// 词频记录的导出编码：查用户词 / 临时词表补出音节边界，渲染成带空格的音节码。
    ///
    /// 词频表是唯一不带 boundary 的持久层（value 仅 `count + last_used`），边界只能反查。
    /// **store 层查不到系统词典**（那需要 engine），故系统词的词频记录保持扁平码——
    /// 设置页列表另有一条经引擎的反查路径（`Coordinator::freq_display_code`）覆盖得更全。
    ///
    /// 查不到即原样返回，不猜。
    fn spaced_freq_code(&self, schema: &str, code: &str, text: &str) -> String {
        let pick = |recs: Vec<crate::user_words::UserWordRecord>| {
            recs.into_iter()
                .find(|w| w.text == text)
                .map(|w| w.boundary)
                .filter(|b| *b != 0)
        };
        let b = self
            .get_user_words(schema, code)
            .ok()
            .and_then(pick)
            .or_else(|| self.get_temp_words(schema, code).ok().and_then(pick))
            .unwrap_or(0);
        crate::wdict::join_code_by_boundary(code, b)
    }

    /// 导出所选数据段为单个多段 wdict 文本。缺数据的段仍会写出（空段），保证文件自描述。
    /// `engine_type` 写入头部供导入时校验（防跨引擎类型误导）；调用方（RPC）解析后传入。
    pub fn export_dict_sections_wdict(
        &self,
        schema: &str,
        sections: &[DictSection],
        exported_at: &str,
        engine_type: &str,
    ) -> anyhow::Result<String> {
        let mut d = DictWdict::default();
        for sec in sections {
            match sec {
                DictSection::UserWords => d.words = Some(self.collect_user_word_rows(schema)?),
                DictSection::TempWords => {
                    let recs = self.search_temp_words_prefix(schema, "", 0)?;
                    d.temp_words = Some(
                        recs.into_iter()
                            // 带空格的音节码，与 collect_user_word_rows 同款（导入端
                            // import_temp_word_rows 会拆回 flat + 边界）。
                            .map(|r| WordIo {
                                code: wdict::join_code_by_boundary(&r.code, r.boundary),
                                text: r.text,
                                weight: r.weight,
                                count: r.count,
                                boundary: None,
                            })
                            .collect(),
                    );
                }
                DictSection::Freq => {
                    let (rows, _total) = self.list_freq_paged(schema, "", 0, 0)?;
                    d.freq = Some(
                        rows.into_iter()
                            .map(|(code, text, rec)| FreqIo {
                                // 与 words / temp_words 两段同形，输出带空格的音节码。
                                // 词频表自己不存 boundary，只能反查——这里只查得到用户词与
                                // 临时词（store 层没有系统词典），系统词的记录保持扁平。
                                // 对功能无影响：导入端会拆回扁平 key，词频表也不存边界；
                                // 带空格纯为文件可读性与三段格式一致。
                                code: self.spaced_freq_code(schema, &code, &text),
                                text,
                                count: rec.count,
                                last_used: rec.last_used,
                            })
                            .collect(),
                    );
                }
                DictSection::Shadow => d.shadow = Some(self.export_shadow_actions(schema)?),
            }
        }
        Ok(wdict::export_dict_sections(
            &d,
            exported_at,
            schema,
            engine_type,
        ))
    }

    /// 从多段 wdict 文本导入所选数据段。**只处理文件中实际存在的段**（防 replace 误清空
    /// 文件未携带的段）。替换时仅写入有有效记录的段，绝不把空段作为清空指令。
    ///
    /// `contract` 是**词条准入闸口**：解析之后、落库之前，对 `words` 与 `temp_words` 两段
    /// 的行做过滤与补齐（拼音词条的音节边界求解在此发生）。
    ///
    /// ★ 为什么是注入而不是在本层实现：准入判据要跑引擎的求解链，而 `wind-store` 拿不到
    /// `engine_mgr`（同 `CodePolicy` 的理由）。本层只负责「少了几行」，不关心为什么少。
    /// 被闸口丢掉的行计入该段的 `skipped`，`imported` 取闸口之后的条数。
    ///
    /// ⚠️ `freq` 段**有意不过闸**：词频表按既定决策不带 boundary 字段，且它的 code 来自
    /// 用户既有词条、不是新入库的词。`shadow` 段不是词条。
    pub fn import_dict_sections_wdict(
        &self,
        schema: &str,
        text: &str,
        sections: &[DictSection],
        replace: bool,
        contract: &mut dyn FnMut(DictSection, Vec<wdict::WordIo>) -> Vec<wdict::WordIo>,
    ) -> anyhow::Result<DictImportReport> {
        let present = wdict::sections_present(text);
        let has = |tag: &str| present.iter().any(|t| t == tag);
        use wind_userdata::record::Target;

        let mut pending = Vec::new();
        for sec in sections {
            if !has(sec.tag()) || pending.iter().any(|(key, _, _)| key == sec) {
                continue;
            }
            let (records, skipped) = match sec {
                DictSection::UserWords | DictSection::TempWords => {
                    let (rows, skipped) = match sec {
                        DictSection::UserWords => wdict::parse_words_wdict(text),
                        _ => wdict::parse_temp_words_wdict(text),
                    }
                    .map_err(|e| anyhow::anyhow!(e))?;
                    let parsed = rows.len();
                    let rows = contract(*sec, rows);
                    let skipped = skipped + parsed.saturating_sub(rows.len());
                    if replace {
                        for row in &rows {
                            let (code, _) = wdict::split_spaced_code(&row.code);
                            anyhow::ensure!(
                                !code.is_empty() && !row.text.is_empty(),
                                "编码或词条为空，已取消替换"
                            );
                            anyhow::ensure!(
                                code.chars().count() <= wind_userdata::runtime::USER_CODE_MAX_CHARS
                                    && row.text.chars().count()
                                        <= wind_userdata::runtime::USER_TEXT_MAX_CHARS,
                                "编码或词条过长，已取消替换"
                            );
                        }
                    }
                    let records = match sec {
                        DictSection::UserWords => ImportRows::User(rows),
                        _ => ImportRows::Temp(rows),
                    };
                    (records, skipped)
                }
                DictSection::Freq => {
                    let (rows, skipped) =
                        wdict::parse_freq_wdict(text).map_err(|e| anyhow::anyhow!(e))?;
                    (ImportRows::Freq(rows), skipped)
                }
                DictSection::Shadow => {
                    let (rows, skipped) =
                        wdict::parse_shadow_wdict(text).map_err(|e| anyhow::anyhow!(e))?;
                    (ImportRows::Shadow(rows), skipped)
                }
            };
            if replace && records.len() == 0 {
                // 导出器会为没有内容的类型写一个空段。这样的段既不阻止其它
                // 非空段还原，也不清掉本地数据。若有行但全被拒，提示用户纠正后再试。
                anyhow::ensure!(
                    skipped == 0,
                    "「{}」没有可导入的有效记录，已取消替换",
                    sec.label()
                );
                continue;
            }
            pending.push((*sec, records, skipped));
        }

        anyhow::ensure!(
            !replace || !pending.is_empty(),
            "没有可导入的有效记录，已取消替换"
        );
        let mut rep = DictImportReport::default();
        let mut replacement = wind_userdata::runtime::DictionaryReplacement::default();
        for (sec, records, skipped) in pending {
            let mut outcome = SectionImport {
                key: sec.key(),
                imported: records.len(),
                skipped,
                ..Default::default()
            };
            if records.len() == 0 {
                if sec == DictSection::UserWords {
                    outcome.words = Some(WordsImportCounts::default());
                }
                rep.sections.push(outcome);
                continue;
            }
            match records {
                ImportRows::User(rows) => {
                    self.check_words_not_held(schema)?;
                    self.ensure_user_text(schema);
                    replacement.user = crate::user_words::user_rows(&rows);
                }
                ImportRows::Temp(rows) => {
                    self.check_learned_not_held(Target::Temp, schema)?;
                    replacement.temp = Self::temp_rows(&rows);
                }
                ImportRows::Freq(rows) => {
                    // 词频文件不含联想历史，保留用户尚未备份的联想记录。
                    self.check_learned_not_held(Target::Freq, schema)?;
                    replacement.freq = Self::freq_rows(&rows);
                }
                ImportRows::Shadow(rows) => {
                    let table = self.shadow_table(schema)?;
                    self.check_not_editing(table.path())?;
                    replacement.shadow = Some((table, Self::shadow_import(rows, replace)?));
                }
            }
            rep.sections.push(outcome);
        }
        if rep.sections.iter().any(|section| section.imported > 0) {
            let words_changed = !replacement.user.is_empty() || !replacement.temp.is_empty();
            let counts = self
                .runtime()
                .import_dictionary(schema, replacement, replace)?;
            if words_changed {
                self.bump_words_gen(schema);
            }
            if let Some(words) = rep
                .sections
                .iter_mut()
                .find(|s| s.key == DictSection::UserWords.key())
            {
                words.words = Some(WordsImportCounts {
                    added: counts.added,
                    updated: counts.updated,
                    unchanged: counts.unchanged,
                });
            }
        }
        Ok(rep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 恒等闸口：本模块的用例测的是多段编排（段的存在性、replace 清空、计数），
    /// 准入判据要引擎、属 `wind-webdata` 的测试范围。
    fn pass_through(_sec: DictSection, rows: Vec<WordIo>) -> Vec<WordIo> {
        rows
    }

    /// 准入闸口作用于 **words 与 temp_words 两段**，被丢掉的行如实进 `skipped`、
    /// 不进 `imported`。
    ///
    /// ★ 为什么这条测试有必要：闸口是**注入**的，接错段或漏接一段都不会有任何编译错误
    /// 或运行时报错——表现是「导入成功，但那批词悄悄进去了」。临时词那段尤其容易漏：
    /// 它会随 `promote_temp_word` 晋升成用户词，是绕过不变量的一条现成后门。
    #[test]
    fn contract_gates_both_word_sections_and_is_counted_as_skipped() {
        let path = tmp("wind_dict_contract_gate.redb");
        let s = Store::open(&path).unwrap();
        s.add_user_word("wb", "a", "好", 100, 0).unwrap();
        s.add_user_word("wb", "b", "坏", 100, 0).unwrap();
        s.learn_temp_word("wb", "c", "好", 50, 0).unwrap();
        s.learn_temp_word("wb", "d", "坏", 50, 0).unwrap();

        let all = [DictSection::UserWords, DictSection::TempWords];
        let text = s
            .export_dict_sections_wdict("wb", &all, "2026-08-22T00:00:00+08:00", "codetable")
            .unwrap();

        let path2 = tmp("wind_dict_contract_gate2.redb");
        let s2 = Store::open(&path2).unwrap();
        let mut seen: Vec<&'static str> = Vec::new();
        let rep = s2
            .import_dict_sections_wdict("wb", &text, &all, false, &mut |sec, rows| {
                seen.push(sec.key());
                rows.into_iter().filter(|r| r.text != "坏").collect()
            })
            .unwrap();

        assert_eq!(
            seen,
            vec!["userWords", "tempWords"],
            "两段都必须过闸，且闸口要知道自己在处理哪一段"
        );
        let uw = rep.sections.iter().find(|s| s.key == "userWords").unwrap();
        assert_eq!(uw.imported, 1, "imported 取闸口之后的条数");
        assert_eq!(uw.skipped, 1, "被闸口丢掉的行必须进 skipped");
        let tw = rep.sections.iter().find(|s| s.key == "tempWords").unwrap();
        assert_eq!(tw.imported, 1);
        assert_eq!(tw.skipped, 1);

        // 落库端的真凭据：被丢的词一条都不能在库里。
        assert!(
            s2.get_user_words("wb", "b").unwrap().is_empty(),
            "坏 不该入库"
        );
        assert!(s2.get_temp_words("wb", "d").unwrap().is_empty());
        assert_eq!(
            s2.get_user_words("wb", "a").unwrap().len(),
            1,
            "放行的照常入库"
        );
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&p);
        p
    }

    fn word(code: &str, text: &str, weight: i32) -> WordIo {
        WordIo {
            code: code.into(),
            text: text.into(),
            weight,
            ..Default::default()
        }
    }

    #[test]
    fn replace_guards_empty_invalid_and_repeated_keys() {
        let path = tmp("wind_dict_replace_guards.redb");
        let s = Store::open(&path).unwrap();
        s.import_user_words("wb", &[word("a", "甲", 88), word("a", "乙", 40)])
            .unwrap();
        let target = s.user_text_path("wb");
        let original = std::fs::read(&target).unwrap();
        for invalid in [
            vec![],
            vec![word("b", "新", 30), word("c", &"丙".repeat(10001), 10)],
            vec![word("  ", "空码", 15)],
        ] {
            assert!(s.replace_user_words("wb", &invalid).is_err());
            assert_eq!(std::fs::read(&target).unwrap(), original);
            assert_eq!(s.count_user_words("wb").unwrap(), 2);
        }
        let rows = [
            word("b", "丁", 14),
            word("b", "丙", 16),
            word("b", "丁", 16),
        ];
        let counts = s.replace_user_words("wb", &rows).unwrap();
        assert_eq!((counts.added, counts.updated), (2, 1));
        assert!(s.get_user_words("wb", "a").unwrap().is_empty());
        let mut new_rows = s.get_user_words("wb", "b").unwrap();
        new_rows.sort_by_key(|row| row.order);
        assert_eq!(new_rows.len(), 2);
        assert_eq!(new_rows[0].text, "丁");
        assert_eq!(new_rows[0].weight, 16);
        assert_eq!(new_rows[1].text, "丙");
    }

    #[test]
    fn replace_validates_later_sections_before_writing_any_section() {
        let path = tmp("wind_dict_replace_sections.redb");
        let s = Store::open(&path).unwrap();
        s.import_user_words("wb", &[word("a", "甲", 100)]).unwrap();
        s.learn_temp_word("wb", "b", "乙", 50, 0).unwrap();
        let d = DictWdict {
            words: Some(vec![word("c", "丙", 60)]),
            temp_words: Some(vec![word("d", "丁", 81)]),
            freq: Some(vec![]),
            ..Default::default()
        };
        let content = wdict::export_dict_sections(&d, "t", "wb", "codetable");
        let sections = [
            DictSection::UserWords,
            DictSection::TempWords,
            DictSection::Freq,
        ];
        let mut reject = |sec: DictSection, rows: Vec<WordIo>| {
            if sec == DictSection::TempWords {
                vec![]
            } else {
                rows
            }
        };
        assert!(
            s.import_dict_sections_wdict("wb", &content, &sections, true, &mut reject)
                .is_err()
        );
        assert_eq!(s.get_user_words("wb", "a").unwrap().len(), 1);
        assert_eq!(s.get_temp_words("wb", "b").unwrap().len(), 1);
        s.record_freq("wb", "a", "甲").unwrap();
        let report = s
            .import_dict_sections_wdict("wb", &content, &sections, true, &mut pass_through)
            .unwrap();
        assert_eq!(report.sections.len(), 2, "空段不清空已有记录");
        assert!(s.get_freq("wb", "a", "甲").unwrap().is_some());
        assert!(s.get_user_words("wb", "a").unwrap().is_empty());
        assert!(s.get_temp_words("wb", "b").unwrap().is_empty());
        assert_eq!(s.get_user_words("wb", "c").unwrap().len(), 1);
        assert_eq!(s.get_temp_words("wb", "d").unwrap().len(), 1);
    }

    #[test]
    fn replace_with_partial_rejection_keeps_all_accepted_homophones_and_new_weights() {
        let path = tmp("wind_dict_replace_mix.redb");
        let s = Store::open(&path).unwrap();
        s.import_user_words(
            "pinyin",
            &[word("shen yan", "沈砚", 999), word("shen yan", "沈彦", 88)],
        )
        .unwrap();
        let text = wdict::export_words_wdict(
            &[
                word("shen yan", "沈砚", 12),
                word("wgkq", "工", 20),
                word("shen yan", "沈言", 23),
            ],
            "t",
        );
        let report = s
            .import_dict_sections_wdict(
                "pinyin",
                &text,
                &[DictSection::UserWords],
                true,
                &mut |_, rows| rows.into_iter().filter(|r| r.code != "wgkq").collect(),
            )
            .unwrap();
        let section = &report.sections[0];
        assert_eq!((section.imported, section.skipped), (2, 1));
        assert_eq!(s.count_user_words("pinyin").unwrap(), 2);
        let mut actual = s.get_user_words("pinyin", "shenyan").unwrap();
        actual.sort_by_key(|r| r.order);
        assert_eq!(
            actual
                .iter()
                .map(|r| (r.text.as_str(), r.weight))
                .collect::<Vec<_>>(),
            [("沈砚", 12), ("沈言", 23)]
        );
    }

    #[test]
    fn replace_empty_wdict_does_not_clear_any_section() {
        let path = tmp("wind_dict_replace_empty.redb");
        let s = Store::open(&path).unwrap();
        s.import_user_words("wb", &[word("x", "旧", 99)]).unwrap();
        s.learn_temp_word("wb", "m", "临时", 80, 0).unwrap();
        s.pin_shadow("wb", "n", "固定", None, 3).unwrap();
        s.record_freq("wb", "f", "原词").unwrap();
        let sections = [
            DictSection::UserWords,
            DictSection::TempWords,
            DictSection::Freq,
            DictSection::Shadow,
        ];
        let before = s
            .export_dict_sections_wdict("wb", &sections, "now", "codetable")
            .unwrap();
        let empty = DictWdict {
            words: Some(vec![]),
            temp_words: Some(vec![]),
            freq: Some(vec![]),
            shadow: Some(vec![]),
        };
        let text = wdict::export_dict_sections(&empty, "t", "wb", "codetable");
        assert!(
            s.import_dict_sections_wdict("wb", &text, &sections, true, &mut pass_through)
                .is_err()
        );
        assert_eq!(
            before,
            s.export_dict_sections_wdict("wb", &sections, "now", "codetable")
                .unwrap()
        );
    }

    #[test]
    fn replace_wdict_writes_each_selected_section_once() {
        use std::sync::{Arc, Mutex};
        let path = tmp("wind_dict_replace_only_once.redb");
        let s = Store::open(&path).unwrap();
        let sections = [
            DictSection::UserWords,
            DictSection::TempWords,
            DictSection::Freq,
            DictSection::Shadow,
        ];
        s.import_user_words("wb", &[word("x", "主", 99)]).unwrap();
        s.learn_temp_word("wb", "m", "临时", 80, 0).unwrap();
        s.pin_shadow("wb", "n", "固定", None, 3).unwrap();
        s.record_freq("wb", "f", "原词").unwrap();
        let text = s
            .export_dict_sections_wdict("wb", &sections, "t", "codetable")
            .unwrap();
        let thread = std::thread::current().id();
        let paths = Arc::new(Mutex::new(Vec::new()));
        let writes = paths.clone();
        let _guard =
            wind_userdata::text::fold::add_before_rename_path_hook(Box::new(move |path| {
                if std::thread::current().id() == thread {
                    writes
                        .lock()
                        .unwrap()
                        .push(path.file_name().unwrap().to_str().unwrap().to_owned());
                }
            }));
        let result = s
            .import_dict_sections_wdict("wb", &text, &sections, true, &mut pass_through)
            .unwrap();
        assert_eq!(result.sections.len(), 4);
        let paths = paths.lock().unwrap();
        assert_eq!(paths.len(), 4, "每个目标应只提交一次：{paths:?}");
        assert_eq!(
            *paths,
            [
                "user.dict.yaml",
                "temp.dict.yaml",
                "freq.table.yaml",
                "shadow.dict.yaml"
            ]
        );
        assert_eq!(
            s.export_dict_sections_wdict("wb", &sections, "t", "codetable")
                .unwrap(),
            text
        );
    }

    #[test]
    fn replace_wdict_late_shadow_conflict_reverts_previous_files_and_keeps_journal() {
        late_conflict("wind_dict_late_conflict.redb", true);
    }

    #[test]
    fn merge_wdict_late_shadow_conflict_reverts_previous_files_and_keeps_journal() {
        late_conflict("wind_dict_late_merge_conflict.redb", false);
    }

    fn late_conflict(name: &str, replace: bool) {
        let path = tmp(name);
        let s = Store::open(&path).unwrap();
        let sections = [
            DictSection::UserWords,
            DictSection::TempWords,
            DictSection::Freq,
            DictSection::Shadow,
        ];
        s.import_user_words("wb", &[word("a", "甲", 19)]).unwrap();
        s.learn_temp_word("wb", "b", "乙", 80, 0).unwrap();
        s.record_freq("wb", "c", "丙").unwrap();
        s.pin_shadow("wb", "d", "丁", None, 3).unwrap();
        let shadow = s.shadow_path("wb");
        let user = s.user_text_path("wb");
        let prior = std::fs::read(&user).unwrap();
        let external = std::fs::read_to_string(&shadow)
            .unwrap()
            .replace('丁', "外改");
        let import = DictWdict {
            words: Some(vec![word("a", "新词", 1)]),
            temp_words: Some(vec![word("b", "新临时词", 1)]),
            freq: Some(vec![FreqIo {
                code: "c".into(),
                text: "新词频".into(),
                count: 1,
                last_used: 15,
            }]),
            shadow: Some(vec![wdict::ShadowActionIo {
                code: "d".into(),
                word: "新规则".into(),
                action: "pin".into(),
                position: 1,
                cand_id: None,
            }]),
        };
        let text = wdict::export_dict_sections(&import, "t", "wb", "codetable");
        let race_path = shadow.clone();
        let raced = external.clone();
        let thread = std::thread::current().id();
        let _guard =
            wind_userdata::text::fold::add_before_rename_path_hook(Box::new(move |file| {
                if std::thread::current().id() == thread && file == race_path {
                    std::fs::write(file, &raced).unwrap();
                }
            }));
        assert!(
            s.import_dict_sections_wdict("wb", &text, &sections, replace, &mut pass_through)
                .is_err()
        );
        assert_eq!(std::fs::read(&user).unwrap(), prior);
        assert_eq!(std::fs::read_to_string(&shadow).unwrap(), external);
        assert_eq!(s.get_user_words("wb", "a").unwrap()[0].text, "甲");
        assert_eq!(s.get_temp_words("wb", "b").unwrap()[0].text, "乙");
        assert!(s.get_freq("wb", "c", "丙").unwrap().is_some());
        assert!(s.get_freq("wb", "c", "新词频").unwrap().is_none());
        drop(_guard);
        s.flush_user_data().unwrap();
        drop(s);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.get_user_words("wb", "a").unwrap()[0].text, "甲");
        assert_eq!(reopened.get_temp_words("wb", "b").unwrap()[0].text, "乙");
        assert!(reopened.get_freq("wb", "c", "丙").unwrap().is_some());
    }

    #[test]
    fn merge_wdict_preserves_homophones_comments_pending_words_and_associations() {
        let path = tmp("wind_dict_merge_all_sections.redb");
        let s = Store::open(&path).unwrap();
        let sections = [
            DictSection::UserWords,
            DictSection::TempWords,
            DictSection::Freq,
            DictSection::Shadow,
        ];
        s.import_user_words("wb", &[word("a", "同", 20), word("a", "桐", 10)])
            .unwrap();
        s.pin_shadow("wb", "d", "原词", None, 3).unwrap();
        s.delete_shadow("wb", "z", "旁组").unwrap();
        s.learn_temp_word("wb", "b", "原临时词", 8, 0).unwrap();
        s.record_freq("wb", "c", "原词频").unwrap();
        s.record_assoc_pick("wb", "输入", "输入法").unwrap();
        s.flush_user_data().unwrap();
        let targets = [
            "user.dict.yaml",
            "temp.dict.yaml",
            "freq.table.yaml",
            "shadow.dict.yaml",
        ];
        let files = targets.map(|name| s.user_text_dir().join("wb").join(name));
        for p in &files {
            let raw = std::fs::read_to_string(p).unwrap();
            std::fs::write(
                p,
                format!(
                    "\u{feff}# 合并应保留注释\r\n{}",
                    raw.replace("\r\n", "\n").replace('\n', "\r\n")
                ),
            )
            .unwrap();
        }
        s.add_user_word("wb", "a", "童", 6, 0).unwrap();
        s.learn_temp_word("wb", "x", "待提交", 89, 0).unwrap();
        s.record_freq("wb", "c", "原词频").unwrap();
        let import = DictWdict {
            words: Some(vec![
                word("a", "同", 5),
                word("a", "桐", 70),
                word("a", "铜", 19),
                word("a", "铜", 3),
            ]),
            temp_words: Some(vec![word("b", "新词", 6)]),
            freq: Some(vec![FreqIo {
                code: "c".into(),
                text: "原词频".into(),
                count: 1,
                last_used: 100,
            }]),
            shadow: Some(vec![wdict::ShadowActionIo {
                code: "d".into(),
                word: "新词".into(),
                action: "pin".into(),
                position: 1,
                cand_id: None,
            }]),
        };
        let text = wdict::export_dict_sections(&import, "t", "wb", "codetable");
        let result = s
            .import_dict_sections_wdict("wb", &text, &sections, false, &mut pass_through)
            .unwrap();
        assert_eq!(
            result.sections[0].words,
            Some(WordsImportCounts {
                added: 1,
                updated: 1,
                unchanged: 2
            })
        );
        for path in files {
            let file = std::fs::read_to_string(&path).unwrap();
            assert!(
                file.starts_with("\u{feff}# 合并应保留注释\r\n"),
                "{}",
                path.display()
            );
            assert!(
                !file.replace("\r\n", "").contains('\n'),
                "{}",
                path.display()
            );
        }
        let check = |s: &Store| {
            let rows = s.get_user_words("wb", "a").unwrap();
            assert_eq!(rows.len(), 4);
            for (expected, weight) in [("同", 20), ("桐", 70), ("童", 6), ("铜", 19)] {
                assert!(
                    rows.iter()
                        .any(|r| r.text == expected && r.weight == weight),
                    "{expected}"
                );
            }
            assert_eq!(s.get_temp_words("wb", "b").unwrap().len(), 2);
            assert_eq!(s.get_temp_words("wb", "x").unwrap()[0].text, "待提交");
            assert_eq!(s.get_freq("wb", "c", "原词频").unwrap().unwrap().count, 2);
            assert_eq!(s.assoc_history("wb", "输入", 0).unwrap().len(), 1);
            assert_eq!(
                s.get_shadow_rules("wb", "d").unwrap().unwrap().pinned.len(),
                2
            );
            assert!(
                s.get_shadow_rules("wb", "z")
                    .unwrap()
                    .unwrap()
                    .deleted
                    .iter()
                    .any(|w| w == "旁组")
            );
        };
        check(&s);
        drop(s);
        check(&Store::open(&path).unwrap());
    }

    #[test]
    fn replace_user_words_commits_once_and_does_not_overwrite_racing_edits() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let path = tmp("wind_dict_replace_commit.redb");
        let s = Store::open(&path).unwrap();
        s.import_user_words("wb", &[word("a", "甲", 100)]).unwrap();
        let target = s.user_text_path("wb");
        let other = target.clone();
        let old = std::fs::read(&target).unwrap();
        let thread = std::thread::current().id();
        let calls = Arc::new(AtomicUsize::new(0));
        let writes = calls.clone();
        let _guard = wind_userdata::text::fold::add_before_rename_hook(Box::new(move || {
            if std::thread::current().id() != thread {
                return;
            }
            if writes.fetch_add(1, Ordering::SeqCst) == 1 {
                std::fs::write(&other, &old).unwrap();
            }
        }));
        s.replace_user_words("wb", &[word("b", "乙", 20)]).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(s.replace_user_words("wb", &[word("c", "丙", 50)]).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(std::fs::read_to_string(&target).unwrap().contains('甲'));
    }

    /// **freq 段的 code 列也要带音节空格**，与 words / temp_words 两段同形；
    /// 且导入端必须拆回扁平 key。
    ///
    /// 词频表自己不存 boundary，导出时只能反查——store 层查得到用户词与临时词，
    /// 查不到系统词（那需要 engine），故系统词的词频记录保持扁平，属正常降级。
    ///
    /// ⚠️ **导入端拆空格比导出更要紧**：不拆就会写进一条永不匹配任何候选的死键
    /// （查询侧拿的是候选的扁平 code），用户只会看到「调频不生效」，且毫无痕迹。
    #[test]
    fn freq_section_uses_spaced_code_and_imports_flat() {
        let path = tmp("wind_dict_freq_spaced.redb");
        let s = Store::open(&path).unwrap();
        // 用户词提供边界：ni|hao
        s.add_user_word("pinyin", "nihao", "你好", 500, 0b101)
            .unwrap();
        s.record_freq("pinyin", "nihao", "你好").unwrap();
        // 无处可查边界 → 保持扁平
        s.record_freq("pinyin", "wubian", "无边").unwrap();

        let text = s
            .export_dict_sections_wdict("pinyin", &[DictSection::Freq], "t", "pinyin")
            .unwrap();
        assert!(
            text.contains("ni hao\t你好"),
            "freq 段的 code 应带音节空格，实际:\n{text}"
        );
        assert!(
            text.contains("wubian\t无边"),
            "查不到边界的记录保持扁平，实际:\n{text}"
        );

        // 导入到新库：key 必须是扁平的，否则这条记录永远匹配不到候选
        let p2 = tmp("wind_dict_freq_spaced2.redb");
        let s2 = Store::open(&p2).unwrap();
        s2.import_dict_sections_wdict(
            "pinyin",
            &text,
            &[DictSection::Freq],
            false,
            &mut pass_through,
        )
        .unwrap();
        let (rows, _) = s2.list_freq_paged("pinyin", "", 0, 0).unwrap();
        let mut codes: Vec<String> = rows.into_iter().map(|(c, _, _)| c).collect();
        codes.sort();
        assert_eq!(
            codes,
            vec!["nihao".to_string(), "wubian".to_string()],
            "导入端须把带空格的 code 拆回扁平 key"
        );
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&p2);
    }

    #[test]
    fn all_sections_roundtrip() {
        let path = tmp("wind_dict_sections_io.redb");
        let s = Store::open(&path).unwrap();
        s.add_user_word("wb", "a", "工", 100, 0).unwrap();
        s.learn_temp_word("wb", "ab", "临时", 50, 0).unwrap();
        s.learn_temp_word("wb", "ab", "临时", 50, 0).unwrap(); // temp count -> 2
        s.record_freq("wb", "a", "工").unwrap();
        s.record_freq("wb", "a", "工").unwrap(); // freq count -> 2
        s.pin_shadow("wb", "aaaa", "恭", None, 0).unwrap();
        s.delete_shadow("wb", "bbbb", "见").unwrap();

        let all = [
            DictSection::UserWords,
            DictSection::TempWords,
            DictSection::Freq,
            DictSection::Shadow,
        ];
        let text = s
            .export_dict_sections_wdict("wb", &all, "2026-07-15T00:00:00+08:00", "codetable")
            .unwrap();
        for tag in ["--- !words", "--- !temp_words", "--- !freq", "--- !shadow"] {
            assert!(text.contains(tag), "缺段 {tag}");
        }

        // 导入新库，全段还原
        let path2 = tmp("wind_dict_sections_io2.redb");
        let s2 = Store::open(&path2).unwrap();
        let rep = s2
            .import_dict_sections_wdict("wb", &text, &all, false, &mut pass_through)
            .unwrap();
        assert_eq!(rep.sections.len(), 4);

        let uw = s2.get_user_words("wb", "a").unwrap();
        assert_eq!(uw[0].weight, 100);
        assert_eq!(uw[0].count, 0, "用户词 P2 起不保留 count");
        let tw = s2.get_temp_words("wb", "ab").unwrap();
        assert_eq!(tw[0].count, 2, "临时词 count 保真");
        assert_eq!(
            s2.get_freq("wb", "a", "工").unwrap().unwrap().count,
            2,
            "词频 count 流转"
        );
        assert!(
            s2.get_shadow_rules("wb", "aaaa").unwrap().is_some(),
            "pin 还原"
        );
        assert_eq!(
            s2.get_shadow_rules("wb", "bbbb").unwrap().unwrap().deleted,
            vec!["见".to_string()],
            "del 还原"
        );
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&path2);
    }

    /// .wdict 不带联想历史：只替换词频不得连带删除无法还原的联想记录。
    #[test]
    fn freq_replace_preserves_assoc_history() {
        let path = tmp("wind_dict_freq_assoc.redb");
        let s = Store::open(&path).unwrap();
        s.record_freq("wb", "a", "工").unwrap();
        let text = s
            .export_dict_sections_wdict(
                "wb",
                &[DictSection::Freq],
                "2026-07-15T00:00:00+08:00",
                "codetable",
            )
            .unwrap();
        s.record_assoc_pick("wb", "荷", "荷花").unwrap();
        s.record_assoc_pick("py", "荷", "荷花").unwrap();
        s.import_dict_sections_wdict("wb", &text, &[DictSection::Freq], false, &mut pass_through)
            .unwrap();
        assert_eq!(
            s.assoc_history("wb", "荷", 0).unwrap().len(),
            1,
            "merge 不清"
        );
        s.import_dict_sections_wdict("wb", &text, &[DictSection::Freq], true, &mut pass_through)
            .unwrap();
        assert_eq!(
            s.assoc_history("wb", "荷", 0).unwrap().len(),
            1,
            "replace 只影响选中的词频"
        );
        assert_eq!(
            s.assoc_history("py", "荷", 0).unwrap().len(),
            1,
            "别的方案不动"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn selective_export_and_present_guard() {
        let path = tmp("wind_dict_sel.redb");
        let s = Store::open(&path).unwrap();
        s.add_user_word("wb", "a", "工", 100, 0).unwrap();
        s.record_freq("wb", "a", "工").unwrap();

        // 只导词频
        let text = s
            .export_dict_sections_wdict("wb", &[DictSection::Freq], "t", "codetable")
            .unwrap();
        assert!(text.contains("--- !freq"));
        assert!(!text.contains("--- !words"), "未选用户词库不应写出");

        // 目标库已有用户词；即便选了 UserWords，但文件无 words 段 → replace 也不清空
        let path2 = tmp("wind_dict_sel2.redb");
        let s2 = Store::open(&path2).unwrap();
        s2.add_user_word("wb", "z", "旧", 9, 0).unwrap();
        let all = [DictSection::UserWords, DictSection::Freq];
        let rep = s2
            .import_dict_sections_wdict("wb", &text, &all, true, &mut pass_through)
            .unwrap();
        assert_eq!(rep.sections.len(), 1, "只处理文件存在的 freq 段");
        assert_eq!(rep.sections[0].key, "freq");
        assert!(
            !s2.get_user_words("wb", "z").unwrap().is_empty(),
            "文件无 words 段，replace 不应清空既有用户词"
        );
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&path2);
    }
}
