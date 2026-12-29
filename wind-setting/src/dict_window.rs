//! 词库管理页，共用设置主窗口与 AppState。

use std::cell::RefCell;
use std::rc::Rc;

use windui::prelude::*;

use crate::pages::dict::spec::{LogicalTab, WordCategory};
use crate::pages::dict::state::DomainKind;
use crate::pages::dict::{category_nav::build_category_nav, view::build_page_for_with_controls};
use crate::search::index::DictionaryTarget;
use crate::state::AppState;

// Unscoped rows also appear for other schemes in the same dictionary category.
// The default destination is where a search from elsewhere opens the setting.
fn placement(section: &str) -> Option<(DictionaryTarget, Option<DomainKind>)> {
    use DictionaryTarget::Category;
    use LogicalTab::*;
    Some(match section {
        "命令短语" => (Category("phrase", PhraseSystem), None),
        "快捷输入" => (Category("quick", QuickFormat), None),
        "邮箱后缀" => (Category("completion", MailSuffix), None),
        "常用网址" => (Category("completion", UrlHistory), None),
        "字符范围" => (Category("charsets", CommonChars), None),
        "候选调整" => (Category("", Shadow), None),
        "个人词库" => (Category("", UserDict), None),
        "词频" => (Category("", Freq), None),
        "拼音用户词库" => (Category("pinyin", UserDict), Some(DomainKind::Pinyin)),
        "拼音词频" => (Category("pinyin", Freq), Some(DomainKind::Pinyin)),
        "英文词频" => (Category("english", Freq), Some(DomainKind::English)),
        "码表词频" => (Category("codetable", Freq), Some(DomainKind::Codetable)),
        "拼音学习" => (Category("pinyin", Temp), Some(DomainKind::Pinyin)),
        "英文学习" => (Category("english", Temp), Some(DomainKind::English)),
        "码表学习" => (Category("codetable", Temp), Some(DomainKind::Codetable)),
        "系统词库" => (DictionaryTarget::System, None),
        _ => return None,
    })
}

pub(crate) fn settings_location(section: &str) -> Option<DictionaryTarget> {
    placement(section).map(|(target, _)| target)
}

fn shows_settings(
    current: (WordCategory, DomainKind),
    target: &DictionaryTarget,
    engine: Option<DomainKind>,
) -> bool {
    let (category, domain) = current;
    if engine.is_some_and(|kind| kind != domain) {
        return false;
    }
    match target {
        DictionaryTarget::System => category == WordCategory::SysDicts,
        DictionaryTarget::Category(_, tab) => {
            tab.category() == category
                || matches!(
                    (tab, category),
                    (LogicalTab::PhraseSystem, WordCategory::PhraseUser)
                        | (LogicalTab::UserDict, WordCategory::UserLib)
                        | (LogicalTab::CommonChars, WordCategory::Charsets)
                )
        }
        _ => false,
    }
}

/// Only reset fields belonging to this data view. A dictionary table's own
/// "恢复默认" operates on its entries and is a separate command.
fn resettable_fields(state: &AppState) -> impl Iterator<Item = &String> {
    let current = (
        state.dict_mgr.current_category(),
        state.dict_mgr.domain_kind(),
    );
    let visible = move |item: &crate::manifest::MItem| {
        !item.hidden
            && !crate::manifest::row_is_user_hidden(
                &state.user_hide_store,
                &item.key,
                &item.group,
                &item.section,
            )
    };
    state
        .manifest
        .order
        .iter()
        .filter(move |key| {
            let Some(item) = state.manifest.get(key) else {
                return false;
            };
            if item.group != "dict" {
                return false;
            }
            let belongs = if current.0 == WordCategory::QuickHistory {
                matches!(
                    key.as_str(),
                    crate::completion_rules::HISTORY_LIMIT | "schema.mix_modes#members"
                )
            } else {
                placement(&item.section).is_some_and(|(target, engine)| shows_settings(current, &target, engine))
            };
            belongs && visible(item) && state.manifest.dialog_host_of(item).is_none_or(visible)
        })
}

