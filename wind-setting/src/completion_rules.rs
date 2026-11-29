//! 快捷输入历史的设置直接使用快捷输入页登记的同一份状态。
use crate::pages::dict::spec::WordCategory;
use crate::state::AppState;
use windui::prelude::*;

pub(crate) const HISTORY_LIMIT: &str = "schema.quick_input.history_max";
pub(crate) const HISTORY_MEMBER: &str = "quick_input.history";
const SOURCES: &str = "schema.mix_modes#members";

pub(crate) fn quick_history_controls(state: &AppState) -> (Element, crate::widgets::Vis) {
    let mut controls = Element::col().width_match().spacing(6);
    let mut shown = Vec::new();
    for (key, label, control) in [
        (
            SOURCES,
            "自动记录快捷输入历史",
            state
                .fields
                .quick_history_enabled
                .get()
                .map(Element::switch),
        ),
        (
            HISTORY_LIMIT,
            "历史条数上限",
            state.manifest.get(HISTORY_LIMIT).and_then(|item| {
                state
                    .fields
                    .quick_history_limit
                    .get()
                    .map(|value| crate::manifest::number_editor(item, value))
            }),
        ),
    ] {
        if let (Some(item), Some(control)) = (state.manifest.get(key), control) {
            let visible = crate::manifest::row_vis(state, key, &item.group, &item.section);
            shown.push(visible.clone());
            controls = controls.child(
                Element::row()
                    .width_match()
                    .cross(Align::Center)
                    .spacing(10)
                    .child(Element::label(label).font_size(14.0).weight(1.0))
                    .child(control)
                    .visible_when(move || visible()),
            );
        }
    }
    let mgr = state.dict_mgr.clone();
    let visible: crate::widgets::Vis = std::rc::Rc::new(move || {
        mgr.current_category() == WordCategory::QuickHistory
            && shown.iter().any(|visible| visible())
    });
    (controls, visible)
}
