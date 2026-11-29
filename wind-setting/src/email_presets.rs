//! 在词库管理中逐项选择预置邮箱域名；个人后缀沿用补全列表的添加、编辑和删除。
use serde_json::{Value, json};
use wind_config::BUILTIN_EMAIL_SUFFIXES;
use windui::prelude::*;

use crate::{
    config::Config, dialogs::field_dialogs::build_group_dialog_shell_dyn_sized, state::AppState,
};

pub(crate) const KEY: &str = "input.email.suffixes";

fn rank(domain: &str) -> Option<usize> {
    BUILTIN_EMAIL_SUFFIXES
        .iter()
        .position(|s| s.eq_ignore_ascii_case(domain))
}

fn contains(domains: &[String], domain: &str) -> bool {
    domains.iter().any(|s| s.eq_ignore_ascii_case(domain))
}

// Keep the configured order (including custom domains); insert a re-enabled
// preset just before the next built-in with a later factory rank.
fn set_domain(domains: &mut Vec<String>, domain: &str, enabled: bool) {
    if !enabled {
        domains.retain(|s| !s.eq_ignore_ascii_case(domain));
    } else if !contains(domains, domain) {
        let insert_at = rank(domain)
            .and_then(|n| domains.iter().position(|s| rank(s).is_some_and(|i| i > n)))
            .unwrap_or(domains.len());
        domains.insert(insert_at, domain.to_owned());
    }
}

fn read(cfg: &Config, defaults: &[String]) -> Vec<String> {
    cfg.get_array(KEY)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_else(|| defaults.to_vec())
}

fn extras(domains: &[String]) -> Vec<String> {
    let mut list = Vec::new();
    for domain in domains {
        if rank(domain).is_none() && !contains(&list, domain) {
            list.push(domain.clone());
        }
    }
    list
}

fn checkbox(domain: String, selected: Signal<Vec<String>>) -> Element {
    let name = domain.clone();
    let checked = selected.map(move |items| contains(items, &name));
    Element::checkbox(domain.clone(), checked)
        .small()
        .on_click(move |_| {
            let enabled = !checked.get();
            selected.update(|items| set_domain(items, &domain, enabled));
        })
}

pub(crate) fn control(state: &AppState, cfg: &Config) -> Element {
    let defaults: Vec<String> = state
        .capabilities
        .default_for(KEY)
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_else(|| {
            BUILTIN_EMAIL_SUFFIXES
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        });
    let current = read(cfg, &defaults);
    let other = signal(extras(&current));
    let selected = signal(current);
    state.fields.writers.borrow_mut().push(Box::new(move |c| {
        c.set_path(KEY, json!(selected.get()));
    }));
    state
        .fields
        .getters
        .borrow_mut()
        .insert(KEY.to_owned(), Box::new(move || json!(selected.get())));
    state.fields.loaders.borrow_mut().insert(
        KEY.to_owned(),
        Box::new(move |c| {
            let current = read(c, &defaults);
            other.set(extras(&current));
            selected.set(current);
        }),
    );

    let visible = signal(false);
    state
        .fields
        .dialog_opens
        .borrow_mut()
        .insert(KEY.to_owned(), visible);
    let builtins = BUILTIN_EMAIL_SUFFIXES
        .iter()
        .map(|s| checkbox((*s).to_owned(), selected))
        .collect();
    let old_config = Element::switcher(other, move |list| {
        let cells = list.into_iter().map(|s| checkbox(s, selected)).collect();
        Element::col()
            .width_match()
            .spacing(6)
            .child(
                Element::label("原配置中的其他后缀")
                    .font_size(13.0)
                    .font_weight(600),
            )
            .child(Element::grid(3, 6, cells))
    })
    .visible_when(move || !other.get().is_empty());
    let content = Element::col()
        .width_match()
        .padding_xy(16, 6)
        .spacing(12)
        .child(Element::grid(3, 6, builtins))
        .child(old_config);
    let all = Element::button("全选内置")
        .small()
        .outline_soft()
        .on_click(move |_| {
            selected.update(|items| {
                for domain in BUILTIN_EMAIL_SUFFIXES {
                    set_domain(items, domain, true);
                }
            });
        });
    let none = Element::button("清空内置勾选")
        .small()
        .outline_soft()
        .on_click(move |_| {
            selected.update(|items| items.retain(|s| rank(s).is_none()));
        });
    crate::manifest::register_dialog(
        state,
        build_group_dialog_shell_dyn_sized(
            visible,
            signal("选择内置邮箱后缀".to_string()),
            content,
            vec![all, none],
            492,
            242,
        ),
    );

    let summary = selected.map(|domains| {
        let count = BUILTIN_EMAIL_SUFFIXES
            .iter()
            .filter(|name| contains(domains, name))
            .count();
        format!("已启用 {count}/{}", BUILTIN_EMAIL_SUFFIXES.len())
    });
    Element::row()
        .cross(Align::Center)
        .spacing(8)
        .child(
            Element::label_signal(summary)
                .font_size(13.0)
                .fg_role(Role::TextMuted),
        )
        .child(
            Element::button("选择后缀…")
                .small()
                .outline_soft()
                .on_click(move |_| visible.set(true)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkbox_edits_the_configured_list_immediately() {
        use windui::core::Tree;
        use windui::event::{MouseButton, PointerEvent, PointerKind};
        use windui::geometry::{Point, Size};

        let selected = signal(vec!["work.example".to_owned()]);
        let mut tree = Tree::new();
        let root = checkbox("qq.com".into(), selected)
            .width(150)
            .height(30)
            .build(&mut tree);
        tree.root = Some(root);
        tree.layout_root(Size::new(150, 30), &mut windui::text::NullTextEngine);
        let (mut hover, mut capture) = (None, None);
        for expected in [vec!["work.example", "qq.com"], vec!["work.example"]] {
            for kind in [PointerKind::Down, PointerKind::Up] {
                tree.dispatch_pointer(
                    PointerEvent::single(kind, Point::new(14, 14), MouseButton::Left),
                    &mut hover,
                    &mut capture,
                );
            }
            assert_eq!(selected.get(), expected);
        }
    }

    #[test]
    fn selecting_only_changes_one_domain_and_preserves_legacy_entries_and_order() {
        let mut active = vec![
            "team.example".into(),
            "QQ.COM".into(),
            "outlook.com".into(),
            "work.example".into(),
        ];
        set_domain(&mut active, "qq.com", true);
        assert_eq!(
            active,
            ["team.example", "QQ.COM", "outlook.com", "work.example"]
        );
        set_domain(&mut active, "gmail.com", true);
        assert_eq!(
            active,
            [
                "team.example",
                "QQ.COM",
                "gmail.com",
                "outlook.com",
                "work.example"
            ]
        );
        set_domain(&mut active, "qq.com", false);
        assert_eq!(
            active,
            ["team.example", "gmail.com", "outlook.com", "work.example"]
        );
        active.retain(|s| rank(s).is_none());
        assert_eq!(active, ["team.example", "work.example"]);
    }

    #[test]
    fn empty_selection_survives_load_and_default_reset_uses_the_supplied_configuration() {
        let defaults = vec!["qq.com".to_owned(), "gmail.com".to_owned()];
        let empty = Config::from_value(json!({"input": {"email": {"suffixes": []}}}));
        assert!(read(&empty, &defaults).is_empty());
        assert_eq!(read(&Config::default(), &defaults), defaults);
        let legacy = Config::from_value(
            json!({"input":{"email":{"suffixes":["team.example","GMAIL.COM"]}}}),
        );
        assert_eq!(extras(&read(&legacy, &defaults)), ["team.example"]);
    }
}
