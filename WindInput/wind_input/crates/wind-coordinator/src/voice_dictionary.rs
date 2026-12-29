//! Optional, local corrections for a completed dictation. The caller always
//! retains the original transcript; the byte ranges refer to that exact string.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use wind_candidate::is_han;
use wind_engine::pinyin::{mixed_abbrev::syllables_from_boundary, spelling::normalize_u_umlaut};
use wind_reverse::ReverseLookup;

use crate::Coordinator;

use wind_cmdbar::voice_capture::{MAX_TEXT_BYTES, TEXT_TOO_LONG};
const MAX_NAME_CHARS: usize = 32;
const MAX_CORRECTIONS: usize = 64;
const MAX_CHOICES: usize = 8;
// Bound simultaneous paths through consecutive polyphonic characters.
const MAX_PATHS: usize = 128;

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct VoiceCorrection {
    pub start: usize,
    pub end: usize,
    pub alternatives: Vec<String>,
}

/// Keep successful suggestions when an unrelated dictionary cannot be read.
/// Return names, never the transcript, parser messages or filesystem paths.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSuggestions {
    pub corrections: Vec<VoiceCorrection>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped_libraries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl VoiceSuggestions {
    fn finish(corrections: Vec<VoiceCorrection>, skipped_libraries: Vec<String>) -> Self {
        let warning = (!skipped_libraries.is_empty()).then(|| {
            let names = skipped_libraries
                .iter()
                .take(3)
                .map(|name| format!("「{name}」"))
                .collect::<Vec<_>>()
                .join("、");
            if skipped_libraries.len() > 3 {
                format!(
                    "已跳过无法读取的词库 {names} 等共 {} 个。",
                    skipped_libraries.len()
                )
            } else {
                format!("已跳过无法读取的词库 {names}。")
            }
        });
        Self {
            corrections,
            skipped_libraries,
            warning,
        }
    }
}

#[derive(Default)]
struct Node {
    next: HashMap<String, Node>,
    // The best distinct dictionary entries for exactly this syllable sequence.
    words: Vec<(String, i32)>,
}

fn rank(a: &(String, i32), b: &(String, i32)) -> std::cmp::Ordering {
    b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
}

fn add_choice(choices: &mut Vec<(String, i32)>, word: &str, weight: i32) {
    if let Some((_, old_weight)) = choices.iter_mut().find(|(text, _)| text == word) {
        if weight <= *old_weight {
            return;
        }
        *old_weight = weight;
    } else {
        choices.push((word.to_owned(), weight));
    }
    choices.sort_unstable_by(rank);
    choices.truncate(MAX_CHOICES);
}

/// Old hand-entered flat codes may lack syllable boundaries. Recover them from
/// the dictionary word's characters *and its stored code*, so fan/gan and
/// fang/an never become homophones merely because both flatten to "fangan".
fn recover_syllables<'a>(
    word: &[char],
    code: &'a str,
    reverse: &ReverseLookup,
    path: &mut Vec<&'a str>,
    failed: &mut HashSet<(usize, usize)>,
) -> bool {
    let Some((&first, suffix)) = word.split_first() else {
        return code.is_empty();
    };
    if code.len() < word.len() || !failed.insert((word.len(), code.len())) {
        return false;
    }
    for spelling in reverse.pinyin_spellings(first) {
        let syllable = normalize_u_umlaut(&spelling);
        if let Some(rest) = code.strip_prefix(syllable.as_ref()) {
            path.push(&code[..syllable.len()]);
            if recover_syllables(suffix, rest, reverse, path, failed) {
                return true;
            }
            path.pop();
        }
    }
    false
}

struct Lexicon<'a> {
    reverse: &'a ReverseLookup,
    root: Node,
    // Only build branches for sounds in this transcript. No phonetic index
    // needs to persist after review or be invalidated on a dictionary edit.
    readings: HashMap<char, Vec<String>>,
    sounds: HashSet<String>,
    exact_words: HashSet<String>,
}

impl<'a> Lexicon<'a> {
    fn new(reverse: &'a ReverseLookup, text: &str) -> Self {
        let mut readings = HashMap::new();
        for c in text.chars().filter(|&c| is_han(c)) {
            readings.entry(c).or_insert_with(|| {
                reverse
                    .pinyin_spellings(c)
                    .into_iter()
                    .map(|s| normalize_u_umlaut(&s).into_owned())
                    .collect::<Vec<_>>()
            });
        }
        let sounds = readings.values().flatten().cloned().collect();
        Self {
            reverse,
            root: Node::default(),
            readings,
            sounds,
            exact_words: HashSet::new(),
        }
    }