pub(crate) fn has_settings_to_reset(state: &AppState) -> bool {
    resettable_fields(state).next().is_some()
}

pub(crate) fn settings_reset_keys(state: &AppState) -> Vec<String> {
    resettable_fields(state).cloned().collect()
}

/// Register each manifest field once, before config loaders and autosave are seeded.
/// Only the settings relevant to the current table occupy any space.
pub(crate) fn settings_controls(state: &AppState) -> Vec<Element> {
    use crate::widgets::{CardItem, Vis};
    // Each category owns its scroll offset, so a visit to the URL settings
    // does not inherit the position of the email editor.
    // Even a custom build with all manifest rows hidden can opt a pinyin
    // library in or out of voice correction.
    let mut groups: Vec<(WordCategory, Vec<(Element, Vis)>)> =
        vec![(WordCategory::UserDict, Vec::new())];
    let mut library_anchors = Vec::new();
    let mut shadow_anchors = Vec::new();
    let mgr = state.dict_mgr.clone();
    let current = mgr
        .table_epoch
        .map(move |_| (mgr.current_category(), mgr.domain_kind()));
    for (section, keys) in state.manifest.sections_of("dict") {
        let Some((target, engine)) = placement(&section) else {
            continue;
        };
        let category = match &target {
            DictionaryTarget::System => WordCategory::SysDicts,
            DictionaryTarget::Category(_, tab) => tab.category(),
            _ => continue,
        };
        if category == WordCategory::UserDict {
            library_anchors.extend(
                keys.iter()
                    .map(|key| crate::search::index::page_anchor(key)),
            );
        } else if category == WordCategory::Shadow {
            shadow_anchors.extend(
                keys.iter()
                    .map(|key| crate::search::index::page_anchor(key)),
            );
        }
        let (rows, head) = crate::manifest::section_rows_split(state, &keys);
        let row_visibility: Vec<_> = rows.iter().map(|r| r.vis.clone()).collect();
        let items = rows
            .into_iter()
            .map(|row| match row.vis {
                Some(vis) => CardItem::RowWhen(row.el, vis),
                None => CardItem::Row(row.el),
            })
            .collect();
        let visible = crate::manifest::section_vis(state, "dict", &section);
        let show: crate::widgets::Vis = Rc::new(move || {
            shows_settings(current.get(), &target, engine)
                && visible()
                && row_visibility
                    .iter()
                    .any(|row| row.as_ref().is_none_or(|visible| visible()))
        });
        let card = crate::widgets::card_items(None, head, items, None);
        if let Some((_, cards)) = groups.iter_mut().find(|(kind, _)| *kind == category) {
            cards.push((card, show));
        } else {
            groups.push((category, vec![(card, show)]));
        }
    }
    let mut panels = Vec::new();
    for (category, cards) in groups {
        let mut stack = Element::col().width_match().spacing(5);
        let mut sections = Vec::new();
        for (card, show) in cards {
            let visible = show.clone();
            stack = stack.child(card.visible_when(move || visible()));
            sections.push(show);
        }
        if category == WordCategory::UserDict {
            panels.extend(library_options(
                state,
                stack,
                sections,
                std::mem::take(&mut library_anchors),
            ));
            continue;
        }
        if category == WordCategory::Shadow {
            panels.extend(shadow_options(
                state,
                stack,
                sections,
                std::mem::take(&mut shadow_anchors),
            ));
            continue;
        }
        let scroll = match category {
            WordCategory::Temp => Element::scroll().width_match().weight(0.43).max_height(100),
            WordCategory::Freq | WordCategory::PhraseSystem => {
                Element::scroll().width_match().weight(0.56).max_height(210)
            }
            _ => Element::scroll().width_match().weight(0.78).max_height(232),
        };
        panels.push(
            scroll
                .child(stack)
                .visible_when(move || sections.iter().any(|show| show())),
        );
    }
    let (history, show_history) = crate::completion_rules::quick_history_controls(state);
    panels.push(history.visible_when(move || show_history()));
    panels
}

