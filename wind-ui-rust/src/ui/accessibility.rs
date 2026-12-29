//! Windows widget semantics. The host attaches bounds, names from surrounding
//! labels, the actual focus, and inherited disabled state when building the tree.

use accesskit::{Action, Node, Orientation, Role};

pub(super) fn control(role: Role, label: &str) -> Node {
    let mut node = Node::new(role);
    if !label.trim().is_empty() {
        node.set_label(label);
    }
    node.add_action(Action::Focus);
    node
}

pub(super) fn clickable(role: Role, label: &str) -> Node {
    let mut node = control(role, label);
    node.add_action(Action::Click);
    node
}

pub(super) fn toggle(role: Role, label: &str, checked: bool) -> Node {
    let mut node = clickable(role, label);
    node.set_toggled(checked.into());
    node
}

pub(super) fn expandable(role: Role, label: &str, open: bool) -> Node {
    let mut node = control(role, label);
    node.set_expanded(open);
    node.add_action(if open {
        Action::Collapse
    } else {
        Action::Expand
    });
    node
}

/// One tab stop with keyboard selection, matching how TabBar and SegmentedControl
/// handle input. Expose the active choice as the value, not as the control label.
pub(super) fn choices(
    role: Role,
    options: Vec<String>,
    selected: usize,
    prev: bool,
    next: bool,
) -> Node {
    let mut node = control(role, "");
    node.set_orientation(Orientation::Horizontal);
    if let Some(value) = options.get(selected) {
        node.set_value(value.as_str());
        node.set_description(format!(
            "第 {} 项，共 {} 项。左右键切换。{}",
            selected + 1,
            options.len(),
            options.join("、")
        ));
        if prev {
            node.add_action(Action::Decrement);
        }
        if next {
            node.add_action(Action::Increment);
        }
    } else {
        node.set_disabled();
    }
    node
}

