//! Receive one final transcript and confirm possible names in the normal candidate window.
use crate::{
    coordinator::{Coordinator, State},
    voice_dictionary::VoiceCorrection,
};
use std::sync::atomic::Ordering;
use wind_bridge::handler::{KeyAction, KeyEventData};
use wind_candidate::Candidate;
use wind_cmdbar::voice_capture::{MAX_COMMIT_BYTES, MAX_TEXT_BYTES, TEXT_TOO_LONG};
use wind_config::{AuxCodeShare, SessionAction};
use wind_ipc::protocol::{EVENT_KEY_DOWN, MOD_SHIFT, MOD_SHORTCUT};
use wind_keys::{
    capslock_hook::{VoiceFocus, voice_focus_current},
    keymap,
};
use wind_ui_types::{ToastKind, ToastPosition};

/// Pin the TSF document at the start of capture. VoiceFocus alone identifies
/// the thread and edit control, which can be shared by multiple documents.
#[derive(Clone, Copy, Debug)]
struct VoiceTarget {
    focus: VoiceFocus,
    epoch: Option<u32>,
}

impl VoiceTarget {
    fn capture(focus: VoiceFocus, document: Option<(u64, u32)>) -> Option<Self> {
        let epoch = match document {
            Some((token, epoch)) if token == focus.token && epoch != 0 => Some(epoch),
            Some(_) => return None,
            None => None, // Older TSF sessions do not advertise an epoch.
        };
        Some(Self { focus, epoch })
    }

    fn matches(self, document: Option<(u64, u32)>) -> bool {
        self.epoch.map(|epoch| (self.focus.token, epoch)) == document
    }

    fn packet(self, text: &str, chinese: bool) -> Option<Vec<u8>> {
        if text.len() > MAX_TEXT_BYTES {
            return None;
        }
        let inner = wind_ipc::codec::encode_commit_text(text, None, false, chinese, false);
        let frame = match self.epoch {
            Some(epoch) => wind_ipc::codec::encode_editor_action(epoch, &inner),
            None => inner,
        };
        (frame.len() <= MAX_COMMIT_BYTES).then_some(frame)
    }
}

#[derive(Debug)]
pub(crate) struct Review {
    origin: VoiceTarget,
    transcript: String,
    spans: Vec<VoiceCorrection>,
    // One index per confirmed span. A review remains recoverable until the final push
    // succeeds; nothing is cached outside this focus-bound, in-memory session.
    choices: Vec<usize>,
}

impl Review {
    fn options(&self) -> Vec<Candidate> {
        let span = &self.spans[self.choices.len()];
        std::iter::once(self.transcript[span.start..span.end].to_owned())
            .chain(span.alternatives.iter().cloned())
            .map(|text| Candidate {
                text,
                ..Default::default()
            })
            .collect()
    }

    /// Show enough context to choose between names even when there are several in one sentence.
    fn prompt(&self) -> String {
        let span = &self.spans[self.choices.len()];
        let before = &self.transcript[..span.start];
        let from = before.char_indices().rev().nth(11).map_or(0, |(i, _)| i);
        let after = &self.transcript[span.end..];
        let to = after.char_indices().nth(12).map_or(after.len(), |(i, _)| i);
        format!(
            "语音校对 {}/{} · {}「{}」{} · 退格回上处，Esc 取消",
            self.choices.len() + 1,
            self.spans.len(),
            &before[from..],
            &self.transcript[span.start..span.end],
            &after[..to]
        )
    }

    fn back(&mut self) -> bool {
        self.choices.pop().is_some()
    }

