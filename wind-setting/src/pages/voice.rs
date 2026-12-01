//! Windows 语音触发键和试打输入框。键位与全局自定义按键使用同一份配置。
use std::cell::RefCell;
use std::rc::Rc;

use wind_config::hotkey::{VOICE_CTRL_WIN, is_voice_ctrl_win};
use windui::prelude::*;

use crate::pages::dict::reactive::reactive_effect;
use crate::state::AppState;
use crate::voice_binding;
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
        let shortcuts = keys.iter()
            .map(|key| key_label(key))
            .collect::<Vec<_>>()
            .join("、");
        if keys.iter().any(|key| is_voice_ctrl_win(key)) {
            format!("{shortcuts} · 使用困困输入法时，轻按两键并在半秒内松开。若 Chatterfly 也用这组全局键，请在其中一处换键。")
        } else {
            format!("{shortcuts} · 使用困困输入法时生效")
        }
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
    let can_edit = state.schema_mgr.key_actions_loaded.clone();
    let can_save = can_edit.clone();
    let command_row = Element::col()
        .width_match()
        .spacing(6)
        .padding_xy(0, 8)
        .child(
            Element::row()
                .width_match()
                .cross(Align::Center)
                .child(Element::label("运行命令").font_size(14.0).weight(1.0))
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
                        .enabled_when(move || can_save.get())
                        .on_click(move |_| {
                            let _ = save_button();
                        }),
                ),
        )
        .child(
            Element::text_input(command_text, r#"例如 proc.run("程序路径", "参数")"#)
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
    let test_hint = signal("点入输入框会执行上面的命令一次。".to_owned());
    let test_attempt = signal(0u64);
    let tasks = state.net.clone();
    let practice = Element::col()
        .width_match()
        .spacing(8)
        .padding_xy(0, 8)
        .child(Element::label_signal(test_hint).width_match().font_size(12.5).fg_role(Role::TextMuted))
        .child(
            Element::text_input(sample, "点这里开始试说…")
                .width_match()
                .multiline()
                .wrap(true)
                .height(84)
                .on_focus(move |_| {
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
                    test_hint.set("正在启动语音命令…".into());
                    tasks.spawn(
                        |_| crate::rpc::run_voice_test(),
                        move |result| {
                            // A late reply belongs to the field that started it.
                            if test_attempt.try_get() == Some(attempt) {
                                let message = match result {
                                    Some(Ok(())) => "已执行语音命令，听写结果会由所选程序填入。".to_owned(),
                                    Some(Err(error)) => error,
                                    None => "未能执行语音命令。".to_owned(),
                                };
                                test_hint.try_set(message);
                            }
                        },
                    );
                }),
        )
        .child(
            Element::row().child(
                Element::button("清空试打文字")
                    .small()
                    .outline_soft()
                    .enabled_when(move || sample.with(|s| !s.is_empty()))
                    .on_click(move |_| sample.set(String::new())),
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
            .child(sync),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
