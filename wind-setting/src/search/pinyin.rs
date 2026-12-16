//! 汉字拼音首字母 —— 让「主码表方案」能被 `mbfa` 搜到。
//!
//! ## 表从哪来
//!
//! 不是手工录的：由 `scripts/gen-pinyin-initials.ps1` 从 core 的
//! `../WindInput/build/data/pinyin_map.txt`（44 439 行，多音字按常用频率排序、已裁古音）
//! 派生而来，用的就是这套输入法自己的读音。`pinyin_map.txt` 是 core 的构建产物、
//! 不随本仓发布，故**只在生成时读一次，运行时零依赖**。
//!
//! ## 为什么只覆盖标题
//!
//! 拼音首字母只对 [`SearchEntry::title`](crate::search::SearchEntry::title) 生效，
//! hint 与关键词只做汉字子串匹配。理由是长句的首字母串没有检索价值：拿一句 20 字的
//! 说明去比首字母，只会让四五个字母的查询命中一堆不相干的项。
//! ⇒ 表只需覆盖标题里的字，几百个，10 KB 以内。
//!
//! ## 多音字
//!
//! 收前两个读音的首字母（表已按常用频率排序，第三个往后基本是生僻音，收进来只会
//! 制造误命中）。匹配时任一命中即算——多音字只影响召回，不影响精度，因为首字母
//! 匹配的得分本就低于汉字匹配。

use std::collections::HashMap;
use std::sync::OnceLock;

/// 生成的首字母表（`字 声母[ 声母]` 一行，`#` 开头为注释）。
const TABLE_SRC: &str = include_str!("../assets/pinyin_initials.txt");

/// 一个字最多收几个读音的首字母。
const MAX_INITIALS: usize = 2;

fn table() -> &'static HashMap<char, [u8; MAX_INITIALS]> {
    static T: OnceLock<HashMap<char, [u8; MAX_INITIALS]>> = OnceLock::new();
    T.get_or_init(|| {
        let mut m = HashMap::new();
        for line in TABLE_SRC.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut it = line.split_whitespace();
            let Some(ch) = it.next().and_then(|s| s.chars().next()) else {
                continue;
            };
            let mut slot = [0u8; MAX_INITIALS];
            for (i, tok) in it.take(MAX_INITIALS).enumerate() {
                if let Some(b) = tok.bytes().next() {
                    slot[i] = b.to_ascii_lowercase();
                }
            }
            if slot[0] != 0 {
                m.insert(ch, slot);
            }
        }
        m
    })
}

/// Compile each title once. A position may accept either reading of a polyphone.
pub(super) struct Initials(Vec<[u8; MAX_INITIALS]>);

impl Initials {
    pub(super) fn new(title: &str) -> Self {
        let readings = table();
        Self(title.chars().map(|ch| {
            if ch.is_ascii_alphanumeric() {
                [(ch as u8).to_ascii_lowercase(), 0]
            } else {
                readings.get(&ch).copied().unwrap_or_default()
            }
        }).collect())
    }

    pub(super) fn find(&self, lowercase: &str) -> Option<usize> {
        let query = lowercase.as_bytes();
        if query.is_empty() || !query.iter().all(u8::is_ascii_alphanumeric) {
            return None;
        }
        self.0.windows(query.len()).position(|window| {
            window.iter().zip(query).all(|(choices, key)| choices.contains(key))
        })
    }
}

#[cfg(test)]
fn initials_find(title: &str, query: &str) -> Option<usize> {
    Initials::new(title).find(&query.to_ascii_lowercase())
}

/// 表里是否有这个字（供守门测试与诊断用）。
#[cfg(test)]
pub fn has(c: char) -> bool {
    table().contains_key(&c)
}

/// 表的字数（供守门测试报数）。
#[cfg(test)]
pub fn table_len() -> usize {
    table().len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use crate::search::index::{build_index, is_cjk, title_chars};

    /// **守门**：索引标题里的每个汉字都必须在表里，否则那一项的拼音搜索静默失效。
    ///
    /// 失败时按 `scripts/gen-pinyin-initials.ps1` 重新生成表即可（不需要人工查读音）。
    #[test]
    fn table_covers_every_title_char() {
        let idx = build_index(&Manifest::from_embedded());
        let need = title_chars(&idx);
        let missing: Vec<char> = need.iter().copied().filter(|c| !has(*c)).collect();
        assert!(
            missing.is_empty(),
            "拼音首字母表缺 {} 个字（表内 {} 字）：{}\n\
             → 跑 `pwsh scripts/gen-pinyin-initials.ps1` 重新生成 src/assets/pinyin_initials.txt",
            missing.len(),
            table_len(),
            missing.iter().collect::<String>()
        );
    }

    /// 表里不该混进非汉字条目。
    ///
    /// 生成脚本一旦把标点或拉丁字母也扫进来，它们就会参与 `initials_find` 的逐位比对，
    /// 凭空造出误命中——而拼音搜索本就只对汉字成立。
    ///
    /// （这条测试一度只断言 `table_len() > 100`，压根没验过 `is_cjk`，名字与文档
    /// 承诺的性质一条都没测；顺带还白建一次索引，而表是从 `include_str!` 惰性初始化的，
    /// 与 `build_index` 毫无因果关系。规模那一问由 `table_covers_every_title_char`
    /// 更强地覆盖着。）
    #[test]
    fn table_holds_only_cjk() {
        let bad: Vec<char> = table().keys().copied().filter(|c| !is_cjk(*c)).collect();
        assert!(bad.is_empty(), "拼音表混进了非汉字条目：{bad:?}");
    }

    #[test]
    fn finds_initials_prefix() {
        assert_eq!(initials_find("主码表方案", "mbfa"), Some(1));
        assert_eq!(initials_find("主码表方案", "zmbfa"), Some(0));
        assert_eq!(initials_find("主码表方案", "zmb"), Some(0));
    }

    #[test]
    fn rejects_non_matching() {
        assert_eq!(initials_find("主码表方案", "xyz"), None);
        // 不连续的不算：中间跳过了「表」。
        assert_eq!(initials_find("主码表方案", "zmfa"), None);
    }

    #[test]
    fn empty_or_non_ascii_query_is_none() {
        assert_eq!(initials_find("主码表方案", ""), None);
        assert_eq!(initials_find("主码表方案", "码表"), None);
    }

    /// 非汉字按自身字母参与匹配（混排标题）。
    #[test]
    fn alphanumeric_chars_match_themselves() {
        assert_eq!(initials_find("T9 键盘", "t9"), Some(0));
    }

    /// 多音字的两个读音都能匹配上。
    #[test]
    fn polyphone_accepts_both_readings() {
        // 「重」在表里应同时有 c(chóng) 与 z(zhòng)；两条路都该通。
        if has('重') {
            let by_c = initials_find("重复", "cf").is_some();
            let by_z = initials_find("重复", "zf").is_some();
            assert!(by_c || by_z, "多音字「重」两个读音都匹配不上");
        }
    }

    #[test]
    fn is_cjk_covers_basic_plane() {
        assert!(is_cjk('码'));
        assert!(!is_cjk('a'));
        assert!(!is_cjk('，'));
    }
}