    fn choose(&mut self, index: usize) -> Option<String> {
        let span = self.spans.get(self.choices.len())?;
        if index > span.alternatives.len() {
            return None;
        }
        if self.choices.len() + 1 < self.spans.len() {
            self.choices.push(index);
            return None;
        }
        // Keep the last span pending if the corrected text doesn't fit the transport.
        let mut output = String::with_capacity(self.transcript.len());
        let mut copied = 0;
        let choices = self.choices.iter().copied().chain(std::iter::once(index));
        for (span, choice) in self.spans.iter().zip(choices) {
            output.push_str(&self.transcript[copied..span.start]);
            if choice == 0 {
                output.push_str(&self.transcript[span.start..span.end]);
            } else {
                output.push_str(&span.alternatives[choice - 1]);
            }
            copied = span.end;
        }
        output.push_str(&self.transcript[copied..]);
        Some(output)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ReviewKey {
    Cancel,
    Undo,
    Pick(usize),
    Accept,
    PrevPage,
    NextPage,
    Up,
    Down,
    Pass,
    Keep,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_focus() -> VoiceFocus {
        VoiceFocus {
            token: 7,
            generation: 1,
            window: 2,
            control: 3,
        }
    }

    #[test]
    fn voice_frame_limit_accounts_for_the_wire_headers() {
        let target = VoiceTarget::capture(test_focus(), Some((7, 42))).unwrap();
        let longest = format!("{}词", "x".repeat(MAX_TEXT_BYTES - "词".len()));
        let frame = target.packet(&longest, true).unwrap();
        assert_eq!(frame.len(), MAX_COMMIT_BYTES);
        assert!(target.packet(&(longest + "!"), true).is_none());
    }

    #[test]
    fn voice_delayed_packet_remains_bound_to_original_document_after_same_thread_switch() {
        use wind_ipc::protocol::{IpcHeader, ext_kind};
        let focus = test_focus();
        let a = Some((focus.token, 41));
        let b = Some((focus.token, 42));
        let target = VoiceTarget::capture(focus, a).unwrap();
        let frame = target.packet("示例", true).unwrap();
        assert!(target.matches(a));
        assert!(!target.matches(b));
        assert!(!target.matches(None));
        assert!(VoiceTarget::capture(focus, Some((8, 41))).is_none());
        let (kind, body) = wind_ipc::codec::decode_ext(&frame[IpcHeader::SIZE..]).unwrap();
        assert_eq!(kind, ext_kind::EDITOR_ACTION);
        assert_eq!(&body[..4], &41u32.to_le_bytes());
        let inner = wind_ipc::codec::encode_commit_text("示例", None, false, true, false);
        assert_eq!(&body[4..], &inner);
        let legacy = VoiceTarget::capture(focus, None).unwrap();
        assert_eq!(legacy.packet("示例", true).unwrap(), inner);
        assert!(!legacy.matches(b));
    }

    #[test]
    fn voice_review_uses_configured_page_keys_and_keeps_unrecognized_input() {
        let core = Coordinator::new_headless(wind_config::Config::default(), None);
        for vk in [keymap::VK_EQUAL, keymap::VK_NEXT] {
            assert_eq!(core.review_key(vk, 0), ReviewKey::NextPage);
        }
        for vk in [keymap::VK_MINUS, keymap::VK_PRIOR] {
            assert_eq!(core.review_key(vk, 0), ReviewKey::PrevPage);
        }
        assert_eq!(core.review_key(u32::from(b'A'), 0), ReviewKey::Keep);
        assert_eq!(core.review_key(keymap::VK_BACK, 0), ReviewKey::Undo);
        assert_eq!(core.review_key(keymap::VK_ESCAPE, 0), ReviewKey::Cancel);
        assert_eq!(
            core.review_key(keymap::VK_EQUAL, MOD_SHIFT),
            ReviewKey::Keep
        );
        let mut cfg = wind_config::Config::default();
        cfg.keys.page_keys = vec!["shift_tab".into()];
        cfg.keys.highlight_keys.clear();
        let custom = Coordinator::new_headless(cfg, None);
        assert_eq!(custom.review_key(keymap::VK_EQUAL, 0), ReviewKey::Keep);
        assert_eq!(custom.review_key(keymap::VK_TAB, 0), ReviewKey::NextPage);
        assert_eq!(
            custom.review_key(keymap::VK_TAB, MOD_SHIFT),
            ReviewKey::PrevPage
        );
    }

    #[test]
    fn voice_second_span_survives_page_changes_and_typos_until_focus_loss() {
        let mut cfg = wind_config::Config::default();
        cfg.ui.candidate.per_page = 7;
        let core = Coordinator::new_headless(cfg, None);
        let mut state = core.state.lock().unwrap();
        let mut review = Review {
            origin: VoiceTarget::capture(test_focus(), None).unwrap(),
            transcript: "沈燕叫沈燕".into(),
            spans: [0, 9]
                .into_iter()
                .map(|start| VoiceCorrection {
                    start,
                    end: start + 6,
                    alternatives: [
                        "沈砚", "沈岩", "沈彦", "沈晏", "沈炎", "沈妍", "沈颜", "沈言",
                    ]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                })
                .collect(),
            choices: Vec::new(),
        };
        assert!(review.choose(1).is_none());
        state.voice_review = Some(review);
        core.render_voice(&mut state);
        for key in [keymap::VK_EQUAL, keymap::VK_EQUAL, u32::from(b'X')] {
            let action = core.review_key(key, 0);
            assert!(matches!(
                core.apply_review_key(&mut state, action),
                KeyAction::Consumed
            ));
            assert_eq!(core.page_range(&state), (7, 9));
            assert_eq!(state.voice_review.as_ref().unwrap().choices, [1]);
        }
        core.apply_review_key(&mut state, core.review_key(keymap::VK_MINUS, 0));
        assert_eq!(core.page_range(&state), (0, 7));
        core.apply_review_key(&mut state, ReviewKey::Undo);
        assert!(state.voice_review.as_ref().unwrap().choices.is_empty());
        drop(state);
        core.cancel_voice_review_on_focus_change();
        let state = core.state.lock().unwrap();
        assert!(state.voice_review.is_none());
        assert!(state.preedit.is_empty() && state.candidates.is_empty());
    }

    #[test]
    fn voice_review_rebuilds_only_selected_spans_and_preserves_the_rest() {
        let text = "🌧沈燕\n说：审验材料。";
        let first = text.find("沈燕").unwrap();
        let second = text.find("审验").unwrap();
        let mut review = Review {
            origin: VoiceTarget::capture(test_focus(), None).unwrap(),
            transcript: text.into(),
            spans: [first, second]
                .into_iter()
                .map(|start| VoiceCorrection {
                    start,
                    end: start + "沈砚".len(),
                    alternatives: vec!["沈砚".into(), "沈雁".into()],
                })
                .collect(),
            choices: Vec::new(),
        };
        assert_eq!(review.options()[0].text, "沈燕");
        assert!(review.choose(9).is_none());
        assert!(review.choices.is_empty());
        assert!(!review.back());
        assert!(review.choose(1).is_none());
        assert_eq!(review.options()[0].text, "审验");
        assert!(review.prompt().contains("2/2"));
        assert_eq!(review.choose(0).as_deref(), Some("🌧沈砚\n说：审验材料。"));
        assert!(review.back());
        assert!(review.prompt().contains("1/2"));
        assert!(review.choose(0).is_none());
        assert_eq!(review.choose(2).as_deref(), Some("🌧沈燕\n说：沈雁材料。"));
    }
}

impl Coordinator {
    fn voice_origin_current(&self, focus: VoiceFocus) -> bool {
        self.push_server.active_token() == focus.token && voice_focus_current(focus)
    }

    fn voice_error(&self, msg: &str) {
        self.show_toast(msg, ToastPosition::BottomCenter, ToastKind::Error);
    }

    pub(crate) fn start_voice_command(&self, expr: &str, origin: Option<VoiceFocus>) {
        let Some(focus) = origin.filter(|&f| self.voice_origin_current(f)) else {
            return;
        };
        let target = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(target) = VoiceTarget::capture(focus, state.commit_document) else {
                return;
            };
            if !self.voice_origin_current(focus) {
                return;
            }
            if state.assoc_active() {
                self.exit_assoc(&mut state, crate::handle_assoc::AssocExit::ModeActivate);
                self.notify_ui_hide();
                self.push_server
                    .push_to_token(focus.token, &wind_ipc::codec::encode_clear_composition());
            }
            if Self::has_input_session(&state) || state.menu_open || state.add_word_active {
                drop(state);
                self.voice_error("请先完成或取消当前选词，再开始听写。");
                return;
            }
            target
        };
        let cmd = match wind_cmdbar::voice_capture::VoiceCommand::parse(expr) {
            Ok(cmd) => cmd,
            Err(e) => {
                self.voice_error(&e.to_string());
                return;
            }
        };
        let Some(coord) = self.self_weak.get().and_then(|w| w.upgrade()) else {
            return;
        };
        if self.voice_busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let task = std::thread::Builder::new()
            .name("voice-recognition".into())
            .spawn(move || {
                let result = cmd.capture(|| !coord.voice_origin_current(focus));
                match result {
                    Ok(text) if !text.is_empty() && coord.voice_origin_current(focus) => {
                        match coord.voice_suggestions(&text) {
                            Ok(result) if coord.voice_origin_current(focus) => {
                                if let Some(warning) = result.warning {
                                    coord.show_toast(
                                        &warning,
                                        ToastPosition::BottomCenter,
                                        ToastKind::Info,
                                    );
                                }
                                coord.present_voice(target, text, result.corrections);
                            }
                            Ok(_) => {}
                            Err(_) => {
                                coord.show_toast(
                                    "词库暂时不可用，本次使用识别原文。",
                                    ToastPosition::BottomCenter,
                                    ToastKind::Info,
                                );
                                coord.present_voice(target, text, Vec::new());
                            }
                        }
                    }
                    Err(e) if coord.voice_origin_current(focus) => {
                        coord.voice_error(&e.to_string())
                    }
                    _ => {}
                }
                coord.voice_busy.store(false, Ordering::Release);
            });
        if task.is_err() {
            self.voice_busy.store(false, Ordering::Release);
            self.voice_error("无法启动语音识别任务。");
        }
    }

    fn present_voice(&self, origin: VoiceTarget, text: String, spans: Vec<VoiceCorrection>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !origin.matches(state.commit_document) || !self.voice_origin_current(origin.focus) {
            return;
        }
        if Self::has_input_session(&state) || state.add_word_active || state.menu_open {
            drop(state);
            self.voice_error("输入期间已开始其他选词，本次听写已取消。");
            return;
        }
        if spans.is_empty() || self.candidate_window_hidden() {
            self.voice_commit(origin, text, state.chinese_mode);
        } else {
            state.voice_review = Some(Review {
                origin,
                transcript: text,
                spans,
                choices: Vec::new(),
            });
            self.render_voice(&mut state);
            drop(state);
            self.push_hotkey_session_if_changed();
        }
    }

    fn render_voice(&self, state: &mut State) {
        let review = state.voice_review.as_ref().expect("voice session");
        state.candidates = review.options();
        state.has_more = false;
        state.preedit = review.prompt();
        self.reset_candidate_view(state);
        self.notify_ui_update(state);
    }

    fn voice_commit(&self, origin: VoiceTarget, text: String, chinese: bool) -> bool {
        if !self.voice_origin_current(origin.focus) {
            return false;
        }
        let text = self.convert_commit_newline(text);
        let Some(frame) = origin.packet(&text, chinese) else {
            self.voice_error(TEXT_TOO_LONG);
            return false;
        };
        if !self.push_server.push_commit_to_token(origin.focus.token, &frame) {
            self.voice_error("无法写入原输入框，请检查焦点。");
            return false;
        }
        true
    }

    fn dismiss_voice(&self, state: &mut State) {
        self.reset_pinyin_composition(state);
        self.notify_ui_hide();
    }

    pub(crate) fn cancel_voice_review_on_focus_change(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.voice_review.is_some() {
            self.dismiss_voice(&mut state);
            drop(state);
            self.push_hotkey_session_if_changed();
        }
    }

    pub(crate) fn voice_pick(&self, state: &mut State, idx: usize) {
        let Some(review) = state.voice_review.as_mut() else {
            return;
        };
        let origin = review.origin;
        if !origin.matches(state.commit_document) || !self.voice_origin_current(origin.focus) {
            self.dismiss_voice(state);
            return;
        }
        if idx >= state.candidates.len() {
            return;
        }
        if let Some(text) = review.choose(idx) {
            if self.voice_commit(origin, text, state.chinese_mode)
                || !self.voice_origin_current(origin.focus)
            {
                self.dismiss_voice(state);
            }
        } else {
            self.render_voice(state);
        }
    }

    fn review_key(&self, key: u32, modifiers: u32) -> ReviewKey {
        if modifiers & MOD_SHORTCUT != 0 {
            return ReviewKey::Pass;
        }
        let shift = modifiers & MOD_SHIFT != 0;
        // Resolve the same schema overrides and global bindings as normal candidates.
        // Overflow must never commit draft text or forward a literal page key.
        match self.session_action_for(key, shift, true) {
            Some(SessionAction::PagePrev(_) | SessionAction::PageScreenPrev) => ReviewKey::PrevPage,
            Some(
                SessionAction::PageNext(_)
                | SessionAction::PageScreenNext
                | SessionAction::AuxCode(AuxCodeShare::PageNext),
            ) => ReviewKey::NextPage,
            Some(SessionAction::HighlightUp) => ReviewKey::Up,
            Some(SessionAction::HighlightDown) => ReviewKey::Down,
            Some(SessionAction::CommitHighlighted) => ReviewKey::Accept,
            Some(SessionAction::SelectCandidate(n)) if n > 0 => ReviewKey::Pick(usize::from(n - 1)),
            _ if shift => ReviewKey::Keep,
            _ => match key {
                keymap::VK_ESCAPE => ReviewKey::Cancel,
                keymap::VK_BACK => ReviewKey::Undo,
                keymap::VK_SPACE | keymap::VK_RETURN => ReviewKey::Accept,
                0x31..=0x39 => ReviewKey::Pick((key - 0x31) as usize),
                0x61..=0x69 => ReviewKey::Pick((key - 0x61) as usize),
                keymap::VK_LEFT | keymap::VK_UP => ReviewKey::Up,
                keymap::VK_RIGHT | keymap::VK_DOWN => ReviewKey::Down,
                _ => ReviewKey::Keep,
            },
        }
    }

    pub(crate) fn voice_review_key(&self, data: &KeyEventData) -> Option<KeyAction> {
        if data.event_type != EVENT_KEY_DOWN
            || !self.last_pushed_hotkey_session.load(Ordering::Acquire)
        {
            return None;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let origin = state.voice_review.as_ref()?.origin;
        if !origin.matches(state.commit_document) || !self.voice_origin_current(origin.focus) {
            self.dismiss_voice(&mut state);
            return None;
        }
        Some(self.apply_review_key(&mut state, self.review_key(data.key_code, data.modifiers)))
    }

    fn apply_review_key(&self, state: &mut State, action: ReviewKey) -> KeyAction {
        let (start, end) = self.page_range(state);
        match action {
            ReviewKey::Cancel => self.dismiss_voice(state),
            ReviewKey::Undo => {
                if state.voice_review.as_mut().is_some_and(Review::back) {
                    self.render_voice(state);
                }
            }
            ReviewKey::Accept => {
                let i = self.highlighted_global_index(state);
                self.voice_pick(state, i);
            }
            ReviewKey::Pick(index) => {
                if start + index < end {
                    self.voice_pick(state, start + index);
                }
            }
            ReviewKey::PrevPage => {
                self.page_prev(state);
                self.notify_ui_update(state);
            }
            ReviewKey::NextPage => {
                if end < state.candidates.len() {
                    self.page_next(state);
                    self.notify_ui_update(state);
                }
            }
            ReviewKey::Up => {
                state.selected_index = state.selected_index.saturating_sub(1);
                self.notify_ui_update(state);
            }
            ReviewKey::Down => {
                state.selected_index =
                    (state.selected_index + 1).min((end - start).saturating_sub(1));
                self.notify_ui_update(state);
            }
            ReviewKey::Pass => return KeyAction::PassThrough,
            ReviewKey::Keep => {
                self.show_toast(
                    "听写内容已保留。按数字或空格确认，退格回上处，Esc 取消。",
                    ToastPosition::BottomCenter,
                    ToastKind::Info,
                );
            }
        }
        KeyAction::Consumed
    }
}
