//! Windows 语音触发键和试打输入框。键位与全局自定义按键使用同一份配置。
use std::cell::RefCell;
use std::rc::Rc;

use windui::prelude::*;

use crate::pages::dict::reactive::reactive_effect;
use crate::state::AppState;
use crate::voice_binding;
use crate::widgets::{page, section, setting_row_desc_signal};

fn key_label(key: &str) -> String {
    match key.trim().to_ascii_lowercase().as_str() {
        "rctrl" | "rcontrol" => "轻点右 Ctrl".into(),
        "lctrl" | "lcontrol" => "轻点左 Ctrl".into(),
        "rshift" => "轻点右 Shift".into(),
        "lshift" => "轻点左 Shift".into(),
        key => crate::manifest::format_hotkey(key),
    }
}

fn summary(st: &AppState) -> String {
    if !st.schema_mgr.key_actions_loaded.get() {
        return "等待输入服务读取按键设置".into();
    }
    let keys = voice_binding::keys(st);
    if keys.is_empty() {
        "已关闭".into()
    } else {
        keys.iter()
            .map(|key| key_label(key))
            .collect::<Vec<_>>()
            .join("、")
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
            for key in ["rctrl", "lctrl", "ctrl+shift+y"] {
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
                        wind_config::hotkey::parse_hotkey(k)
                            == wind_config::hotkey::parse_hotkey(key)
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
                .enabled_when(move || draft.with(|v| v.contains('+')))
                .on_click(move |ctx| {
                    let key = draft.get().trim().to_ascii_lowercase();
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
    let tasks = state.net.clone();
    let window = Rc::downgrade(app);
    let practice = Element::col()
        .width_match()
        .spacing(8)
        .padding_xy(0, 8)
        .child(note("焦点进入输入框时，会执行上面的命令一次。"))
        .child(
            Element::text_input(sample, "点这里开始试说…")
                .width_match()
                .multiline()
                .wrap(true)
                .height(84)
                .on_focus(move |_| {
                    if commit().is_ok() {
                        let window = window.clone();
                        tasks.spawn(
                            |_| crate::rpc::run_voice_test(),
                            move |result| {
                                let Some(app) = window.upgrade() else { return };
                                let state = app.borrow();
                                if !state.main_window_closed.get() {
                                    if let Err(error) =
                                        result.unwrap_or_else(|| Err("执行语音命令失败。".into()))
                                    {
                                        state.notify_err(error);
                                    }
                                }
                            },
                        );
                    }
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

fn note(text: &str) -> Element {
    Element::label(text)
        .width_match()
        .font_size(12.5)
        .fg_role(Role::TextMuted)
}

#[cfg(test)]
mod tests {
    use super::*;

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
