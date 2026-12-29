//! Map the retained widget tree to the controls presented to a Windows user.
//! A11y actions use the same focused-widget dispatch as keyboard navigation.
//! They never synthesize input into the OS or into a different window.
use super::{menu, FocusSource, Key, NodeId, Rect, Tree, UiHost};
use crate::event::KeyEvent;
use accesskit::{Action, ActionRequest, Node, NodeId as Id, Role, TreeId, TreeInfo, TreeUpdate};
use std::hash::{Hash, Hasher};

const ROOT: Id = Id(u64::MAX);

fn physical(rect: Rect, scale: f32) -> accesskit::Rect {
    let r = rect.scaled(scale);
    accesskit::Rect {
        x0: r.x as f64,
        y0: r.y as f64,
        x1: r.right() as f64,
        y1: r.bottom() as f64,
    }
}

fn caption(tree: &Tree, id: NodeId) -> Option<String> {
    let item = tree.get(id)?;
    if !item.effective_visible() {
        return None;
    }
    if let Some(node) = item.widget.accessibility_node() {
        // Only static captions may name another control. An adjacent edit's
        // value (in particular a password) must never become somebody's label.
        return (node.role() == Role::Label)
            .then(|| {
                node.value()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
            })
            .flatten();
    }
    item.children.iter().find_map(|&child| caption(tree, child))
}

fn nearby_label(tree: &Tree, id: NodeId) -> Option<String> {
    let mut child = id;
    let control = tree.abs_bounds(id);
    // A setting normally consists of a left title/description column and a
    // right editor. Never cross the boundary into a different settings row.
    for _ in 0..4 {
        let parent = tree.get(child)?.parent?;
        let siblings = &tree.get(parent)?.children;
        let index = siblings.iter().position(|c| *c == child)?;
        for &other in siblings[..index].iter().rev() {
            let r = tree.abs_bounds(other);
            if !r.is_empty() && r.y < control.bottom() && r.bottom() > control.y && r.x <= control.x
            {
                if let Some(text) = caption(tree, other) {
                    return Some(text);
                }
            }
        }
        child = parent;
    }
    None
}

#[derive(Clone, Copy)]
enum Target {
    Widget(NodeId),
    Menu(usize, usize),
}

struct Snapshot {
    window: Node,
    nodes: Vec<(Id, Node)>,
    focus: Id,
    wanted: Option<Id>,
    target: Option<Target>,
}

impl Snapshot {
    fn add(&mut self, id: Id, node: Node, focused: bool, target: Target) {
        if self.wanted == Some(id) {
            self.target = Some(target);
        }
        if focused {
            self.focus = id;
        }
        self.window.push_child(id);
        self.nodes.push((id, node));
    }

    fn collect(
        &mut self,
        host: &UiHost,
        id: NodeId,
        clip: Rect,
        enabled: bool,
        in_labelled_button: bool,
    ) {
        let tree = &host.tree;
        let Some(item) = tree.get(id) else { return };
        if !item.effective_visible() {
            return;
        }
        let rect = tree.abs_bounds(id);
        let enabled = enabled && item.own_enabled();
        let clip = if item.overlay.is_some() {
            Rect::from_size(host.logical_size)
        } else {
            clip
        };
        let visible = rect.intersect(&clip);
        let mut suppress = in_labelled_button;
        if let Some(mut node) = item
            .widget
            .accessibility_node()
            .filter(|_| !rect.is_empty())
        {
            let role = node.role();
            let focused = host.focus.current == Some(id);
            let focusable = item.focusable.unwrap_or_else(|| item.widget.focusable());
            if role == Role::Label {
                if !suppress
                    && !visible.is_empty()
                    && node.value().is_some_and(|s| !s.trim().is_empty())
                {
                    node.set_bounds(physical(visible, host.scale));
                    self.add(Id(id.as_u64()), node, focused, Target::Widget(id));
                }
            } else if !visible.is_empty() || focused || focusable {
                if let Some(name) = &item.accessibility_label {
                    let label = name.resolve();
                    if !label.trim().is_empty() {
                        node.set_label(label.as_ref());
                    }
                }
                if node.label().is_none() {
                    let label = node
                        .placeholder()
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                        .or_else(|| item.children.iter().find_map(|&child| caption(tree, child)))
                        .or_else(|| tree.node_tooltip(id))
                        .or_else(|| nearby_label(tree, id));
                    if let Some(text) = label {
                        node.set_label(text);
                    }
                }
                suppress |= matches!(role, Role::Button | Role::Link) && node.label().is_some();
                if !focusable {
                    node.remove_action(Action::Focus);
                }
                if !enabled || node.is_disabled() {
                    node.set_disabled();
                    node.clear_actions();
                } else {
                    node.add_action(Action::ScrollIntoView);
                }
                if !visible.is_empty() {
                    node.set_bounds(physical(visible, host.scale));
                }
                self.add(Id(id.as_u64()), node, focused, Target::Widget(id));
            }
        }
        let child_clip = if item.clip_children { visible } else { clip };
        for &child in &item.children {
            self.collect(host, child, child_clip, enabled, suppress);
        }
    }

