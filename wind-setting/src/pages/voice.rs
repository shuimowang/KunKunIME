//! Windows 语音触发键和试打输入框。键位与全局自定义按键使用同一份配置。
use std::cell::RefCell;
use std::rc::Rc;

use wind_config::hotkey::{VOICE_CTRL_WIN, is_voice_ctrl_win};
use windui::prelude::*;

use crate::pages::dict::reactive::reactive_effect;
use crate::state::AppState;
use crate::voice_binding;
use crate::voice_launch::PracticeResult;
use crate::widgets::{page, section, setting_row_desc_signal};

fn key_label(key: &str) -> String {
    if is_voice_ctrl_win(key) {
        return "左 Ctrl + Win".into();
    }
    match key.trim().to_ascii_lowercase().as_str() {
        "rctrl" | "rcontrol" => "轻点右 Ctrl".into(),
        "lctrl" | "lcontrol" => "轻点左 Ctrl".into(),
        "rshift" => "轻点右 Shift".into(),
        "lshift" => "轻点左 Shift".into(),
        key => crate::manifest::format_hotkey(key),
    }
}

fn custom_key(input: &str) -> String {
    input
        .trim()
        .to_ascii_lowercase()
        .split(['+', '＋'])
        .map(|part| match part.trim() {
            "左 ctrl" | "左ctrl" => "lctrl",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn summary(st: &AppState) -> String {
    if !st.schema_mgr.key_actions_loaded.get() {
        return "等待输入服务读取按键设置".into();
    }
    let keys = voice_binding::keys(st);
    if keys.is_empty() {
        "已关闭".into()
    } else {
        let shortcuts = keys
            .iter()
            .map(|key| key_label(key))
            .collect::<Vec<_>>()
            .join("、");
        if keys.iter().any(|key| is_voice_ctrl_win(key)) {
            format!(
                "{shortcuts} · 使用困困输入法时，同时轻按两键，半秒内松开。避免与其他软件的全局快捷键重复。"
            )
        } else {
            format!("{shortcuts} · 使用困困输入法时生效")
        }
    }
}

/// UTF-8 offsets refer to the untouched transcript. Re-render from it after every choice.
#[derive(Default, Clone)]
struct Review {
    prefix: String,
    result: PracticeResult,
    selected: Vec<Option<String>>,
}

impl Review {
    fn new(prefix: String, result: PracticeResult) -> Self {
        let selected = vec![None; result.corrections.len()];
        Self {
            prefix,
            result,
            selected,
        }
    }

    fn context_label(&self, index: usize) -> String {
        let item = &self.result.corrections[index];
        let text = &self.result.original;
        let before = &text[..item.start];
        let after = &text[item.end..];
        let start = before.char_indices().rev().nth(4).map_or(0, |(pos, _)| pos);
        let end = after
            .char_indices()
            .nth(5)
            .map_or(after.len(), |(pos, _)| pos);
        let excerpt = format!(
            "{}「{}」{}",
            &before[start..],
            &text[item.start..item.end],
            &after[..end]
        );
        format!(
            "第 {} 处 · {}",
            index + 1,
            excerpt.replace(['\n', '\r', '\t'], " ")
        )
    }

    fn choice_label(&self, index: usize, replacement: Option<&str>) -> String {
        let item = &self.result.corrections[index];
        let original = &self.result.original[item.start..item.end];
        let choice = match replacement {
            None => format!("保留「{original}」"),
            Some(word) => format!("{original} → {word}"),
        };
        // 用方向键选择会跳过上下文标题，每个可聚焦项也要能单独辨认。
        if self.result.corrections.len() > 1 {
            format!("第 {} 处 · {choice}", index + 1)
        } else {
            choice
        }
    }

    fn text(&self) -> String {
        let mut out = self.prefix.clone();
        let original = &self.result.original;
        let mut start = 0;
        for (item, selected) in self.result.corrections.iter().zip(&self.selected) {
            out.push_str(&original[start..item.start]);
            out.push_str(
                selected
                    .as_deref()
                    .unwrap_or(&original[item.start..item.end]),
            );
            start = item.end;
        }
        out.push_str(&original[start..]);
        out
    }
}

/// Window-local editing state. Stage only complete expressions, also when the
/// user closes the window without first leaving a focused text input.
#[derive(Clone, Copy)]
pub(crate) struct CommandEditor {
    text: Signal<String>,
    saved: Signal<String>,
    error: Signal<String>,
}

impl CommandEditor {
    pub(crate) fn stage(self, state: &AppState) -> Result<(), String> {
        let text = self.text.get();
        if text == self.saved.get() {
            return Ok(());
        }
        let current = voice_binding::command(state);
        let result = if current != self.saved.get() && current != text {
            Err("运行命令已在其他设置中更改，请先点「撤销更改」读取最新值。".into())
        } else {
            voice_binding::set_command(state, &text)
        };
        self.error
            .set(result.as_ref().err().cloned().unwrap_or_default());
        result?;
        let normalized = voice_binding::command(state);
        self.text.set(normalized.clone());
        self.saved.set(normalized);
        Ok(())
    }

    fn commit(self, state: &mut AppState) -> Result<(), String> {
        self.stage(state)?;
        if !state.schema_mgr.key_actions_loaded.get() || !state.flush_autosave() {
            let message = "运行命令未保存，请检查与输入服务的连接。".to_owned();
            self.error.set(message.clone());
            return Err(message);
        }
        self.error.set(String::new());
        Ok(())
    }
}

pub(crate) fn build(app: &Rc<RefCell<AppState>>) -> Element {
    voice_binding::register(&app.borrow());
    let status = signal(summary(&app.borrow()));
    let command_text = signal(voice_binding::command(&app.borrow()));
    let saved_command = signal(command_text.get());
    let command_error = signal(String::new());
    let editor = CommandEditor {
        text: command_text,
        saved: saved_command,
        error: command_error,
    };
    app.borrow().fields.voice_command_editor.set(Some(editor));
    let (watch, refresh) = (app.clone(), app.clone());
    let sync = reactive_effect(
        move || voice_binding::revision(&watch.borrow()),
        move || {
            let model = refresh.borrow();
            status.set(summary(&model));
            let command = voice_binding::command(&model);
            if command != saved_command.get() && command_text.get() == saved_command.get() {
                command_text.set(command.clone());
                saved_command.set(command);
                command_error.set(String::new());
            }
        },
    );
    let editing = signal(false);
    let draft = signal(String::new());
    let menu_app = app.clone();
    let state = app.borrow();
    let loaded = state.schema_mgr.key_actions_loaded.clone();
    let menu = Element::button("更改触发键")
        .small()
        .outline_soft()
        .enabled_when(move || loaded.get())
        .on_click(move |ctx| {
            let current = voice_binding::keys(&menu_app.borrow());
            let mut items = Vec::new();
            for key in ["rctrl", VOICE_CTRL_WIN, "lctrl", "ctrl+shift+y"] {
                let app = menu_app.clone();
                items.push(MenuItem::run(
                    key_label(key),
                    move |ctx| {
                        if let Err(message) = voice_binding::set_key(&app.borrow(), Some(key)) {
                            ctx.toast_err(message);
                        } else {
                            editing.set(false);
                        }
                    },
                    current.iter().any(|k| {
                        if key == VOICE_CTRL_WIN {
                            is_voice_ctrl_win(k)
                        } else {
                            wind_config::hotkey::parse_hotkey(k)
                                == wind_config::hotkey::parse_hotkey(key)
                        }
                    }),
                ));
            }
            let custom = current
                .iter()
                .find(|k| k.contains('+'))
                .cloned()
                .unwrap_or_default();
            items.push(MenuItem::run(
                "自定义组合键…",
                move |_| {
                    draft.set(custom.clone());
                    editing.set(true);
                },
                false,
            ));
            items.push(MenuItem::separator());
            let app = menu_app.clone();
            items.push(MenuItem::run(
                "关闭语音快捷键",
                move |ctx| {
                    if let Err(message) = voice_binding::set_key(&app.borrow(), None) {
                        ctx.toast_err(message);
                    } else {
                        editing.set(false);
                    }
                },
                current.is_empty(),
            ));
            ctx.show_dropdown_menu(ctx.bounds(), items);
        });
    let apply = app.clone();
    let custom = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(8)
        .child(Element::text_input(draft, "输入组合键，例如 Ctrl+Shift+Y").weight(1.0))
        .child(
            Element::button("应用")
                .small()
                .enabled_when(move || draft.with(|v| v.contains(['+', '＋'])))
                .on_click(move |ctx| {
                    let key = custom_key(&draft.get());
                    match voice_binding::set_key(&apply.borrow(), Some(&key)) {
                        Ok(()) => editing.set(false),
                        Err(message) => ctx.toast_err(message),
                    }
                }),
        )
        .child(
            Element::button("取消")
                .small()
                .outline_soft()
                .on_click(move |_| editing.set(false)),
        )
        .visible_when(move || editing.get());
    let key_row = Element::col()
        .width_match()
        .spacing(6)
        .child(setting_row_desc_signal("语音触发键", status, menu))
        .child(custom);

    let enter = app.clone();
    let commit = move || editor.commit(&mut enter.borrow_mut());
    let leave_editor = commit.clone();
    let save_button = commit.clone();
    let revert = app.clone();
    let apply_quicker = commit.clone();
    let can_edit = state.schema_mgr.key_actions_loaded.clone();
    let can_save = can_edit.clone();
    let can_test = can_edit.clone();
    let can_use_quicker = can_edit.clone();
    let command_row = Element::col()
        .width_match()
        .spacing(6)
        .padding_xy(0, 8)
        .child(
            Element::row()
                .width_match()
                .cross(Align::Center)
                .spacing(8)
                .child(Element::label("运行命令").font_size(14.0).weight(1.0))
                .child(
                    Element::button("使用 Quicker 动作")
                        .small()
                        .outline_soft()
                        .tooltip("需要先在 Quicker 中安装「困困输入法」动作。点击后将替换当前命令。")
                        .enabled_when(move || can_use_quicker.get())
                        .on_click(move |_| {
                            command_text.set(voice_binding::quicker_command(&command_text.get()));
                            let _ = apply_quicker();
                        }),
                )
                .child(
                    Element::button("撤销更改")
                        .small()
                        .outline_soft()
                        .visible_when(move || {
                            !command_error.get().is_empty()
                                && command_text.get() != saved_command.get()
                        })
                        .on_click(move |_| {
                            let value = voice_binding::command(&revert.borrow());
                            command_text.set(value.clone());
                            saved_command.set(value);
                            command_error.set(String::new());
                        }),
                )
                .child(
                    Element::button("保存命令")
                        .small()
                        .outline_soft()
                        .enabled_when(move || {
                            can_save.get() && (command_text.get() != saved_command.get()
                                || !command_error.get().is_empty())
                        })
                        .on_click(move |_| {
                            let _ = save_button();
                        }),
                ),
        )
        .child(Element::label("使用 Quicker 需安装「困困输入法」动作。也可填写其他听写程序的路径和参数，程序结束时请通过标准输出返回 UTF-8 文本。")
            .width_match().max_lines(3).font_size(12.5).fg_role(Role::TextMuted))
        .child(
            Element::text_input(command_text, r#"例如 "D:\听写\听写.exe" --stdout"#)
                .width_match()
                .multiline()
                .wrap(true)
                .height(66)
                .enabled_when(move || can_edit.get())
                .on_commit(move |_| {
                    let _ = leave_editor();
                }),
        )
        .child(
            Element::label_signal(command_error)
                .width_match()
                .fg_role(Role::Danger)
                .visible_when(move || !command_error.get().is_empty()),
        );

    let sample = signal(String::new());
    let test_hint = signal(String::new());
    let test_attempt = signal(0u64);
    let tasks = state.net.clone();
    let running = signal(None);
    let review = signal(Review::default());
    let review_revision = signal(0u64);
    let tab = state.tab;
    let dictionary_visible = state.dictionary_visible;
    let dictionary_app = Rc::downgrade(app);
    let cancel_tasks = tasks.clone();
    let blur_tasks = tasks.clone();
    let clear_tasks = tasks.clone();
    let practice = Element::col()
        .width_match()
        .spacing(8)
        .padding_xy(0, 8)
        .child(
            Element::label("先在上方选择 Quicker 动作或填写命令，再到这里试说。")
                .width_match()
                .font_size(12.5)
                .max_lines(2)
                .fg_role(Role::TextMuted)
                .visible_when(move || command_text.with(|cmd| cmd.trim().is_empty())),
        )
        .child(
            Element::label(
                "点击或按 Tab 移入试说框都会运行一次上方命令，移出后再次进入会重新启动。",
            )
            .width_match()
            .font_size(12.5)
            .max_lines(2)
            .fg_role(Role::TextMuted)
            .visible_when(move || command_text.with(|cmd| !cmd.trim().is_empty())),
        )
        .child(
            Element::label_signal(test_hint)
                .width_match()
                .font_size(12.5)
                .max_lines(3)
                .fg_role(Role::TextMuted)
                .visible_when(move || {
                    !test_hint.get().is_empty() && command_text.with(|cmd| !cmd.trim().is_empty())
                }),
        )
        .child(
            Element::text_input(sample, "识别结果会显示在这里")
                .width_match()
                .multiline()
                .wrap(true)
                .height(84)
                .enabled_when(move || {
                    can_test.get() && command_text.with(|cmd| !cmd.trim().is_empty())
                })
                .on_focus(move |_| {
                    if let Some(id) = running.get() {
                        cancel_tasks.cancel(id);
                    }
                    running.set(None);
                    review.set(Review::default());
                    let attempt = test_attempt.get().wrapping_add(1);
                    test_attempt.set(attempt);
                    if let Err(error) = commit() {
                        test_hint.set(error);
                        return;
                    }
                    if saved_command.get().is_empty() {
                        test_hint.set("请先在上方填写运行命令，再点这里试说。".into());
                        return;
                    }
                    test_hint.set("正在等听写程序返回文字…".into());
                    let page_version = tab.version();
                    let dict_version = dictionary_visible.version();
                    let sample_version = sample.version();
                    let id = tasks.spawn(crate::rpc::run_voice_test, move |result| {
                        if test_attempt.try_get() != Some(attempt) {
                            return;
                        }
                        running.try_set(None);
                        if tab.version() != page_version
                            || dictionary_visible.version() != dict_version
                            || sample.version() != sample_version
                        {
                            test_hint.try_set("试说已取消，输入框内容已保留。".into());
                            return;
                        }
                        let message = match result {
                            Some(Ok(result)) if result.original.is_empty() => {
                                "本次听写没有返回文字。".into()
                            }
                            Some(Ok(result)) => {
                                let message = if result.corrections.is_empty() {
                                    "已填入识别原文。"
                                } else {
                                    "原文已填入，可从「校对建议」逐处选择。"
                                };
                                let message = format!(
                                    "{message}{}",
                                    result.warning.as_deref().unwrap_or_default()
                                );
                                let next = Review::new(sample.get(), result);
                                sample.set(next.text());
                                review_revision.set(sample.version());
                                review.set(next);
                                message
                            }
                            Some(Err(error)) => error,
                            None => "未能执行语音命令。".to_owned(),
                        };
                        test_hint.try_set(message);
                    });
                    running.set(Some(id));
                })
                .on_blur(move |_| {
                    if let Some(id) = running.get() {
                        blur_tasks.cancel(id);
                        running.set(None);
                        test_attempt.update(|n| *n = n.wrapping_add(1));
                        test_hint.set("试说已取消，点入输入框可以重新开始。".into());
                    }
                }),
        )
        .child(
            Element::row()
                .spacing(8)
                .child(
                    Element::button("校对建议")
                        .small()
                        .visible_when(move || {
                            review.with(|r| !r.result.corrections.is_empty())
                                && sample.version() == review_revision.get()
                        })
                        .on_click(move |ctx| {
                            let revision = review_revision.get();
                            let state = review.get();
                            let mut items = Vec::new();
                            for (index, item) in state.result.corrections.iter().enumerate() {
                                let selected = state.selected[index].as_deref();
                                if index > 0 {
                                    items.push(MenuItem::separator());
                                }
                                if state.result.corrections.len() > 1 {
                                    items.push(
                                        MenuItem::run(state.context_label(index), |_| {}, false)
                                            .enabled(false),
                                    );
                                }
                                for option in std::iter::once(None)
                                    .chain(item.alternatives.iter().map(|s| Some(s.as_str())))
                                {
                                    let label = state.choice_label(index, option);
                                    let is_selected = selected == option;
                                    let replacement = option.map(str::to_owned);
                                    items.push(MenuItem::run(
                                        label,
                                        move |_| {
                                            let mut current = review.get();
                                            if revision != sample.version()
                                                || current.text() != sample.get()
                                                || index >= current.selected.len()
                                            {
                                                return;
                                            }
                                            current.selected[index] = replacement.clone();
                                            sample.set(current.text());
                                            review_revision.set(sample.version());
                                            review.set(current);
                                        },
                                        is_selected,
                                    ));
                                }
                            }
                            ctx.show_dropdown_menu(ctx.bounds(), items);
                        }),
                )
                .child(
                    Element::button("清空试打文字")
                        .small()
                        .outline_soft()
                        .enabled_when(move || sample.with(|s| !s.is_empty()))
                        .on_click(move |_| {
                            if let Some(id) = running.get() {
                                clear_tasks.cancel(id);
                                running.set(None);
                            }
                            test_attempt.update(|n| *n = n.wrapping_add(1));
                            review.set(Review::default());
                            sample.set(String::new());
                            test_hint.set(String::new());
                        }),
                ),
        );

    page(
        Element::col()
            .width_match()
            .spacing(18)
            .child(crate::search::anchor::wrap(
                section("语音输入", vec![key_row, command_row]),
                "voice:settings",
                state.jump,
            ))
            .child(section("试说一句", vec![practice]))
            .child(
                Element::row()
                    .width_match()
                    .cross(Align::Center)
                    .spacing(12)
                    .child(
                        Element::label("勾选「用于语音输入」的个人拼音词库会提供同音校对建议，是否替换由你决定。")
                            .font_size(12.0).fg_role(Role::TextMuted).max_lines(3).weight(1.0),
                    )
                    .child(
                        Element::button("管理校对词库")
                            .small()
                            .outline_soft()
                            .on_click(move |_| {
                                if let Some(app) = dictionary_app.upgrade() {
                                    app.borrow().route_dict_target(crate::cli::DictTarget {
                                        schema: "pinyin".into(),
                                        tab: Some(crate::pages::dict::spec::LogicalTab::UserDict),
                                        error: None,
                                    });
                                }
                            }),
                    ),
            )
            .child(sync),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_review_applies_each_choice_to_the_original_span() {
        let mut review = Review::new(
            "试说：".into(),
            PracticeResult {
                original: "沈燕遇见沈燕".into(),
                corrections: vec![
                    crate::voice_launch::Correction {
                        start: 0,
                        end: 6,
                        alternatives: vec!["沈砚".into()],
                    },
                    crate::voice_launch::Correction {
                        start: 12,
                        end: 18,
                        alternatives: vec!["沈彦之".into()],
                    },
                ],
                warning: None,
            },
        );
        assert_eq!(review.text(), "试说：沈燕遇见沈燕");
        assert_eq!(review.context_label(0), "第 1 处 · 「沈燕」遇见沈燕");
        assert_eq!(review.context_label(1), "第 2 处 · 沈燕遇见「沈燕」");
        review.selected[1] = Some("沈彦之".into());
        review.selected[0] = Some("沈砚".into());
        assert_eq!(review.text(), "试说：沈砚遇见沈彦之");
        review.selected[0] = None;
        assert_eq!(review.text(), "试说：沈燕遇见沈彦之");
    }

    #[test]
    fn voice_review_choices_identify_repeated_spans_without_numbering_one_span() {
        let correction = |start| crate::voice_launch::Correction {
            start,
            end: start + "沈燕".len(),
            alternatives: vec!["沈砚".into()],
        };
        let mut review = Review::new(
            String::new(),
            PracticeResult {
                original: "沈燕又见沈燕".into(),
                corrections: vec![correction(0), correction("沈燕又见".len())],
                warning: None,
            },
        );
        assert_eq!(review.choice_label(0, None), "第 1 处 · 保留「沈燕」");
        assert_eq!(review.choice_label(1, None), "第 2 处 · 保留「沈燕」");
        assert_eq!(review.choice_label(0, Some("沈砚")), "第 1 处 · 沈燕 → 沈砚");
        assert_eq!(review.choice_label(1, Some("沈砚")), "第 2 处 · 沈燕 → 沈砚");
        review.result.corrections.truncate(1);
        assert_eq!(review.choice_label(0, None), "保留「沈燕」");
        assert_eq!(review.choice_label(0, Some("沈砚")), "沈燕 → 沈砚");
    }

    #[test]
    fn left_ctrl_win_label_and_custom_input_match_the_service_key() {
        assert_eq!(custom_key("左 Ctrl＋Win"), VOICE_CTRL_WIN);
        assert!(is_voice_ctrl_win(&custom_key("Win + 左 Ctrl")));
        assert_eq!(key_label(VOICE_CTRL_WIN), "左 Ctrl + Win");
        assert_eq!(custom_key("Ctrl + Shift + Y"), "ctrl+shift+y");
    }

    #[test]
    fn closing_with_a_focused_command_stages_the_edit_and_keeps_invalid_drafts_open() {
        let mut state = AppState::empty();
        voice_binding::register(&state);
        state.schema_mgr.key_actions_loaded.set(true);
        let editor = CommandEditor {
            text: signal("proc.run(".to_owned()),
            saved: signal(voice_binding::command(&state)),
            error: signal(String::new()),
        };
        state.fields.voice_command_editor.set(Some(editor));
        assert!(!crate::finish_settings_close(&mut state));
        assert!(!editor.error.get().is_empty());
        assert_eq!(voice_binding::command(&state), editor.saved.get());

        let valid = r#"proc.run("C:/voice-test/app.exe", "dictate")"#;
        editor.text.set(valid.into());
        assert!(crate::finish_settings_close(&mut state));
        assert_eq!(voice_binding::command(&state), valid);
        assert_eq!(editor.saved.get(), valid);
    }
}