    fn insert(&mut self, code: &str, boundary: u64, word: &str, weight: i32) {
        if word.len() > MAX_NAME_CHARS * 4 || code.len() > MAX_NAME_CHARS * 6 {
            return;
        }
        let chars: Vec<_> = word.chars().collect();
        if !(2..=MAX_NAME_CHARS).contains(&chars.len()) || !chars.iter().all(|&c| is_han(c)) {
            return;
        }
        if chars.iter().all(|c| self.readings.contains_key(c)) {
            self.exact_words.insert(word.to_owned());
        }
        let code = normalize_u_umlaut(code);
        let syllables = if boundary != 0 {
            let Some(parts) = syllables_from_boundary(&code, boundary) else {
                return;
            };
            parts
        } else {
            let mut parts = Vec::with_capacity(chars.len());
            if !recover_syllables(&chars, &code, self.reverse, &mut parts, &mut HashSet::new()) {
                return;
            }
            parts
        };
        if syllables.len() != chars.len() || !syllables.iter().all(|s| self.sounds.contains(*s)) {
            return;
        }
        let mut node = &mut self.root;
        for syllable in syllables {
            node = node.next.entry(syllable.to_owned()).or_default();
        }
        add_choice(&mut node.words, word, weight);
    }

    fn find(&self, text: &str) -> Vec<VoiceCorrection> {
        if self.root.next.is_empty() {
            return Vec::new();
        }
        let mut chars: Vec<_> = text.char_indices().collect();
        let length = chars.len();
        chars.push((text.len(), '\0'));

        // Protect every occurrence of an already correctly spelt dictionary
        // term, even when an overlapping homophone starts one character earlier.
        let mut protected = vec![false; length];
        for i in 0..length {
            for end in i + 2..=length.min(i + MAX_NAME_CHARS) {
                if !is_han(chars[end - 2].1) || !is_han(chars[end - 1].1) {
                    break;
                }
                if self.exact_words.contains(&text[chars[i].0..chars[end].0]) {
                    protected[i..end].fill(true);
                }
            }
        }

        let mut found = Vec::new();
        let mut i = 0;
        while i < length && found.len() < MAX_CORRECTIONS {
            let mut active = vec![&self.root];
            let mut longest = None;
            for j in i..length.min(i + MAX_NAME_CHARS) {
                let Some(readings) = self.readings.get(&chars[j].1) else {
                    break;
                };
                if protected[j] {
                    break;
                }
                active = active
                    .into_iter()
                    .flat_map(|node| {
                        readings
                            .iter()
                            .filter_map(move |sound| node.next.get(sound))
                    })
                    .take(MAX_PATHS)
                    .collect();
                if active.is_empty() {
                    break;
                }
                let mut choices = Vec::new();
                for node in &active {
                    for (word, weight) in &node.words {
                        add_choice(&mut choices, word, *weight);
                    }
                }
                if !choices.is_empty() {
                    longest = Some((j + 1, choices));
                }
            }
            if let Some((end, choices)) = longest {
                found.push(VoiceCorrection {
                    start: chars[i].0,
                    end: chars[end].0,
                    alternatives: choices.into_iter().map(|(word, _)| word).collect(),
                });
                i = end;
            } else {
                i += 1;
            }
        }
        found
    }
}

impl Coordinator {
    pub fn voice_suggestions(&self, text: &str) -> anyhow::Result<VoiceSuggestions> {
        anyhow::ensure!(text.len() <= MAX_TEXT_BYTES, "{TEXT_TOO_LONG}");
        let Some(store) = &self.store else {
            return Ok(VoiceSuggestions::default());
        };
        // Selection must be readable before consulting any private library.
        let selected = store.voice_dictionary_selection()?;
        if (!selected.main && selected.libraries.is_empty()) || !text.chars().any(is_han) {
            return Ok(VoiceSuggestions::default());
        }
        let reverse = self.reverse.read().unwrap_or_else(|e| e.into_inner());
        let mut lexicon = Lexicon::new(&reverse, text);
        let mut skipped = Vec::new();
        if selected.main
            && store
                .for_each_user_word("pinyin", "", &mut |word| {
                    lexicon.insert(word.code, word.boundary, word.text, word.weight);
                    true
                })
                .is_err()
        {
            // A failed iterator might already have emitted some entries.
            lexicon = Lexicon::new(&reverse, text);
            skipped.push("主词库".to_owned());
        }
        for library in selected.libraries {
            let Ok(words) = store.user_dict_entries("pinyin", &library) else {
                skipped.push(library);
                continue;
            };
            for word in words {
                lexicon.insert(&word.code, word.boundary, &word.text, word.weight);
            }
        }
        Ok(VoiceSuggestions::finish(lexicon.find(text), skipped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::{Arc, OnceLock};

    fn readings() -> &'static ReverseLookup {
        static TABLE: OnceLock<ReverseLookup> = OnceLock::new();
        TABLE.get_or_init(|| {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../data/pinyin_map.txt");
            ReverseLookup::load(Some(&path), None)
        })
    }

    #[test]
    fn voice_dictionary_multiple_occurrences_alternatives_and_exact_terms() {
        let text = "🙂沈燕和沈砚见到了路遥；沈燕。";
        let mut lex = Lexicon::new(readings(), text);
        for (word, code, weight) in [
            ("沈砚", "shen yan", 10),
            ("沈彦", "shen yan", 20),
            ("沈砚", "shen yan", 30),
            ("陆遥", "lu yao", 10),
        ] {
            let (flat, boundary) = wind_store::wdict::split_spaced_code(code);
            lex.insert(&flat, boundary, word, weight);
        }
        let suggestions = lex.find(text);
        let changes: Vec<_> = suggestions
            .iter()
            .map(|c| (&text[c.start..c.end], &c.alternatives))
            .collect();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].0, "沈燕");
        assert_eq!(changes[0].1, &["沈砚", "沈彦"]);
        assert_eq!(changes[1].0, "路遥");
        assert_eq!(changes[1].1, &["陆遥"]);
        assert_eq!(changes[2], changes[0]);
    }