pub(super) fn range(node: &mut Node, value: f64, min: f64, max: f64, step: f64) {
    node.set_numeric_value(value);
    node.set_min_numeric_value(min);
    node.set_max_numeric_value(max);
    node.set_numeric_value_step(step);
    if value > min {
        node.add_action(Action::Decrement);
    }
    if value < max {
        node.add_action(Action::Increment);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Widget;
    use crate::signal::signal;
    use crate::ui::{
        containers::{TabBar, TabItem},
        inputs::{CheckBox, RadioButton, Slider, Switch, TextInput},
        link::Link,
        progress::ProgressBar,
        segmented::SegmentedControl,
        select::Dropdown,
        window_buttons::{WindowButton, WindowButtonKind},
        Button, Label,
    };
    use accesskit::Toggled;

    #[test]
    fn accessibility_dynamic_names_and_toggle_state_follow_the_widget() {
        let text = signal(String::from("开始"));
        let button = Button::new(text);
        let label = Label::new(text);
        assert_eq!(button.accessibility_node().unwrap().label(), Some("开始"));
        text.set("结束".into());
        let action = button.accessibility_node().unwrap();
        assert_eq!(action.label(), Some("结束"));
        assert!(action.supports_action(Action::Click));
        assert_eq!(label.accessibility_node().unwrap().value(), Some("结束"));
        let flag = signal(false);
        let check = CheckBox::new("用于语音输入", flag);
        let switch = Switch::new(flag);
        assert_eq!(
            check.accessibility_node().unwrap().toggled(),
            Some(Toggled::False)
        );
        flag.set(true);
        let checked = check.accessibility_node().unwrap();
        assert_eq!(checked.label(), Some("用于语音输入"));
        assert_eq!(checked.toggled(), Some(Toggled::True));
        assert_eq!(
            switch.accessibility_node().unwrap().toggled(),
            Some(Toggled::True)
        );
        let radio = RadioButton::new("拼音", signal(1), 1);
        assert_eq!(
            radio.accessibility_node().unwrap().toggled(),
            Some(Toggled::True)
        );
    }

    #[test]
    fn accessibility_password_never_exposes_plaintext_or_length() {
        let value = signal(String::from("不应出现在读屏树中的样例"));
        let mut field = TextInput::new(value, "输入密码");
        field.config_mut().password = true;
        let protected = field.accessibility_node().unwrap();
        assert_eq!(protected.role(), Role::PasswordInput);
        assert_eq!(protected.placeholder(), Some("输入密码"));
        assert!(protected.supports_action(Action::Focus));
        assert!(!protected.supports_action(Action::SetValue));
        assert!(protected.value().is_none() && protected.label().is_none());
        assert!(!format!("{protected:?}").contains(&value.get()));
        field.config_mut().password = false;
        field.config_mut().multiline = true;
        field.config_mut().read_only = true;
        value.set("只读示例".into());
        let plain = field.accessibility_node().unwrap();
        assert_eq!(plain.role(), Role::MultilineTextInput);
        assert!(plain.is_read_only());
        assert_eq!(plain.value(), Some("只读示例"));
    }

    #[test]
    fn accessibility_selected_choices_track_keyboard_navigation() {
        let index = signal(0);
        let segments = SegmentedControl::new(vec!["浅色", "深色"], index);
        let first = segments.accessibility_node().unwrap();
        assert_eq!(first.value(), Some("浅色"));
        assert!(first.supports_action(Action::Increment));
        assert!(!first.supports_action(Action::Decrement));
        index.set(1);
        let last = segments.accessibility_node().unwrap();
        assert_eq!(last.value(), Some("深色"));
        assert!(last.supports_action(Action::Decrement));
        assert!(!last.supports_action(Action::Increment));
        let drop = Dropdown::new(vec!["浅色", "深色"], index);
        let dropdown = drop.accessibility_node().unwrap();
        assert_eq!(dropdown.role(), Role::ComboBox);
        assert_eq!(dropdown.value(), Some("深色"));
        assert_eq!(dropdown.is_expanded(), Some(false));
        assert!(dropdown.supports_action(Action::Expand));
        assert!(!dropdown.supports_action(Action::SetValue));
        let options = signal(Vec::<String>::new());
        let reactive = Dropdown::new_reactive(options, index);
        let empty = reactive.accessibility_node().unwrap();
        assert!(empty.is_disabled() && !empty.supports_action(Action::Expand));
        options.set(vec!["示例".into()]);
        let loaded = reactive.accessibility_node().unwrap();
        assert!(loaded.supports_action(Action::Expand));
        assert_eq!(loaded.value(), Some("示例"));
        let tabs = TabBar::new(vec![TabItem::new("设置"), TabItem::new("词库")], index);
        assert_eq!(tabs.accessibility_node().unwrap().value(), Some("词库"));
    }

    #[test]
    fn accessibility_value_limits_actions_and_window_buttons() {
        let level = signal(0.0);
        let slider = Slider::new(level);
        let low = slider.accessibility_node().unwrap();
        assert_eq!(low.numeric_value_step(), Some(0.05));
        assert!(low.supports_action(Action::Increment));
        assert!(!low.supports_action(Action::Decrement));
        level.set(1.0);
        let high = slider.accessibility_node().unwrap();
        assert_eq!(high.value(), Some("100%"));
        assert!(!high.supports_action(Action::Increment));
        let progress = ProgressBar::determinate(level)
            .accessibility_node()
            .unwrap();
        assert_eq!(progress.numeric_value(), Some(1.0));
        assert!(progress.is_read_only());
        assert!(!progress.supports_action(Action::Increment));
        let close = WindowButton::new(WindowButtonKind::Close)
            .accessibility_node()
            .unwrap();
        assert_eq!(close.label(), Some("关闭窗口"));
        let mut link = Link::new("项目主页");
        link.set_url("https://example.org".into());
        let visit = link.accessibility_node().unwrap();
        assert_eq!(visit.url(), Some("https://example.org"));
        assert_eq!(visit.role(), Role::Link);
    }
}