    fn menu(&mut self, host: &UiHost, menu: &menu::ContextMenu) {
        // A menu replaces the ordinary action scope, including when it is a
        // dropdown. Reusing an item slot after a refresh must not move a click.
        let Some((k, level)) = menu.levels.iter().enumerate().next_back() else {
            return;
        };
        for (i, (y, h)) in level.item_rows().into_iter().enumerate() {
            let it = &level.items[i];
            if it.separator {
                continue;
            }
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            (menu.target, k, i, &it.label, &it.subtitle).hash(&mut hash);
            let id = Id(hash.finish() & (u64::MAX >> 1));
            let mut node = Node::new(Role::MenuItem);
            node.set_label(it.label.as_str());
            if let Some(extra) = &it.subtitle {
                node.set_description(extra.as_str());
            }
            if it.checkable || it.checked {
                node.set_toggled(it.checked.into());
            }
            if menu::menu_item_selectable(it) {
                node.add_action(Action::Focus);
                node.add_action(Action::Click);
                node.add_action(Action::ScrollIntoView);
            } else {
                node.set_disabled();
            }
            let rect = Rect::new(level.rect.x, y, level.rect.w, h).intersect(&level.item_clip());
            if !rect.is_empty() {
                node.set_bounds(physical(rect, host.scale));
            }
            self.add(id, node, level.hover == Some(i), Target::Menu(k, i));
        }
    }
}

impl UiHost {
    fn semantic_controls(&self, wanted: Option<Id>) -> Snapshot {
        self.enter();
        let mut window = Node::new(Role::Window);
        let rect = Rect::from_size(self.logical_size);
        window.set_label(self.title_last.as_str());
        window.set_bounds(physical(rect, self.scale));
        let mut snapshot = Snapshot {
            window,
            nodes: Vec::new(),
            focus: ROOT,
            wanted,
            target: None,
        };
        // Modal siblings and off-page content are absent even if their exit
        // animation is still visible. The window identity stays stable.
        if let Some(menu) = self.menu.active.as_ref() {
            snapshot.menu(self, menu);
        } else if let Some(root) = self.tree.topmost_modal().or(self.tree.root) {
            snapshot.collect(self, root, rect, true, false);
        }
        snapshot
    }

    pub(super) fn semantic_snapshot(&self) -> TreeUpdate {
        let mut snapshot = self.semantic_controls(None);
        snapshot.nodes.push((ROOT, snapshot.window));
        TreeUpdate {
            nodes: snapshot.nodes,
            tree: Some(TreeInfo::new(ROOT)),
            tree_id: TreeId::ROOT,
            focus: snapshot.focus,
        }
    }

    pub(super) fn dispatch_accessible_action(&mut self, request: ActionRequest) -> bool {
        if request.target_tree != TreeId::ROOT || self.capture.is_some() {
            return false;
        }
        self.enter();
        self.sync_clock();
        let actual = self.semantic_controls(Some(request.target_node));
        let Some(target) = actual.target else {
            return false;
        };
        let Some((_, node)) = actual
            .nodes
            .iter()
            .find(|(id, _)| *id == request.target_node)
        else {
            return false;
        };
        if node.is_disabled() || !node.supports_action(request.action) {
            return false;
        }
        self.damage.needs_full = true;
        let id = match target {
            Target::Menu(k, i) => {
                self.menu_set_hover(k, i);
                if request.action == Action::Click {
                    self.menu_activate_hover();
                }
                return true;
            }
            Target::Widget(id) => id,
        };
        self.tree.scroll_into_view(id);
        if request.action == Action::ScrollIntoView {
            return true;
        }
        if node.supports_action(Action::Focus) {
            let old = self.focus.current;
            self.focus.visible = true;
            self.tree.set_focused(Some(id), old);
            self.focus.current = Some(id);
            self.notify_user_focus_change(old, Some(id), FocusSource::Keyboard);
            // A blur handler may have rebuilt the page, moved focus or
            // spawned a dialog. Never dispatch a queued click through it.
            if request.action == Action::Focus
                || self.focus.current != Some(id)
                || (old != Some(id)
                    && self
                        .semantic_controls(Some(request.target_node))
                        .target
                        .is_none())
            {
                return true;
            }
        }
        let key = match request.action {
            Action::Click => Key::Enter,
            Action::Increment if node.role() == Role::SpinButton => Key::Up,
            Action::Decrement if node.role() == Role::SpinButton => Key::Down,
            Action::Increment => Key::Right,
            Action::Decrement => Key::Left,
            Action::Expand | Action::Collapse if node.role() == Role::Button => Key::Enter,
            Action::Expand => Key::Down,
            Action::Collapse => Key::Escape,
            _ => return false,
        };
        // Dispatch to this widget only. A rejected key must never invoke a
        // global shortcut, default dialog button or parent Escape handler.
        let result = self.tree.dispatch_key(KeyEvent::pressed(key), Some(id));
        let (_, damage, _) = self.apply_dispatch_effects(result, FocusSource::Keyboard, None);
        self.apply_damage(damage);
        self.damage.needs_relayout = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::App, geometry::Size, platform::AppHandler, render::PixmapTarget, signal::signal,
        ui::Element,
    };