    #[test]
    fn voice_dictionary_word_codes_disambiguate_polyphonic_names_and_equal_flat_codes() {
        let text = "方安/反感/山田/禅田";
        let mut lex = Lexicon::new(readings(), text);
        // An older dictionary row without explicit syllable boundaries.
        lex.insert("fangan", 0, "芳安", 0);
        // 单 is polyphonic; use the surname reading actually stored in the entry.
        lex.insert("shantian", 0, "单田", 0);
        let found = lex.find(text);
        let pairs: Vec<_> = found
            .iter()
            .map(|c| (&text[c.start..c.end], c.alternatives[0].as_str()))
            .collect();
        assert!(pairs.contains(&("方安", "芳安")));
        assert!(pairs.contains(&("山田", "单田")));
        assert!(!pairs.iter().any(|(src, _)| *src == "反感"));
    }

    #[test]
    fn voice_dictionary_only_reads_checked_libraries_and_observes_changes() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let dir = std::env::temp_dir().join(format!(
            "kunkun-voice-dicts-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        {
            let store = Arc::new(wind_store::Store::open(dir.join("data.redb")).unwrap());
            let core = Coordinator::new_headless_with_store(
                wind_config::Config::default(),
                None,
                store.clone(),
            );
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../data/pinyin_map.txt");
            *core.reverse.write().unwrap() = ReverseLookup::load(Some(&path), None);
            store
                .add_user_word("pinyin", "shenyan", "沈砚", 8, 0)
                .unwrap();
            store.create_user_dict("pinyin", "小说").unwrap();
            store
                .add_user_dict_entry("pinyin", "小说", "shen yan", "沈彦", 0, Some(3))
                .unwrap();
            let test = || core.voice_suggestions("沈燕来了").unwrap().corrections;
            assert_eq!(test()[0].alternatives, ["沈砚", "沈彦"]);
            store.create_user_dict("pinyin", "异常库").unwrap();
            let path = wind_store::user_dicts::lib_path(store.user_text_dir(), "pinyin", "异常库");
            std::fs::write(path, [0xff, 0xfe]).unwrap();
            let partial = core.voice_suggestions("沈燕来了").unwrap();
            assert_eq!(partial.corrections[0].alternatives, ["沈砚", "沈彦"]);
            assert_eq!(partial.skipped_libraries, ["异常库"]);
            assert!(partial.warning.as_ref().unwrap().contains("异常库"));
            let wire = serde_json::to_value(&partial).unwrap();
            assert_eq!(wire["skippedLibraries"][0], "异常库");
            store
                .set_voice_dictionary_enabled(Some("异常库"), false)
                .unwrap();
            let healthy = core.voice_suggestions("沈燕来了").unwrap();
            assert!(healthy.warning.is_none() && healthy.skipped_libraries.is_empty());
            store.set_voice_dictionary_enabled(None, false).unwrap();
            assert_eq!(test()[0].alternatives, ["沈彦"]);
            store
                .set_voice_dictionary_enabled(Some("小说"), false)
                .unwrap();
            assert!(test().is_empty());
            store.set_voice_dictionary_enabled(None, true).unwrap();
            assert_eq!(test()[0].alternatives, ["沈砚"]);
            store.remove_user_word("pinyin", "shenyan", "沈砚").unwrap();
            assert!(test().is_empty());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
