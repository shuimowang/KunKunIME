//! Receive one final transcript and confirm possible names in the normal candidate window.
use crate::{
    coordinator::{Coordinator, State},
    voice_dictionary::VoiceCorrection,
};
use std::{collections::VecDeque, sync::atomic::Ordering};
use wind_bridge::handler::{KeyAction, KeyEventData};
use wind_candidate::Candidate;
use wind_ipc::protocol::{EVENT_KEY_DOWN, MOD_SHIFT, MOD_SHORTCUT};
use wind_keys::{
    capslock_hook::{VoiceFocus, voice_focus_current},
    keymap,
};
use wind_ui_types::{ToastKind, ToastPosition};

#[derive(Debug)]
pub(crate) struct Review {
    origin: VoiceFocus,
    transcript: String,
    pending: VecDeque<VoiceCorrection>,
    copied: usize,
    output: String,
}

impl Review {
    fn options(&self) -> Vec<Candidate> {
        let span = self.pending.front().expect("pending correction");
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
        let span = self.pending.front().expect("pending correction");
        let before = &self.transcript[..span.start];
        let from = before.char_indices().rev().nth(11).map_or(0, |(i, _)| i);
        let after = &self.transcript[span.end..];
        let to = after.char_indices().nth(12).map_or(after.len(), |(i, _)| i);
        format!(
            "语音校对 · {}「{}」{} · 首项保留原文",
            &before[from..],
            &self.transcript[span.start..span.end],
            &after[..to]
        )
    }

    fn choose(&mut self, index: usize) -> Option<String> {
        let span = self.pending.front()?;
        let value = if index == 0 {
            &self.transcript[span.start..span.end]
        } else {
            span.alternatives.get(index - 1)?.as_str()
        };
        self.output
            .push_str(&self.transcript[self.copied..span.start]);
        self.output.push_str(value);
        self.copied = span.end;
        self.pending.pop_front();
        if self.pending.is_empty() {
            self.output.push_str(&self.transcript[self.copied..]);
            Some(std::mem::take(&mut self.output))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_review_rebuilds_only_selected_spans_and_preserves_the_rest() {
        let text = "🌧沈燕\n说：审验材料。";
        let first = text.find("沈燕").unwrap();
        let second = text.find("审验").unwrap();
        let mut review = Review {
            origin: VoiceFocus {
                token: 7,
                generation: 1,
                window: 2,
                control: 3,
            },
            transcript: text.into(),
            pending: [first, second]
                .into_iter()
                .map(|start| VoiceCorrection {
                    start,
                    end: start + "沈砚".len(),
                    alternatives: vec!["沈砚".into(), "沈雁".into()],
                })
                .collect(),
            copied: 0,
            output: String::new(),
        };
        assert_eq!(review.options()[0].text, "沈燕");
        assert!(review.choose(9).is_none());
        assert_eq!(review.pending.len(), 2);
        assert!(review.choose(1).is_none());
        assert_eq!(review.options()[0].text, "审验");
        assert_eq!(review.choose(0).as_deref(), Some("🌧沈砚\n说：审验材料。"));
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
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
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
        }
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
                            Ok(spans) => coord.present_voice(focus, text, spans),
                            Err(_) => {
                                coord.show_toast("词库暂时不可用，本次使用识别原文。", ToastPosition::BottomCenter, ToastKind::Info);
                                coord.present_voice(focus, text, Vec::new());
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

    fn present_voice(&self, origin: VoiceFocus, text: String, spans: Vec<VoiceCorrection>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !self.voice_origin_current(origin) {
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
                pending: spans.into(),
                copied: 0,
                output: String::new(),
            });
            self.render_voice(&mut state);
            drop(state);
            self.push_hotkey_session_if_changed();
        }
    }

    fn render_voice(&self, state: &mut State) {
        let review = state.voice_review.as_ref().expect("voice session");
        state.candidates = review.options();
        state.preedit = review.prompt();
        self.reset_candidate_view(state);
        self.notify_ui_update(state);
    }

    fn voice_commit(&self, origin: VoiceFocus, text: String, chinese: bool) {
        if !self.voice_origin_current(origin) {
            return;
        }
        let text = self.convert_commit_newline(text);
        let frame = wind_ipc::codec::encode_commit_text(&text, None, false, chinese, false);
        if frame.len() > 64 * 1024 {
            self.voice_error("听写文本过长，请分段听写。");
        } else if !self.push_server.push_commit_to_token(origin.token, &frame) {
            self.voice_error("原输入框已关闭，本次听写已取消。");
        }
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
        if !self.voice_origin_current(origin) {
            self.dismiss_voice(state);
            return;
        }
        if idx >= state.candidates.len() {
            return;
        }
        if let Some(text) = review.choose(idx) {
            self.dismiss_voice(state);
            self.voice_commit(origin, text, state.chinese_mode);
        } else {
            self.render_voice(state);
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
        if !self.voice_origin_current(origin) {
            self.dismiss_voice(&mut state);
            return None;
        }
        let key = data.key_code;
        if data.modifiers & (MOD_SHORTCUT | MOD_SHIFT) != 0 {
            self.dismiss_voice(&mut state);
            return None;
        }
        let (start, end) = self.page_range(&state);
        match key {
            keymap::VK_ESCAPE | keymap::VK_BACK => self.dismiss_voice(&mut state),
            keymap::VK_SPACE | keymap::VK_RETURN => {
                let i = self.highlighted_global_index(&state);
                self.voice_pick(&mut state, i);
            }
            0x31..=0x39 => {
                let i = start + (key - 0x31) as usize;
                if i < end {
                    self.voice_pick(&mut state, i);
                }
            }
            keymap::VK_PRIOR => {
                self.page_prev(&mut state);
                self.notify_ui_update(&state);
            }
            keymap::VK_NEXT => {
                self.page_next(&mut state);
                self.notify_ui_update(&state);
            }
            keymap::VK_LEFT | keymap::VK_UP => {
                state.selected_index = state.selected_index.saturating_sub(1);
                self.notify_ui_update(&state);
            }
            keymap::VK_RIGHT | keymap::VK_DOWN => {
                state.selected_index =
                    (state.selected_index + 1).min((end - start).saturating_sub(1));
                self.notify_ui_update(&state);
            }
            _ => {
                self.dismiss_voice(&mut state);
                return None;
            }
        }
        Some(KeyAction::Consumed)
    }
}