/// Share the remaining height with the table; neither a short window nor
/// two-line descriptions may push the last edit/undo target out of view.
fn shadow_options(
    state: &AppState,
    cards: Element,
    sections: Vec<crate::widgets::Vis>,
    anchors: Vec<String>,
) -> [Element; 2] {
    use crate::search::index::{JumpTarget, page_anchor};
    let jump = state.jump;
    let tab = state.tab;
    let show = Rc::new(move || sections.iter().any(|v| v()));
    let show_cards = show.clone();
    let matches_search = move || {
        jump.with(|req| {
            req.as_ref()
                .and_then(|r| r.pending_anchor())
                .is_some_and(|k| anchors.iter().any(|a| a == k))
        })
    };
    let expanded = signal(matches_search());
    let watcher = crate::pages::dict::reactive::reactive_effect(
        move || jump.version(),
        move || {
            if matches_search() {
                expanded.set(true);
            }
        },
    );
    let row = Element::row()
        .cross(Align::Center)
        .width_match()
        .spacing(6)
        .child(
            Element::button(expanded.map(|on| {
                if *on {
                    "收起快捷键"
                } else {
                    "候选快捷键"
                }
                .to_string()
            }))
            .small()
            .outline_soft()
            .tooltip("查看或修改置顶与隐藏候选的快捷键")
            .on_click(move |_| expanded.set(!expanded.get())),
        )
        .child(Element::leaf().weight(1.0))
        .child(
            Element::button("快捷输入选词 →")
                .small()
                .outline_soft()
                .tooltip("前往「快捷输入」，调整该模式的专用选词键")
                .on_click(move |_| {
                    crate::search::jump::request(
                        tab,
                        jump,
                        JumpTarget::DictionaryRow {
                            category: DictionaryTarget::Category("quick", LogicalTab::QuickFormat),
                            row: Box::new(JumpTarget::Row {
                                tab: crate::cli::page_to_index("dict").unwrap_or(0),
                                anchor: page_anchor("keys.quick_input_select"),
                            }),
                        },
                    );
                }),
        );
    [
        Element::stack()
            .width_match()
            .child(row)
            .child(watcher)
            .visible_when(move || show()),
        Element::scroll()
            .width_match()
            .weight(0.35)
            .max_height(156)
            .child(cards)
            .visible_when(move || expanded.get() && show_cards())
            .transition(Presence::fade().slide(0, 3).duration(105, 0)),
    ]
}

/// Keep the table visible when editing words. Search can still open a
/// collapsed setting directly, including when the dictionary mounts lazily.
fn library_options(
    state: &AppState,
    cards: Element,
    sections: Vec<crate::widgets::Vis>,
    anchors: Vec<String>,
) -> [Element; 2] {
    let mgr = state.dict_mgr.clone();
    let jump = state.jump;
    let targets_option = move || {
        jump.with(|request| {
            request.as_ref().and_then(|r| r.pending_anchor())
                .is_some_and(|key| anchors.iter().any(|anchor| anchor == key))
        })
    };
    let expanded = signal(targets_option());
    let open_for_search = crate::pages::dict::reactive::reactive_effect(
        move || jump.version(),
        move || {
            if targets_option() {
                expanded.set(true);
            }
        },
    );
    let has_settings: crate::widgets::Vis = Rc::new(move || sections.iter().any(|show| show()));
    let show_button = has_settings.clone();
    let show_panel = has_settings.clone();
    let row = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(8)
        .child(crate::pages::dict::view::voice_library_toggle(&mgr))
        .child(Element::leaf().weight(1.0))
        .child(
            Element::button(expanded.map(|open| {
                if *open { "收起选项" } else { "词库选项" }.to_owned()
            }))
            .small()
            .outline_soft()
            .tooltip("查看组词设置和打开词库管理的快捷键")
            .visible_when(move || show_button())
            .on_click(move |_| expanded.set(!expanded.get())),
        );
    let panel_mgr = mgr.clone();
    let personal = |m: &crate::pages::dict::state::DictManagerState| {
        matches!(m.current_category(), WordCategory::UserDict | WordCategory::UserLib)
    };
    // Make the expanding panel a sibling of the table. At small heights they
    // divide the remaining space, instead of the panel squeezing out the table.
    [
        Element::stack()
            .width_match()
            .child(row)
            .child(open_for_search)
            .visible_when(move || {
                personal(&mgr) && (mgr.domain_kind() == DomainKind::Pinyin || has_settings())
            }),
        Element::scroll()
            .width_match()
            .weight(0.63)
            .max_height(156)
            .child(cards)
            .visible_when(move || personal(&panel_mgr) && expanded.get() && show_panel())
            .transition(Presence::fade().slide(0, 3).duration(105, 0)),
    ]
}

