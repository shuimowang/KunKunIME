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

pub(crate) fn build(app: &Rc<RefCell<AppState>>) -> Element {
    let status = signal(summary(&app.borrow()));
    let (watch, refresh) = (app.clone(), app.clone());
    let sync = reactive_effect(
        move || voice_binding::revision(&watch.borrow()),
        move || status.set(summary(&refresh.borrow())),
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

    let about = Element::col().width_match().padding_xy(0, 8).spacing(4)
        .child(Element::label("Quicker 在线语音识别").font_size(14.0))
        .child(note("需要 Quicker 2.3.51 或更新版本，以及支持 voice 参数的「困困输入法」动作。首次使用时，Quicker 会提示登录并授权上传录音。"))
        .child(note("要调整停顿时长，可在该动作的「语音输入」分支中编辑「录制声音/语音识别」步骤。"));

    let sample = signal(String::new());
    let practice = Element::col()
        .width_match()
        .spacing(8)
        .padding_xy(0, 8)
        .child(note(
            "切到困困输入法，点下面的输入框，再按触发键说话。停顿后，识别文字会填入框内。",
        ))
        .child(
            Element::text_input(sample, "点这里，试说一句话…")
                .width_match()
                .multiline()
                .wrap(true)
                .height(84),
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
                section("语音输入", vec![key_row, about]),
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