    fn frame(host: &mut UiHost) -> TreeUpdate {
        let mut image = tiny_skia::Pixmap::new(540, 390).unwrap();
        host.render(
            &mut PixmapTarget { pixmap: &mut image },
            Size::new(540, 390),
        );
        host.semantic_snapshot()
    }

    fn action(host: &mut UiHost, target_node: Id, action: Action) -> bool {
        host.dispatch_accessible_action(ActionRequest {
            target_node,
            action,
            target_tree: TreeId::ROOT,
            data: None,
        })
    }

    fn named<'a>(tree: &'a TreeUpdate, label: &str) -> &'a (Id, Node) {
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap()
    }

    #[test]
    fn accessibility_modal_excludes_background_and_rejects_stale_clicks() {
        let show = signal(false);
        let count = signal(0);
        let app = App::new("词库", 360, 260).content(
            Element::stack()
                .fill()
                .child(
                    Element::col()
                        .padding(12)
                        .child(
                            Element::button("添加")
                                .width(90)
                                .on_click(move |_| show.set(true)),
                        )
                        .child(
                            Element::button("另一项").on_click(move |_| count.update(|n| *n += 1)),
                        )
                        .child(Element::button("不可用").disabled(true)),
                )
                .child(Element::dialog(
                    show,
                    Element::col().child(
                        Element::button("取消")
                            .width(90)
                            .on_click(move |_| show.set(false)),
                    ),
                )),
        );
        let mut host = app.into_handler_for_test();
        host.set_scale(1.5);
        let tree = frame(&mut host);
        let add = named(&tree, "添加");
        let other = named(&tree, "另一项").0;
        assert_eq!(add.1.bounds().unwrap().width(), 135.);
        assert!(!action(&mut host, named(&tree, "不可用").0, Action::Click));
        assert!(action(&mut host, add.0, Action::Click));
        assert!(show.get());
        let dialog = frame(&mut host);
        assert!(dialog.nodes.iter().all(|(id, _)| *id != other));
        assert!(!action(&mut host, other, Action::Click));
        assert_eq!(count.get(), 0);
        assert!(action(&mut host, named(&dialog, "取消").0, Action::Click));
        assert!(!show.get());
    }

    #[test]
    fn accessibility_controls_track_focus_changes_and_protect_passwords() {
        let checked = signal(false);
        let app = App::new("设置", 360, 260).content(
            Element::col()
                .padding(12)
                .child(
                    Element::text_input(signal("secret123".to_string()), "密钥")
                        .password()
                        .width(170),
                )
                .child(
                    Element::row()
                        .child(Element::label("自动学习"))
                        .child(Element::switch(checked)),
                )
                .child(Element::button("查看").accessibility_label("查看词条 示例")),
        );
        let mut host = app.into_handler_for_test();
        let tree = frame(&mut host);
        let pwd = named(&tree, "密钥");
        assert_eq!(pwd.1.role(), Role::PasswordInput);
        assert!(!format!("{tree:?}").contains("secret123"));
        assert!(action(&mut host, pwd.0, Action::Focus));
        assert_eq!(frame(&mut host).focus, pwd.0);
        assert!(!action(&mut host, pwd.0, Action::Click));
        let toggle = named(&tree, "自动学习");
        assert!(action(&mut host, toggle.0, Action::Click));
        assert!(checked.get());
        let now = frame(&mut host);
        assert_eq!(
            named(&now, "自动学习").1.toggled(),
            Some(accesskit::Toggled::True)
        );
        assert_eq!(named(&now, "查看词条 示例").1.role(), Role::Button);
    }

    #[test]
    fn accessibility_menu_only_exposes_current_options_and_dispatches_once() {
        let selected = signal(0usize);
        let app = App::new("外观", 360, 260).content(
            Element::col().padding(12).child(
                Element::dropdown(vec!["浅色", "深色"], selected)
                    .width(120)
                    .accessibility_label("主题"),
            ),
        );
        let mut host = app.into_handler_for_test();
        let before = frame(&mut host);
        let picker = named(&before, "主题").0;
        assert!(action(&mut host, picker, Action::Expand));
        let options = frame(&mut host);
        let dark = named(&options, "深色").0;
        assert!(!action(&mut host, picker, Action::Expand));
        assert!(action(&mut host, dark, Action::Click));
        let after = frame(&mut host);
        assert_eq!(selected.get(), 1);
        assert_eq!(named(&after, "主题").1.value(), Some("深色"));
        assert!(!action(&mut host, dark, Action::Click));
    }
}