/// 在固定主导航右侧显示当前范围的分类与词表。
pub fn build_content(app: Rc<RefCell<AppState>>, controls: Vec<Element>) -> Element {
    let mgr = app.borrow().dict_mgr.clone();
    let app_menu = app.clone();
    let sidebar = build_category_nav(&mgr).on_context_menu(move || {
        let mut items = crate::pages::config_import::dictionary_import_menu(&app_menu);
        let back = app_menu.clone();
        items.push(MenuItem::separator());
        items.push(MenuItem::run(
            "返回上页",
            move |_| back.borrow().return_to_settings(),
            false,
        ));
        items
    });

    let body = Element::row()
        .fill()
        .weight(1.0)
        .child(sidebar)
        .child(
            Element::leaf()
                .width(1)
                .height_match()
                .bg_role(Role::Divider),
        )
        .child(build_page_for_with_controls(mgr.clone(), controls).weight(1.0));

    let current = app.clone();
    let body = body.visible_when(move || !current.borrow().awaiting_dict_target());
    let loading = Element::label("正在载入目标词库…")
        .fill()
        .weight(1.0)
        .text_align(Align::Center)
        .fg_role(Role::TextMuted)
        .visible_when(move || app.borrow().awaiting_dict_target());
    Element::col().fill().child(body).child(loading)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windui::core::Tree;
    use windui::event::{MouseButton, PointerEvent, PointerKind};
    use windui::geometry::{Point, Size};

    const W: i32 = crate::MAIN_MIN_W - crate::shell::NAV_W - 1;
    const H: i32 = 600;

    fn build_tree(app: &Rc<RefCell<AppState>>) -> Tree {
        let mut tree = Tree::new();
        let controls = settings_controls(&app.borrow());
        let root = build_content(app.clone(), controls)
            .width(W)
            .height(H)
            .build(&mut tree);
        tree.root = Some(root);
        tree.layout_root(Size::new(W, H), &mut windui::text::NullTextEngine);
        tree
    }

    #[test]
    fn search_opens_personal_settings_and_keeps_them_visible_after_the_jump() {
        use crate::pages::dict::state::GLOBAL_DOMAINS;
        use crate::search::{JumpRequest, index::JumpTarget};
        let state = AppState::empty();
        *state.dict_mgr.schemas.borrow_mut() = vec![crate::state::SchemaInfo {
            id: "pinyin".into(),
            name: "拼音".into(),
            kind: "pinyin".into(),
            ..Default::default()
        }];
        state.dict_mgr.domain.set(GLOBAL_DOMAINS);
        let mut tree = Tree::new();
        let [header, options] = library_options(
            &state,
            Element::label("打开词库管理"),
            vec![Rc::new(|| true)],
            vec!["keys.open_dictionary".into()],
        );
        let root = Element::col().fill()
            .child(header)
            .child(options)
            .child(Element::leaf().width_match().weight(1.0))
            .build(&mut tree);
        tree.root = Some(root);
        let layout = |tree: &mut Tree| {
            tree.layout_root(Size::new(390, 240), &mut windui::text::NullTextEngine);
        };
        layout(&mut tree);
        let settings = tree.get(root).unwrap().children[1];
        assert!(!tree.get(settings).unwrap().effective_visible());
        state.jump.set(Some(JumpRequest {
            target: JumpTarget::Row { tab: 0, anchor: "keys.open_dictionary".into() },
            seq: 1,
            dialog_opened: false,
            flash: true,
        }));
        layout(&mut tree);
        state.jump.set(None);
        layout(&mut tree);
        assert!(tree.get(settings).unwrap().effective_visible());
        tree.layout_root(Size::new(390, 174), &mut windui::text::NullTextEngine);
        let table = tree.get(root).unwrap().children[2];
        assert!(tree.abs_bounds(settings).h >= 40);
        assert!(tree.abs_bounds(table).h >= 80, "leave room for the header and one result");
    }

    #[test]
    fn shadow_table_keeps_first_result_at_minimum_window_height() {
        use crate::pages::dict::state::GLOBAL_DOMAINS;
        use windui::core::NodeId;
        fn find_text(tree: &Tree, id: NodeId, text: &str) -> Option<NodeId> {
            let node = tree.get(id)?;
            if !node.effective_visible() {
                return None;
            }
            if node.widget.display_text().as_deref() == Some(text) {
                return Some(id);
            }
            node.children
                .iter()
                .find_map(|&child| find_text(tree, child, text))
        }
        let _guard = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let st = AppState::empty();
        let mgr = st.dict_mgr.clone();
        *mgr.schemas.borrow_mut() = vec![crate::state::SchemaInfo {
            id: "pinyin".into(),
            name: "拼音".into(),
            kind: "pinyin".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.on_nav_changed();
        mgr.sub_tab.set(mgr.tabs_for_domain().iter().position(|t| *t == LogicalTab::Shadow).unwrap());
        crate::rpc::force_mock_reply(
            "shadow.listPaged",
            Some(serde_json::json!({
                "items":[{"code":"fei","word":"暃","type":"pin","position":6}], "total":1
            })),
        );
        mgr.on_nav_changed();
        mgr.set_sys_narrow(true);
        let mut tree = Tree::new();
        let root =
            crate::pages::dict::view::build_page_for_with_controls(mgr, settings_controls(&st))
                .build(&mut tree);
        tree.root = Some(root);
        let size = Size::new(
            W - crate::pages::dict::category_nav::CATNAV_W - 1,
            crate::MAIN_MIN_H - 45 - 48 - 2,
        );
        for _ in 0..3 {
            tree.layout_root(size, &mut windui::text::NullTextEngine);
        }
        crate::rpc::force_mock_reply("shadow.listPaged", None);
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
        let col = tree.get(root).unwrap().children[0];
        let items = &tree.get(col).unwrap().children;
        let table = items[items.len() - 3];
        let area = tree.abs_bounds(table);
        assert!(
            area.h >= 96,
            "header + one actionable row require 96 DIP, got {area:?}"
        );
        let row = find_text(&tree, table, "fei").expect("visible pin");
        let bounds = tree.abs_bounds(row);
        assert!(bounds.h > 0 && bounds.y + bounds.h <= area.y + area.h);
    }

    #[test]
    fn quick_settings_leave_room_for_formats_in_a_short_window() {
        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let state = AppState::empty();
        state
            .dict_mgr
            .domain
            .set(crate::pages::dict::state::DOMAIN_QUICK);
        state.dict_mgr.on_nav_changed();
        let mut column = Element::col().fill();
        for panel in settings_controls(&state) {
            column = column.child(panel);
        }
        // Space left by the page header, toolbar and footer at the minimum window size.
        let mut tree = Tree::new();
        let root = column
            .child(Element::leaf().width_match().weight(1.0))
            .build(&mut tree);
        tree.root = Some(root);
        tree.layout_root(Size::new(400, 150), &mut windui::text::NullTextEngine);
        let nodes = &tree.get(root).unwrap().children;
        let visible: Vec<_> = nodes
            .iter()
            .copied()
            .filter(|id| tree.get(*id).unwrap().effective_visible())
            .collect();
        assert_eq!(
            visible.len(),
            2,
            "only the quick settings and the format table occupy space"
        );
        assert!(
            tree.abs_bounds(visible[0]).h >= 40,
            "trigger button remains reachable"
        );
        assert!(
            tree.abs_bounds(visible[1]).h >= 78,
            "room for a header and an editable format row"
        );
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    /// 接线守护：在**真实词库窗**的左栏空白处右击，快速导入菜单要真的弹出来。
    ///
    /// 只测菜单内容（`config_import` 里那两条）挡不住本仓最容易犯的错：菜单忘了接、
    /// 或接到了右侧表格上（那里已有行菜单，两者会打架）—— 那些测试照样全绿。
    #[test]
    fn right_clicking_the_sidebar_opens_the_import_menu() {
        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let app = Rc::new(RefCell::new(AppState::empty()));
        let mut tree = build_tree(&app);

        // 分类栏空白右键菜单提供通用导入入口和回到上一设置页的快捷操作。
        let (mut hover, mut capture) = (None, None);
        let res = tree.dispatch_pointer(
            PointerEvent::single(PointerKind::Down, Point::new(100, 300), MouseButton::Right),
            &mut hover,
            &mut capture,
        );
        let menu = res.menu.expect("右击左栏空白应弹出快速导入菜单");
        let labels: Vec<String> = menu
            .items
            .iter()
            .filter(|i| !i.separator)
            .map(|i| i.label.clone())
            .collect();
        assert_eq!(
            labels,
            vec!["从剪贴板导入配置", "导入文件…", "返回上页"],
            "分类栏提供导入与返回操作，实得 {labels:?}"
        );
    }

    /// 右击 (x, y)，返回弹出菜单的项（分隔线记作「─」）。
    fn right_click(tree: &mut Tree, x: i32, y: i32) -> Vec<String> {
        let (mut hover, mut capture) = (None, None);
        let res = tree.dispatch_pointer(
            PointerEvent::single(PointerKind::Down, Point::new(x, y), MouseButton::Right),
            &mut hover,
            &mut capture,
        );
        res.menu
            .map(|m| {
                m.items
                    .iter()
                    .map(|i| {
                        if i.separator {
                            "─".into()
                        } else {
                            i.label.clone()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn unified_window_dictionary_uses_one_context_sidebar() {
        use windui::core::NodeId;
        fn visible_label(tree: &Tree, id: NodeId, text: &str) -> Option<NodeId> {
            let node = tree.get(id)?;
            if !node.effective_visible() {
                return None;
            }
            if node.widget.display_text().as_deref() == Some(text) {
                return Some(id);
            }
            node.children
                .iter()
                .find_map(|child| visible_label(tree, *child, text))
        }

        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let app = Rc::new(RefCell::new(AppState::empty()));
        let mut tree = build_tree(&app);
        let root = tree.root.unwrap();
        let body = tree.get(root).unwrap().children[0];
        let columns = &tree.get(body).unwrap().children;
        assert_eq!(columns.len(), 3, "分类栏、分隔线、词表");
        let sidebar = columns[0];
        assert_eq!(
            tree.abs_bounds(sidebar).w,
            crate::pages::dict::category_nav::CATNAV_W
        );
        assert!(
            tree.abs_bounds(columns[2]).w >= 400,
            "最小宽度下表格保留至少 400 DIP"
        );

        for name in ["词库范围", "系统短语"] {
            let label = visible_label(&tree, sidebar, name).expect(name);
            let bounds = tree.abs_bounds(label);
            let labels = right_click(&mut tree, bounds.x + 2, bounds.y + bounds.h / 2);
            assert_eq!(labels, ["打开数据目录"], "{name}");
        }
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }
}
