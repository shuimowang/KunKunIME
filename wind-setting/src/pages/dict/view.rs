//! 词库窗右栏 — 标题行（类别名 + 文件操作）+ 可排序表格 + 工具栏（批量/搜索）+ 分页。
//!
//! 反应式装配：
//! - 数据域在左栏（`sidebar`）、类别在中栏（`category_nav`），二者只写 `domain` / `sub_tab`，
//!   变化由 [`super::reactive::reactive_effect`] 监听后触发 `on_nav_changed`（重载）。
//! - 表格用 `table_sortable_server`：正文绑定 `table_rows` 信号随重载即时刷新；点表头由
//!   `sort` 信号 + `on_sort_changed` 驱动（分页类走服务端排序、非分页类客户端重排）；
//!   行悬停高亮为表格内建。列集随类别变化，由 `table_epoch` 信号驱动整表重建。
//! - 编码列徽章 / 候选调整类型彩标经 `.cell_render` 自定义；行操作按钮（含短语启用开关）
//!   经 `.actions` 生成，按显示下标从 `display_rows` 取行绑定回调。
//! - 工具栏/分页按钮的可见性用 `visible_when`/`enabled_when` 轮询当前 spec 的
//!   `ops`（可用操作集），无需重建整页——切类别时按钮自动增减。
//! - 写操作直接 RPC 即时生效（`DictManagerState` 的 do_*/request_*），破坏性操作走确认对话框。

use windui::prelude::*;

use super::reactive::{reactive_effect, toast_sink};
use super::spec::{
    ALL_CODES_KIND, ALL_CODES_NOTE, ColumnSpec, WordCategory, WordField, WordRow, kind_label,
};
#[cfg(test)]
use super::state::{DOMAIN_PHRASE, DOMAIN_QUICK, GLOBAL_DOMAINS};
use super::state::{DictManagerState, DomainKind};

// 操作列宽度权重由类别决定，见 `CategorySpec::actions_weight`——快捷输入的用户条目
// 最多同时有五个控件（启用 + ↑↓ + 编辑 + 删除），默认宽度装不下。

/// 按一份 [`DictManagerState`] 构建词库页主体。
///
/// 事件回调持有同一份管理状态，切回设置后仍可恢复词库的筛选和选中项。
pub fn build_page_for_with_controls(mgr: DictManagerState, controls: Vec<Element>) -> Element {
    // ── 响应式 effect：数据域/子标签变化 → 归零分页 + 重载（搜索词刻意保留）──
    let dom_v = mgr.domain;
    let sub_v = mgr.sub_tab;
    let mgr_eff = mgr.clone();
    let effect = reactive_effect(
        move || {
            dom_v
                .version()
                .wrapping_mul(1_000_003)
                .wrapping_add(sub_v.version())
        },
        move || mgr_eff.on_nav_changed(),
    );

    // ── 响应式 effect：搜索内容变化 → 输入即搜 ──
    let search_v = mgr.search;
    let mgr_se = mgr.clone();
    let search_effect = reactive_effect(
        move || search_v.version(),
        move || mgr_se.on_search_changed(),
    );
    // 临时词库筛选（t63）：同搜索，输入即筛。
    let (tmc_v, tid_v) = (mgr.temp_max_count, mgr.temp_idle_days);
    let mgr_tf = mgr.clone();
    let temp_filter_effect = reactive_effect(
        move || {
            tmc_v
                .version()
                .wrapping_mul(1_000_003)
                .wrapping_add(tid_v.version())
        },
        move || mgr_tf.on_temp_filter_changed(),
    );

    // ── 响应式 effect：导入/导出目标方案变化 → 重算标题/说明/勾选，并按新目标重新预览 ──
    // 下拉只写信号、无变更回调（同 domain/sub_tab），故仍走版本轮询这条路。
    let target_v = mgr.io_target;
    let mgr_io = mgr.clone();
    let io_target_effect = reactive_effect(
        move || target_v.version(),
        move || mgr_io.on_io_target_changed(),
    );

    // ── 响应式 effect：导入格式下拉变化 → 按新格式重新解释已选文件 ──
    let fmt_v = mgr.io_format;
    let mgr_fmt = mgr.clone();
    let io_format_effect = reactive_effect(
        move || fmt_v.version(),
        move || mgr_fmt.on_io_format_changed(),
    );

    // ── 响应式 effect：编辑中的对话框被 ESC / 关窗关掉 → 当作完成（见 `on_edit_dialog_closed`）──
    let edit_dlg_v = mgr.edit_dialog;
    let mgr_ed = mgr.clone();
    let edit_dialog_effect = reactive_effect(
        move || edit_dlg_v.version(),
        move || mgr_ed.on_edit_dialog_closed(),
    );

    let title_row = pane_header(&mgr);
    let context_mgr = mgr.clone();
    let help = Element::host_signal(mgr.table_epoch, move |_| {
        if context_mgr.current_category() == WordCategory::QuickFormat {
            return Element::label_signal(context_mgr.quick_trigger_label.map(|s| quick_help(s)))
                .font_size(12.0)
                .fg_role(Role::TextMuted)
                .width_match()
                .max_lines(2);
        }
        category_help(&context_mgr).map_or_else(
            || Element::leaf().height(0),
            |text| {
                Element::label(text)
                    .font_size(12.0)
                    .fg_role(Role::TextMuted)
                    .width_match()
                    .max_lines(3)
            },
        )
    });
    let help_vis = mgr.clone();
    let help = help.visible_when(move || {
        help_vis.current_category() == WordCategory::QuickFormat
            || category_help(&help_vis).is_some()
    });

    // ── 工具栏：搜索 + 筛选 / 全选本页 ──
    // 系统词库表既没有批量操作也不搜索：整行收起，不留一条空行。
    let v_tb = mgr.clone();
    let toolbar =
        build_toolbar(&mgr).visible_when(move || v_tb.current_category() != WordCategory::SysDicts);

    // ── 表格（列集随类别变化，table_epoch 递增时整表重建；数据/排序变化由表格内部响应）──
    // host_signal 为非滚动宿主：表格自带正文滚动，weight 布局在其中能拿到确定高度。
    let mgr_tbl = mgr.clone();
    let table_host = Element::host_signal(mgr.table_epoch, move |_| build_table(&mgr_tbl));

    // 空态提示覆盖层（无数据/未连接/无方案；empty_msg 非空时显示在表头下方）。
    let (empty, failed, search) = (mgr.empty_msg, mgr.list_load_failed.clone(), mgr.search);
    let retry = mgr.clone();
    let clear_filter = mgr.clone();
    let empty_overlay = Element::col()
        .width_match()
        .align_xy(Align::Center, Align::Center)
        .cross(Align::Center)
        .spacing(10)
        .padding_edges(Insets::new(14, 38, 14, 0))
        .child(
            Element::label_signal(empty)
                .width_match()
                .font_size(14.0)
                .fg_role(Role::TextMuted)
                .text_align(Align::Center)
                .max_lines(1)
                .truncate(Truncate::End)
                .tooltip(empty),
        )
        .child(
            Element::button("清除搜索")
                .small()
                .outline_soft()
                .on_click(move |_| search.set(String::new()))
                .visible_when(move || !clear_filter.list_load_failed.get() && clear_filter.active_search().is_some()),
        )
        .child(
            Element::button("重新加载")
                .small()
                .outline_soft()
                .on_click(move |_| retry.reload())
                .visible_when(move || failed.get()),
        )
        .visible_when(move || !empty.get().is_empty());

    // 外框与设置卡片同一套（圆角 / 边框 / 阴影随「界面细节」`card_edge`）。
    let card = crate::widgets::card_frame()
        .width_match()
        .weight(1.0)
        .padding_xy(4, 2)
        .child(
            Element::stack()
                .fill()
                .child(table_host)
                .child(empty_overlay)
                // 量右栏宽：系统词库两张表窄时换少几列的版本（见 `spec::SYS_NARROW_BELOW`）
                .child(super::sys_cats::build_width_probe(&mgr)),
        );

    // ── 仲裁规则说明（仅字符类 tab）──
    //
    // ★★ 这一句回答用户最常问的「谁先生效」。三件事必须同时说到，少一件都会把人引偏：
    //
    // 1. **数字小的先判**——列表默认就按它排，但那是隐式的，点一下别的列头就没了；
    // 2. **逐字覆盖压过所有类**——「改了默认判定却没反应」的头号原因（设计文档 §7.2），
    //    右边那一列「逐字覆盖」正是它的读数；
    // 3. **免词频 / 生僻模式不看优先级**——它们是**并集**语义（任一命中的类为真即真，
    //    §2.2）。不写这条，用户会以为调优先级能改它们的生效顺序，而那个顺序不存在。
    //
    // ⚠️ 「且已表态」不能省：判据是 `order` 最小**且表态**的类赢
    // （`charset_registry::verdict_of`）。加了「优先」列之后，表里会同时出现
    // 「优先 5 / 默认 未设置」与「优先 10 / 默认 生僻」两行——只说「数字小的先判」，
    // 用户会推断前者赢，而实际赢的是后者。优先级看得见之后，这层区别才第一次暴露。
    //
    // ⚠️⚠️ **两句拆成两个单行 label，不要写成一个 `max_lines(2)` 的长句**。
    //
    // 试过那个写法，820 与 560 两档截图里第二行都只露出上半截字形：`Label::measure`
    // 在 `avail.w == 0`（col 往下传的「不限宽」）时按**单行**测高，等 arrange 收敛到真实
    // 窄宽再折行，第二行就溢出到下面的表格卡片底下了——windui `ui/mod.rs` 那条
    // 「换行准确仅保证于显式宽度的 Label」说的就是这个，补 `width_match()` 也没用
    // （渲染结果字节一致）。两个各自单行的 label 在 col 里测得准，不碰这条限制。
    //
    // ★ 顺带解决窄窗口下的取舍：词库窗缩到最小宽（`DICT_MIN_W`）时第一句
    // 会被截，但**第二句（并集那条）完整**——它正是上面第 3 点说「不写用户就会误解」
    // 的那一句，拆开之后它不再排在被截的尾巴上。
    //
    // 放在工具栏与表格之间而不是标题行右侧：标题行那头已经排着「编辑文件/导入/导出」
    // 三枚按钮，这句话挤进去只会把它们顶出可视区。`vis_cond` 为假的节点不参与布局
    // （见 windui `Node::visible`），其余 tab 不会因此多出两条空行。
    // 可见性挂在**外层 col** 上而不是逐行挂：`vis_cond` 为假的节点不参与布局，两个子
    // label 各挂一个的话，容器本身仍在，其余 tab 会凭空多出一份 `main_col` 的行间距。
    let hint_line = |text: &str| {
        Element::label(text)
            .font_size(12.0)
            .fg_role(Role::TextMuted)
            .max_lines(1)
    };
    let hint_vis = mgr.clone();
    let charset_hint = Element::col()
        .width_match()
        .spacing(2)
        .child(hint_line(
            "「默认判定」按优先级仲裁：数字小、且已表态的类先判；逐字覆盖压过所有类。",
        ))
        .child(hint_line("免词频与生僻模式按并集生效，不看优先级。"))
        .visible_when(move || hint_vis.current_category() == super::spec::WordCategory::Charsets);
    // 「*」行说明：候选调整里拼音/英文方案的「屏蔽这个词」落成编码 `*` 的删除行，裸 `*`
    // 看不懂。拼音/英文域恒显示；其它域只在表里真有 `*` 行时才显示。
    let star_vis = mgr.clone();
    let star_hint = hint_line(ALL_CODES_NOTE)
        .width_match()
        .visible_when(move || {
            let _ = star_vis.table_rows.get(); // 行变化时重新求值
            star_hint_visible(
                star_vis.current_category(),
                star_vis.domain_kind(),
                &star_vis.display_rows.borrow(),
            )
        });
    let sys_vis = mgr.clone();
    let sys_hint = hint_line("勾选即生效；默认按生效先后排列，优先级只读。")
        .width_match()
        .visible_when(move || sys_vis.current_category() == WordCategory::SysDicts);

    // ── 分页（仅分页类别显示）──
    let pagination = build_pagination(&mgr);

    let mut main_col = Element::col()
        .fill()
        .bg_role(Role::SurfaceAlt)
        .padding_xy(20, 12)
        .spacing(8);
    if crate::widgets::PAGE_HEADER_ENABLED {
        main_col = main_col.child(crate::widgets::page_header("词库", "管理词库与自定义词条"));
    }
    main_col = main_col.child(title_row).child(help);
    for panel in controls {
        main_col = main_col.child(panel);
    }
    let main_col = main_col
        .child(
            Element::label_signal(mgr.storage_notice)
                .font_size(12.0)
                .fg_role(Role::Warning)
                .width_match()
                .max_lines(6)
                .visible_when({
                    let n = mgr.storage_notice;
                    move || !n.get().is_empty()
                }),
        )
        .child(build_lib_notice(&mgr))
        .child(toolbar)
        .child(charset_hint)
        .child(star_hint)
        .child(sys_hint)
        .child(card)
        .child(build_selection_bar(&mgr))
        .child(pagination);

    // effect/toast 为不可见/浮层节点，叠在 stack 里避免占据 col 间距。
    Element::stack()
        .fill()
        .child(main_col)
        .child(effect)
        .child(search_effect)
        .child(temp_filter_effect)
        .child(io_target_effect)
        .child(io_format_effect)
        .child(edit_dialog_effect)
        .child(toast_sink(mgr.feedback))
}

pub(crate) fn voice_library_toggle(mgr: &DictManagerState) -> Element {
    let (domain, voice) = (mgr.clone(), mgr.clone());
    let available = mgr.libs.voice_available;
    Element::checkbox("用于语音输入", mgr.libs.voice_checked)
        .small()
        .tooltip("听写结束后，用当前词库里的人名和词语提供同音校对建议。")
        .visible_when(move || domain.domain_kind() == DomainKind::Pinyin)
        .enabled_when(move || available.get())
        .on_toggle(move |_| voice.toggle_voice_dictionary())
}

fn pane_header(mgr: &DictManagerState) -> Element {
    let (imp_open, imp_vis) = (mgr.clone(), mgr.clone());
    let import_entry = Element::button("批量导入…")
        .small()
        .tooltip(crate::text_file::UTF8_ONLY)
        .on_click(move |ctx| {
            if imp_open.current_category() == WordCategory::UserLib {
                imp_open.pick_lib_append_file(ctx);
            } else {
                imp_open.do_import(ctx);
            }
        })
        .visible_when(move || {
            let category = imp_vis.current_category();
            !scheme_import_in_menu(category)
                && imp_vis.io_entry_enabled()
                && (imp_vis.io_entry_visible() || category == WordCategory::UserLib)
        });
    let actions = mgr.clone();
    let more = Element::button("更多操作")
        .small()
        .outline_soft()
        .on_click(move |ctx| {
            ctx.show_dropdown_menu(ctx.bounds(), library_actions(&actions));
        });
    // 系统词条表：「‹ 返回」回系统词库表（标题是「系统词库 · <名>」）。
    let (m_back, v_back) = (mgr.clone(), mgr.clone());
    let back = Element::button("‹ 返回")
        .small()
        .outline_soft()
        .on_click(move |_| m_back.leave_sys_dict())
        .visible_when(move || v_back.current_category() == WordCategory::SysEntries);
    Element::row()
        .width_match()
        .height(34)
        .cross(Align::Center)
        .spacing(8)
        .child(back)
        .child(pane_heading(mgr))
        .child(add_entry_button(mgr))
        .child(import_entry)
        .child(more)
}

/// 选中分库有解析问题时的提示（「⚠ 分库「成语」：3 行格式不对，已跳过」）；没有问题不占位。
fn build_lib_notice(mgr: &DictManagerState) -> Element {
    let notice = mgr.libs.notice;
    Element::label_signal(notice)
        .font_size(12.0)
        .fg_role(Role::Warning)
        .width_match()
        .max_lines(1)
        .visible_when(move || !notice.get().is_empty())
}

// 在学习记录或排序页，导入的是方案数据，并非写入眼前这一张表。
fn scheme_import_in_menu(category: WordCategory) -> bool {
    matches!(category, WordCategory::Temp | WordCategory::Freq | WordCategory::Shadow)
}

fn library_actions(mgr: &DictManagerState) -> Vec<MenuItem> {
    let mut items = Vec::new();
    if mgr.current_spec().ops.multi_select && !mgr.display_rows.borrow().is_empty() {
        let label = if mgr.page_fully_selected() {
            "取消本页全选"
        } else {
            "全选本页"
        };
        let m = mgr.clone();
        items.push(MenuItem::run(label, move |_| m.toggle_select_page(), false));
    }
    let mut tools = Vec::new();
    if matches!(mgr.current_category(), WordCategory::UserDict | WordCategory::UserLib) && mgr.has_lib_group() {
        let m = mgr.clone();
        tools.push(MenuItem::run("从文件新建词库…", move |ctx| m.pick_lib_import_file(ctx), false));
    }
    if mgr.io_entry_visible() && mgr.io_entry_enabled() {
        if scheme_import_in_menu(mgr.current_category()) {
            let m = mgr.clone();
            tools.push(MenuItem::run("导入方案数据…", move |ctx| m.do_import(ctx), false));
        }
        let m = mgr.clone();
        let label = if mgr.current_schema_id().is_some() {
            "导出方案数据…"
        } else {
            "导出…"
        };
        tools.push(MenuItem::run(label, move |ctx| m.do_export(ctx), false));
    }
    if mgr.has_nav_stats() {
        let m = mgr.clone();
        tools.push(MenuItem::run("系统词库统计…", move |_| m.open_nav_stats(), false));
    }
    let m = mgr.clone();
    tools.push(MenuItem::run(
        "刷新",
        move |_| {
            #[cfg(windows)]
            m.registration.refresh();
            m.refresh_all();
        },
        false,
    ));
    if mgr.edit_file_target().is_some() {
        let m = mgr.clone();
        tools.push(MenuItem::run("编辑文件…", move |_| m.do_edit_file(), false));
    }
    push_group(&mut items, tools);
    let ops = mgr.current_spec().ops;
    let mut changes = Vec::new();
    if ops.promote_all {
        let m = mgr.clone();
        changes.push(
            MenuItem::run("全部转正", move |_| m.do_promote_all(), false)
                .enabled(!mgr.display_rows.borrow().is_empty()),
        );
    }
    if ops.reset_default {
        let m = mgr.clone();
        changes.push(MenuItem::run(
            "恢复默认…",
            move |_| m.request_reset_default(),
            false,
        ));
    }
    if ops.clear {
        let m = mgr.clone();
        let label = if mgr.active_filter().is_some() {
            "删除筛选结果…"
        } else if mgr.current_category() == WordCategory::MailSuffix {
            "清空个人后缀…"
        } else {
            "清空当前列表…"
        };
        changes.push(
            MenuItem::run(label, move |_| m.request_clear(), false)
                .enabled(!mgr.display_rows.borrow().is_empty())
                .danger(),
        );
    }
    push_group(&mut items, changes);
    items
}

fn add_entry_button(mgr: &DictManagerState) -> Element {
    let caption = mgr.clone();
    let label = mgr.table_epoch.map(move |_| {
        use WordCategory as C;
        match caption.current_category() {
            C::PhraseUser => "添加短语",
            C::Shadow => "添加调整",
            C::QuickFormat => "添加格式",
            C::CommonChars => "添加常用字",
            C::Charsets => "新建字符类",
            C::MailSuffix => "添加后缀",
            C::UrlHistory => "添加网址",
            C::QuickHistory => "添加内容",
            _ => "添加词条",
        }.to_string()
    });
    let m_add = mgr.clone();
    let v_add = mgr.clone();
    Element::button(label)
        .small()
        .outline_soft()
        .on_click(move |_| {
            use super::spec::WordCategory as C;
            match m_add.current_category() {
                C::Shadow => m_add.open_shadow_add(),
                // 预选类别：取当前列表里第一个类别，用户可在对话框里改。
                // 不固定成 date——用户搜过/滚到某一类时，那一类才是他要加的。
                C::QuickFormat => {
                    let kind = m_add
                        .quick_kind_options()
                        .first()
                        .cloned()
                        .unwrap_or_default();
                    m_add.open_quick_add(&kind);
                }
                C::CommonChars => m_add.open_common_add(),
                C::Charsets => m_add.open_charset_create(),
                _ => m_add.open_add(),
            }
        })
        .visible_when(move || v_add.current_spec().ops.add)
}

/// 批量操作放在表格下沿，首个勾选不会把指针下的整张表推走。
fn build_selection_bar(mgr: &DictManagerState) -> Element {
    let m_ds = mgr.clone();
    let delete_selected = Element::button("删除所选…")
        .small()
        .outline()
        .danger()
        .on_click(move |_| m_ds.request_delete_selected());
    let m_cancel = mgr.clone();
    let cancel = Element::button("取消勾选")
        .small()
        .outline_soft()
        .tooltip("取消所有页面的勾选")
        .on_click(move |_| {
            m_cancel.clear_selection();
            m_cancel.table_rows.update(|_| {});
        });

    // 移动到别的词库（主词库 ⇄ 分库）：勾选的词条，目标在下拉菜单里选。
    let (m_mv, v_mv, e_mv) = (mgr.clone(), mgr.clone(), mgr.clone());
    let move_selected = Element::button("移动到…")
        .small()
        .outline_soft()
        .on_click(move |ctx| {
            let items = m_mv.move_selected_menu_items();
            ctx.show_dropdown_menu(ctx.bounds(), items);
        })
        .visible_when(move || e_mv.selected_count.get() > 0 && !v_mv.move_targets().is_empty());

    let selected = mgr.selected_count;
    let selection = mgr.clone();
    let summary = mgr.table_rows.map(move |rows| {
        let n = selected.get();
        let here = selection.selected_on_page();
        if here < n {
            format!("已选 {n} 条 · 本页 {here}")
        } else if selection.total_pages() <= 1 {
            format!("已选 {n} / {} 条", rows.len())
        } else {
            format!("已选 {n} 条")
        }
    });
    Element::row()
        .width_match()
        .padding_xy(8, 5)
        .corner(6.0)
        .bg_role_alpha(Role::Accent, windui::theme::SELECTED_ALPHA)
        .cross(Align::Center)
        .spacing(6)
        .child(
            Element::label_signal(summary)
                .font_size(12.5)
                .font_weight(600)
                .max_lines(1)
                .truncate(Truncate::End)
                .tooltip(summary)
                .weight(1.0),
        )
        .child(cancel)
        .child(move_selected)
        .child(delete_selected)
        .visible_when(move || selected.get() > 0)
}

fn build_toolbar(mgr: &DictManagerState) -> Element {
    let small_h = windui::theme::current().metrics.control_h_sm;
    let (m_page, v_page, checked) = (mgr.clone(), mgr.clone(), mgr.clone());
    let select_page = Element::checkbox(
        "全选本页",
        mgr.table_rows.map(move |_| checked.page_fully_selected()),
    )
    .small()
    .tooltip("只切换本页勾选，翻页后保留已选词条。")
    .visible_when(move || v_page.current_spec().ops.multi_select && !v_page.display_rows.borrow().is_empty())
    .on_toggle(move |_| m_page.toggle_select_page());

    // 临时词库筛选（t63）：次数上限 + 闲置天数。筛选生效时「清空」只删筛选结果。
    let v_tf = mgr.clone();
    let muted = |t: &str| {
        Element::label(t)
            .font_size(11.5)
            .fg_role(Role::TextMuted)
            .max_lines(1)
    };
    let temp_filter = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(4)
        .child(muted("次数 ≤"))
        .child(
            Element::text_input(mgr.temp_max_count, "")
                .width(48)
                .height(small_h),
        )
        .child(muted("闲置 ≥"))
        .child(
            Element::text_input(mgr.temp_idle_days, "")
                .width(48)
                .height(small_h),
        )
        .child(muted("天未用"))
        .visible_when(move || v_tf.current_category() == super::spec::WordCategory::Temp);

    let (m_clr_s, e_clr_s, v_search, m_sub_s) =
        (mgr.clone(), mgr.clone(), mgr.clone(), mgr.clone());
    let search_mgr = mgr.clone();
    let placeholder = mgr.table_epoch.map(move |_| {
        if matches!(
            search_mgr.current_category(),
            WordCategory::PhraseSystem | WordCategory::PhraseUser
        ) {
            "搜索触发码或短语内容…".to_string()
        } else if search_mgr.current_category() == WordCategory::QuickFormat {
            "搜索输出格式…".to_string()
        } else if search_mgr.current_category() == WordCategory::MailSuffix {
            "搜索个人后缀…".to_string()
        } else if search_mgr.current_category().completion_form().is_some() {
            "搜索补全内容…".to_string()
        } else {
            "搜索编码或词条…".to_string()
        }
    });
    let search_row = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(4)
        .child(
            Element::text_input(mgr.search, placeholder)
                // 回车立即搜（系统词条平时停手才搜，见 `sys_cats::build_search_debounce`）
                .on_submit(move |_| m_sub_s.flush_sys_search())
                .weight(1.0)
                .height(small_h),
        )
        .child(
            Element::button("×")
                .small()
                .outline_soft()
                .tooltip("清除搜索")
                .on_click(move |_| {
                    m_clr_s.search.set(String::new());
                })
                .visible_when(move || !e_clr_s.search.get().is_empty()),
        )
        .visible_when(move || {
            v_search.current_spec().searchable || v_search.current_spec().client_search
        });
    // 防抖叶子铺在搜索框底下：打字的局部重绘一定画到它，它才约得上到点那一帧。
    let search = Element::stack()
        .weight(1.0)
        .child(super::sys_cats::build_search_debounce(
            mgr,
            super::sys_cats::SEARCH_DEBOUNCE,
        ))
        .child(search_row);

    // 「只看已修改」：全表 8104 条里自己动过的那几个，靠翻页是找不到的。
    // ⚠️ `Element::checkbox` 只负责显示、自己不翻转，必须配 on_toggle。
    let m_om = mgr.clone();
    let v_om = mgr.clone();
    let sig_om = mgr.only_modified;
    let only_modified = Element::checkbox("只看已修改", sig_om)
        .small()
        .on_toggle(move |_| {
            sig_om.set(!sig_om.get());
            // 与改搜索词同一条路：分页类走「归零分页 + 重载」。不归零的话，留在第 5 页
            // 而过滤后只剩 3 条，用户看到的是一张空表。
            m_om.on_search_changed();
        })
        .visible_when(move || v_om.current_category() == super::spec::WordCategory::CommonChars);

    let phrase_mgr = mgr.clone();
    let phrase_vis = mgr.clone();
    let phrase_filter = Element::segmented(vec!["已启用", "已停用"], mgr.system_phrase_filter)
        .accessibility_label("系统短语筛选")
        .on_segment_change(move |_, _| phrase_mgr.rebuild_list())
        .width(154)
        .visible_when(move || phrase_vis.current_category() == WordCategory::PhraseSystem);
    let list_mgr = mgr.clone();
    let list_label = Element::label_signal(mgr.table_epoch.map(move |_| {
        match list_mgr.current_category() {
            WordCategory::QuickFormat => "输出格式",
            WordCategory::MailSuffix => "个人后缀",
            WordCategory::UrlHistory => "网址历史",
            _ => "",
        }.to_owned()
    }));
    let label_mgr = mgr.clone();
    let row1 = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(6)
        .padding_xy(0, 2)
        .child(list_label.font_size(14.0).font_weight(600).max_lines(1).visible_when(move ||
            matches!(label_mgr.current_category(), WordCategory::QuickFormat | WordCategory::MailSuffix | WordCategory::UrlHistory)))
        .child(search)
        .child(phrase_filter)
        .child(only_modified)
        .child(select_page);

    // 第二行只剩临时词库的筛选（两个输入框加说明，一行放不下）。
    let v_row2 = mgr.clone();
    let row2 = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(8)
        .padding_xy(0, 2)
        .child(temp_filter)
        .visible_when(move || v_row2.current_category() == super::spec::WordCategory::Temp);

    Element::col()
        .width_match()
        .spacing(4)
        .child(row1)
        .child(row2)
}

/// 底栏：左侧计数文字 + 右侧翻页/跳页控件组。
///
/// 计数文字**对所有类别都显示**（不分页的类别写「共 N 条」）——此前它随翻页按钮一起
/// 被整条隐藏，于是系统短语、快捷输入这些类别连总条数都看不到。
///
/// ⚠️ 计数文字用 `weight(1.0)` 占位，而**不是**「自然宽度 + 弹簧」：row 的 weight 瓜分的是
/// 非 weighted 子节点测量之后的**剩余**空间，故右侧翻页控件先按自然宽度落位，长文案只会
/// 把自己截断。反过来写（label 自然宽 + `leaf().weight(1.0)` 当弹簧）时，六位数的
/// 「第 123401-123500 / 共 234567 条」会把整行撑过父容器宽度，末页按钮被顶出可视区。
fn build_pagination(mgr: &DictManagerState) -> Element {
    let visible = mgr.clone();
    Element::row()
        .width_match()
        .height(windui::theme::current().metrics.control_h_sm + 10)
        .cross(Align::Center)
        .spacing(8)
        .padding_xy(2, 4)
        .child(
            Element::label_signal(mgr.page_status)
                .font_size(11.5)
                .fg_role(Role::TextMuted)
                .max_lines(1)
                .weight(1.0)
                .truncate(Truncate::End),
        )
        .child(build_page_nav(mgr))
        .visible_when(move || visible.selected_count.get() == 0 || visible.total_pages() > 1)
}

/// 翻页 + 跳页控件组（仅分页类别显示）：`« 首页 ‹ 上一页 | 第 [n] / N 页 | 下一页 › 末页 »`。
///
/// **跳页框是这组控件的重点**：用户词库/常用字动辄上百页，只有「上一页/下一页」时想去
/// 第 47 页要点 46 次。首页/末页两枚同理——「看最后攒下的那几条」是个高频动作，而它
/// 恰恰是逐页点击代价最大的位置。
fn build_page_nav(mgr: &DictManagerState) -> Element {
    let small_h = windui::theme::current().metrics.control_h_sm;
    let (m_first, e_first) = (mgr.clone(), mgr.clone());
    let (m_prev, e_prev) = (mgr.clone(), mgr.clone());
    let (m_next, e_next) = (mgr.clone(), mgr.clone());
    let (m_last, e_last) = (mgr.clone(), mgr.clone());
    let m_jump = mgr.clone();
    let v_nav = mgr.clone();
    Element::row()
        .cross(Align::Center)
        .spacing(6)
        .child(
            Element::button("«")
                .tooltip("首页")
                .small()
                .outline_soft()
                .enabled_when(move || e_first.has_prev())
                .on_click(move |_| m_first.first_page()),
        )
        .child(
            Element::button("上一页")
                .small()
                .outline_soft()
                .enabled_when(move || e_prev.has_prev())
                .on_click(move |_| m_prev.prev_page()),
        )
        .child(
            Element::label("第")
                .font_size(11.5)
                .fg_role(Role::TextMuted)
                .max_lines(1),
        )
        .child(
            // Enter 提交（单行输入的 Enter 只有 `on_submit` 这一个出口，按键分发不冒泡）。
            // 宽度按**四位数**留（每页 100 条 ⇒ 覆盖到近百万条），再宽输入框就该喧宾夺主了。
            // 46px 只装得下三位，页数上千时末位被框边裁掉。
            Element::text_input(mgr.page_input, "")
                .width(66)
                .height(small_h)
                .on_submit(move |_| m_jump.submit_page_jump()),
        )
        .child(
            Element::label_signal(mgr.page_count_text)
                .font_size(11.5)
                .fg_role(Role::TextMuted)
                .max_lines(1),
        )
        .child(
            Element::button("下一页")
                .small()
                .outline_soft()
                .enabled_when(move || e_next.has_next())
                .on_click(move |_| m_next.next_page()),
        )
        .child(
            Element::button("»")
                .tooltip("末页")
                .small()
                .outline_soft()
                .enabled_when(move || e_last.has_next())
                .on_click(move |_| m_last.last_page()),
        )
        .visible_when(move || {
            v_nav.current_spec().paged && v_nav.total_pages() > 1 && !v_nav.list_load_failed.get()
        })
}

/// Compact columns share approximately 382 logical pixels. The action menu
/// keeps 1.1 units. Reserve two readable characters and the sort marker even
/// on the smallest numeric columns. Keep sort indices stable across resizes.
fn compact_column(cat: WordCategory, c: &ColumnSpec) -> (&'static str, f32) {
    use WordCategory::*;
    use WordField::*;
    let name = if c.field == LastUsed {
        "最近"
    } else {
        c.header
    };
    let weight = match (cat, c.field) {
        (Temp | Freq, Code) => 1.76,
        (Temp | Freq, Text) => 1.18,
        (Temp | Freq, Count) => 1.16,
        (Temp | Freq, LastUsed) => 1.24,
        (PhraseSystem | PhraseUser | UserDict | UserLib, Code) => 2.0,
        (UserDict | UserLib, Weight) => 1.26,
        (QuickFormat, Kind) => 1.45,
        (Shadow, Code) => 1.72,
        (Shadow, Text | Position | Kind) => 1.18,
        (_, Weight) => c.weight.max(1.4),
        _ => c.weight,
    };
    (name, weight)
}

/// 构建当前类别的可排序表格（服务端排序模式）：正文绑定 `table_rows` 信号，点表头
/// 更新 `sort` 后触发 `on_sort_changed`（分页类归零分页走服务端排序、非分页类客户端重排）；
/// 行悬停高亮为表格内建。编码/类型列自定义渲染，尾部操作列按显示下标生成。
fn build_table(mgr: &DictManagerState) -> Element {
    let spec = mgr.current_spec();
    let compact = mgr.cats.narrow.get()
        && !matches!(
            spec.category,
            WordCategory::SysDicts | WordCategory::SysEntries
        );
    let cols: Vec<(String, f32)> = spec
        .columns
        .iter()
        .map(|c| {
            let (name, weight) = if compact {
                compact_column(spec.category, c)
            } else if matches!(
                spec.category,
                WordCategory::UserDict | WordCategory::UserLib
            ) && c.field == WordField::Code
            {
                (c.header, 1.28)
            } else {
                (c.header, c.weight)
            };
            (name.to_owned(), weight)
        })
        .collect();
    let columns = spec.columns;
    let m_cell = mgr.clone();
    let m_sort = mgr.clone();
    let m_act = mgr.clone();
    let m_dbl = mgr.clone();
    let m_menu = mgr.clone();
    Element::table_sortable_server(cols, mgr.table_rows, mgr.sort, move |_, _| {
        m_sort.on_sort_changed()
    })
    .sort_indicator(SortStyle {
        leading: Some(true),
        size: Some(if compact { 11.0 } else { 14.0 }),
        slot: Some(if compact { 8 } else { 12 }),
        gap: Some(if compact { 2 } else { 4 }),
        ..Default::default()
    })
    .sortable_columns(move |i| {
        spec.category != WordCategory::SysEntries || super::sys_cats::sys_sortable(columns[i].field)
    })
    .cell_render(move |row, col, text| render_cell(&m_cell, columns, row, col, text))
    // 宽度按类别取：表格随类别整表重建（table_epoch 驱动），故这里读到的恒是当前类别。
    .actions(
        "操作",
        if compact { 1.1 } else { spec.actions_weight() },
        move |disp| {
            if compact {
                let Some(row) = m_act.display_row(disp) else {
                    return Element::leaf();
                };
                let target = row_accessibility_target(spec.category, &row, disp);
                let m = m_act.clone();
                Element::button("操作")
                    .accessibility_label(format!("打开操作菜单，{target}"))
                    .small()
                    .outline_soft()
                    .tooltip("查看当前词条的所有操作")
                    .on_click(move |ctx| {
                        ctx.show_dropdown_menu(ctx.bounds(), row_menu_items(&m, disp))
                    })
            } else {
                build_row_actions(&m_act, disp)
            }
        },
    )
    // 双击整行进入编辑（仅支持编辑的类别；落点在操作列按钮上不触发）。
    .on_row_activate(move |_ctx, disp| activate_row(&m_dbl, disp))
    // 右击整行：与操作列同源的菜单，外加复制与「转为用户短语」（列宽装不下的那几样）。
    .on_row_context_menu(move |disp| row_menu_items(&m_menu, disp))
    // 系统短语等长条目最多显示两行，超出裁切省略（不再溢出到下方行）。系统词库的两张表一行
    // 截断：格都短，窄窗里折行只会把数字与子表名拆成两截。
    .cell_lines(
        if matches!(
            spec.category,
            WordCategory::SysDicts | WordCategory::SysEntries
        ) {
            1
        } else {
            2
        },
    )
    .fill()
}

fn quick_help(keys: &str) -> String {
    match keys {
        "" | "未设置" => "先点「快捷输入触发键」旁的「设置」，选一个按键后即可使用。".into(),
        "正在读取…" => "正在读取快捷输入触发键…".into(),
        _ => {
            let key = keys.split(" 等 ").next().unwrap_or(keys);
            format!("拼音中文状态下按「{key}」，输入 1+2*3，再按空格上屏 7。")
        }
    }
}

fn category_help(mgr: &DictManagerState) -> Option<&'static str> {
    match mgr.current_category() {
        WordCategory::PhraseSystem => {
            Some("在拼音中文状态下，直接输入「触发码」一列的字母，再选候选。遇到符号组，先选组名，再选符号。")
        }
        WordCategory::PhraseUser => Some("触发码由你自己定。例如把常用地址设为 dz，在拼音中文状态输入 dz 就能从候选里选地址。"),
        // The email mode row already explains how @ starts a completion.
        WordCategory::MailSuffix => None,
        WordCategory::Freq => Some("词频随选词变化。固定位置请用「候选调整」。"),
        WordCategory::Shadow if mgr.domain_kind() == DomainKind::Mixed => {
            Some("按编码调整位置或隐藏候选。添加词条请切换到码表或拼音。")
        }
        WordCategory::Shadow => None,
        cat => cat.completion_form().map(|form| form.usage),
    }
}

/// 有具体词库时直接显示库名；其余页面显示类别名。
fn pane_heading(mgr: &DictManagerState) -> Element {
    let sub = mgr.pane_subtitle;
    let has_sub = move || !sub.get().is_empty();
    let label = |title| Element::label_signal(title)
        .font_size(19.0)
        .font_weight(600)
        .max_lines(1)
        .width_match()
        .truncate(Truncate::End)
        .tooltip(title);
    Element::stack()
        .weight(1.0)
        .child(label(sub).visible_when(has_sub))
        .child(label(mgr.pane_title).visible_when(move || !has_sub()))
}

/// 双击整行的激活动作：可编辑类别进入编辑对话框（候选调整走 shadow 编辑，其余走 open_edit）。
/// 行按显示下标从 `display_rows` 即时取（与操作列"编辑"按钮同一入口）。
fn activate_row(mgr: &DictManagerState, disp: usize) {
    let spec = mgr.current_spec();
    match spec.category {
        WordCategory::SysDicts => {
            if let Some(r) = mgr.display_row(disp) {
                mgr.enter_sys_dict(&r.code);
            }
            return;
        }
        WordCategory::SysEntries => return mgr.add_sys_entry_to_user(disp),
        _ => {}
    }
    if !spec.ops.edit {
        return;
    }
    let Some(row) = mgr.display_row(disp) else {
        return;
    };
    if spec.ops.remove_rule {
        // 传 row.text（规则里的原始文本）而非 display_text()：那是给人看的模板原文，
        // 提交回去会把规则的 word 写成模板串。cand_id 原样带上，别把它擦掉。
        mgr.open_shadow_edit(&row.code, &row.text, &row.kind, row.position, &row.cand_id);
    } else {
        mgr.open_edit(&row.code, &row.text, row.weight, row.position);
    }
}

/// 候选调整表上方「*」说明行的显隐：仅候选调整类别；拼音/英文域恒显示，其它域看表里有无 `*` 行。
fn star_hint_visible(cat: WordCategory, kind: DomainKind, rows: &[WordRow]) -> bool {
    cat == WordCategory::Shadow
        && (matches!(kind, DomainKind::Pinyin | DomainKind::English)
            || rows.iter().any(WordRow::is_all_codes))
}

/// 给重复的按钮和复选框提供同一行的可读名称。只引用界面上的短词与编码，
/// 不把补全历史、命令模板、求值结果、词库路径或内部 id 复制到每个动作上。
fn row_accessibility_target(cat: WordCategory, row: &WordRow, disp: usize) -> String {
    use WordCategory::*;
    let number = disp + 1;
    let word = row.text.trim();
    let code = row.code.trim();
    let short_word = |s: &str| {
        !s.is_empty()
            && s.chars().take(25).count() <= 24
            && s.chars()
                .all(|c| c.is_alphabetic() || " ·，。！？、（）-".contains(c))
    };
    let mut target = match cat {
        UrlHistory => return format!("第 {number} 条网址记录"),
        QuickHistory => return format!("第 {number} 条快捷输入记录"),
        MailSuffix => return format!("第 {number} 个邮箱后缀"),
        QuickFormat => return format!("第 {number} 行的{}格式", kind_label(&row.kind)),
        SysDicts | Charsets | CommonChars => {
            let kind = match cat {
                SysDicts => "词库",
                Charsets => "字符类",
                _ => "字符",
            };
            return if short_word(word) {
                format!("{kind}「{word}」")
            } else {
                format!("第 {number} 行的{kind}")
            };
        }
        PhraseSystem if short_word(&row.group) => format!("系统短语「{}」", row.group),
        PhraseSystem => format!("第 {number} 条系统短语"),
        PhraseUser if !short_word(word) || word.contains(|c: char| c.is_ascii_alphabetic()) => {
            format!("第 {number} 条用户短语")
        }
        Shadow if row.cand_id.starts_with("phrase:") => format!("第 {number} 条短语规则"),
        _ if short_word(word) => format!("「{word}」"),
        _ => format!("第 {number} 行的词条"),
    };
    if row.is_all_codes() {
        target.push_str("，全部编码");
    } else if !code.is_empty()
        && code.len() <= 64
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " '-_".contains(c))
    {
        target.push_str("，编码 ");
        target.push_str(code);
    }
    if cat == Shadow {
        match row.kind.as_str() {
            "pin" => target.push_str(&format!("，固定在第 {} 位", row.position.saturating_add(1))),
            "delete" => target.push_str("，隐藏候选"),
            _ => {}
        }
    }
    target
}

/// 自定义单元格：编码列渲染为边框徽章、候选调整类型列渲染为彩色标签（置顶=强调色），
/// 其余列返回 `None` 走默认文本渲染。排序仍按单元格文本。
///
/// 编码列在**遮蔽了系统条目的用户短语**上追加一枚「覆盖」标签（`overrides_system`）：
/// 那条系统短语已从系统短语列表隐去，不标注的话用户只会觉得系统短语莫名少了一条。
fn render_cell(
    mgr: &DictManagerState,
    columns: &'static [ColumnSpec],
    row: usize,
    col: usize,
    text: &str,
) -> Option<Element> {
    match columns.get(col)?.field {
        WordField::Text if mgr.display_row(row)?.manual_completion => Some(
            Element::row()
                .width_match()
                .cross(Align::Center)
                .spacing(6)
                .child(
                    Element::label(text)
                        .weight(1.0)
                        .max_lines(1)
                        .truncate(Truncate::End)
                        .tooltip(text),
                )
                .child(
                    Element::label("手动")
                        .font_size(11.0)
                        .fg_role(Role::TextMuted)
                        .max_lines(1),
                ),
        ),
        // 固定状态用文字，只有可切换的行才有复选框。
        WordField::Enabled => {
            let r = mgr.display_row(row)?;
            let cat = mgr.current_category();
            if !super::spec::row_ops(cat, &r).set_enabled {
                return Some(
                    Element::label(if r.enabled { "常开" } else { "已停用" })
                        .font_size(12.0)
                        .fg_role(Role::TextMuted)
                        .max_lines(1)
                        .tooltip(super::sys_cats::locked_tip(&r)),
                );
            }
            let sig = signal(r.enabled);
            let target = row_accessibility_target(cat, &r, row);
            let cb = Element::checkbox("", sig)
                .accessibility_label(format!("启用{target}"))
                .small();
            let m = mgr.clone();
            Some(cb.on_toggle(move |_| {
                let next = !sig.get();
                sig.set(next);
                let ok = if cat == WordCategory::SysDicts {
                    m.set_sys_cat_enabled(&r.code, next)
                } else {
                    m.do_set_enabled(&r, next);
                    true
                };
                if !ok {
                    sig.set(!next);
                }
            }))
        }
        WordField::Code => {
            let r = mgr.display_row(row)?;
            let narrow = mgr.cats.narrow.get();
            let badge = Element::label(text)
                .font_size(if narrow { 12.0 } else { 12.5 })
                .fg_role(Role::TextMuted)
                .padding_xy(if narrow { 3 } else { 6 }, 2)
                .corner(4.0)
                .bg_role(Role::Surface)
                .border_role(Role::Border, 1)
                .tooltip(text)
                .max_lines(1)
                // 编码过长时末尾省略（编码前缀…），不再无差别硬裁。
                .truncate(Truncate::End);
            if let Some(hint) = r.trigger_hint() {
                return Some(
                    Element::col()
                        .cross(Align::Start)
                        .spacing(1)
                        .child(badge)
                        .child(
                            Element::label(hint)
                                .font_size(11.0)
                                .fg_role(Role::TextMuted)
                                .max_lines(1)
                                .truncate(Truncate::End)
                                .tooltip(hint),
                        ),
                );
            }
            // 屏蔽整词行：编码仍显示 `*`，旁边补一枚「全部」徽标，tooltip 写明含义。
            let badge = if r.is_all_codes() {
                Element::row()
                    .cross(Align::Center)
                    .spacing(4)
                    .child(badge)
                    .child(
                        Element::label("全部")
                            .font_size(10.5)
                            .fg_role(Role::Warning)
                            .padding_xy(4, 1)
                            .corner(3.0)
                            .border_role(Role::Warning, 1)
                            .max_lines(1),
                    )
                    .tooltip(ALL_CODES_NOTE)
            } else {
                badge
            };
            // 多选类别：编码徽章前挂勾选框（t63）。挂在单元格里而不另起一列——表头
            // 不支持非数据列，另起一列会与排序列下标错位。
            if mgr.current_spec().ops.multi_select {
                let target = row_accessibility_target(mgr.current_category(), &r, row);
                let version = mgr.table_rows.version();
                let checked = signal(mgr.is_selected(&r));
                let m = mgr.clone();
                let marker = Element::leaf()
                    .fill()
                    .corner(4.0)
                    .bg_role_alpha(Role::Accent, windui::theme::SELECTED_ALPHA)
                    .visible_when(move || checked.get());
                return Some(
                    Element::stack().width_match().child(marker).child(
                        Element::row()
                            .width_match()
                            .cross(Align::Center)
                            .spacing(4)
                            .child(
                                Element::checkbox("", checked)
                                    .accessibility_label(format!("选择{target}"))
                                    .small()
                                    .on_toggle(move |_| {
                                        m.toggle_rendered_row(row, version, &r);
                                    }),
                            )
                            .child(badge),
                    ),
                );
            }
            if !r.overrides_system {
                return Some(badge);
            }
            Some(
                Element::row()
                    .cross(Align::Center)
                    .spacing(4)
                    .child(badge)
                    .child(
                        Element::label("覆盖")
                            .font_size(10.5)
                            .fg_role(Role::Accent)
                            .padding_xy(4, 1)
                            .corner(3.0)
                            .border_role(Role::Accent, 1)
                            .max_lines(1),
                    ),
            )
        }
        WordField::Kind => {
            // 与 `kind_label` 同源比对，别写字面量：这里拿到的 text 已经是标签文本，
            // 改文案时若只改 spec 那边，徽章会静默退成灰色（位置类规则不再被强调）。
            let role = if text == kind_label("pin") {
                Role::Accent
            } else if text == ALL_CODES_KIND {
                Role::Warning
            } else {
                Role::TextMuted
            };
            Some(
                Element::label(text)
                    .font_size(11.0)
                    .fg_role(role)
                    .padding_xy(6, 2)
                    .corner(4.0)
                    .border_role(role, 1)
                    .max_lines(1),
            )
        }
        // 常用性两列渲染成徽章。**颜色这个维度只承载一件事：这一行我改过没有**。
        //
        // 「常用/生僻」由文字本身说清楚了，再让颜色也去表达它，两个信息就挤在同一个视觉
        // 通道里，谁也读不准。全表 8104 行里真正要一眼认出的是「哪几个是我动过的」，
        // 那正是强调色该留给的东西——与「只看已修改」互补：那个是筛出来，这个是扫过去
        // 也能注意到。
        //
        // 只给「当前」列上色，「默认」列恒是中性：后者是参照物，两列都亮就没有对比可言。
        WordField::CommonNow => {
            let adjusted = mgr.display_row(row).is_some_and(|r| r.adjusted);
            let role = if adjusted {
                Role::Accent
            } else {
                Role::TextMuted
            };
            Some(
                Element::label(text)
                    .font_size(11.0)
                    .fg_role(role)
                    .padding_xy(6, 2)
                    .corner(4.0)
                    .border_role(role, 1),
            )
        }
        WordField::CommonBase => Some(
            Element::label(text)
                .font_size(11.0)
                .fg_role(Role::TextMuted)
                .padding_xy(6, 2)
                .corner(4.0)
                .border_role(Role::TextMuted, 1),
        ),
        _ => None,
    }
}

/// 行右键菜单（按当前 spec 的 ops 增减）。与 [`build_row_actions`] 同源同判据——
/// 两处各写一套 ops 分支，加类别时必漏一边。
///
/// 比操作列多出两样，都是**列宽装不下**才落在这里的：
/// - 复制编码 / 复制词条：查完词想拿去搜一下，此前只能手抄；
/// - 复制为一键导入文本：短语两级专有（`OpFlags::share_text`），把这一条拼成 `wind:p1`
///   分发格式，对方粘进导入框即可一键装上；
/// - 「转为用户短语」：`OpFlags::claim_as_user` 的注释写着"操作列再加一枚按钮就挤爆了"，
///   于是它一直藏在只读查看对话框二层里——右键菜单没有宽度约束，正好把它提到一层。
///
/// **刻意不放"当前行"的标题项**：词条与编码都可能很长（整句短语、长编码），菜单宽度按
/// 最宽项算，一行长文本就把整个菜单撑成一大片，反而看不清有哪些操作。菜单弹在指针处、
/// 紧贴被右击的那一行，作用对象本就在眼前，不值得为标注它付出这个代价。
fn row_menu_items(mgr: &DictManagerState, disp: usize) -> Vec<MenuItem> {
    let spec = mgr.current_spec();
    let Some(row) = mgr.display_row(disp) else {
        return Vec::new();
    };
    // 行级能力：同一类别里两种行可以有不同权限（快捷输入的出厂条目不可编辑/删除）。
    // 菜单与操作列都读它，判据只此一处——两边各判一遍迟早漂移，而症状是
    // 「菜单里能点、点下去报错」。
    let rops = super::spec::row_ops(spec.category, &row);
    let text = row.display_text();
    let mut items: Vec<MenuItem> = Vec::new();

    // 操作组：**整组可能一项都不剩**（词频这类只有批量操作、无行级操作的类别），
    // 故用 `push_group` 装配——组空时连同它前面的分隔线一起省掉，不留一条孤线。
    let mut ops = Vec::new();
    if spec.ops.view && spec.category == WordCategory::SysDicts {
        let (m, id) = (mgr.clone(), row.code.clone());
        ops.push(MenuItem::run(
            "查看词条",
            move |_ctx| m.enter_sys_dict(&id),
            false,
        ));
    } else if spec.ops.view {
        let m = mgr.clone();
        let (c, t, w, pos) = (row.code.clone(), row.text.clone(), row.weight, row.position);
        ops.push(MenuItem::run(
            "查看…",
            move |_ctx| m.open_view(&c, &t, w, pos),
            false,
        ));
    }
    if spec.ops.info {
        let (m, id) = (mgr.clone(), row.code.clone());
        ops.push(MenuItem::run(
            "信息…",
            move |_ctx| m.open_sys_info(&id),
            false,
        ));
    }
    if spec.ops.add_to_user {
        let m = mgr.clone();
        ops.push(MenuItem::run(
            "加进用户词库…",
            move |_ctx| m.add_sys_entry_to_user(disp),
            false,
        ));
    }
    // ★ 字符类的默认判定：三个明确的目标态。
    //
    // ⚠️ 刻意**不挂在 `rops.edit` 下**：本类别没有编辑表单（`ops.edit = false`），
    // 挂上去的话菜单会随按钮一起消失，而这三项正是本页的主操作。
    if spec.category == super::spec::WordCategory::Charsets {
        // ★ 三个明确的目标态，不做「点一下循环」：三态的循环顺序用户猜不出来。
        //
        // 「清除」与「设为常用」是两回事：前者让本类不表态、跟着自带配置走，后者钉死。
        // 菜单里必须分开，否则用户设过一次就再也回不到第一种。
        for (label, target) in [
            ("默认判为常用", Some(true)),
            ("默认判为生僻", Some(false)),
            ("清除默认判定", None),
        ] {
            let r = row.clone();
            let m = mgr.clone();
            ops.push(MenuItem::run(
                label,
                move |_ctx| m.set_class_default(&r, target),
                // 已经是这一档就灰掉：点它不会有任何变化，亮着只会让人以为没生效。
                row.class_default == target,
            ));
        }
        // 改成员与范围的入口：直接编辑这一类的文件。操作列上也有一枚，右键再放一份是给
        // 「习惯右键」的人。
        let m = mgr.clone();
        let r = row.clone();
        ops.push(MenuItem::run(
            "编辑文件",
            move |_ctx| m.edit_charset_file(&r.code),
            false,
        ));
        // 只有自建类能删；出厂类是「恢复默认」（reset_entry 那条）。
        if !row.class_builtin {
            let m = mgr.clone();
            let r = row.clone();
            ops.push(MenuItem::run(
                "删除此分类",
                move |_ctx| m.charset_delete(&r),
                false,
            ));
        }
    }
    if rops.edit {
        let m = mgr.clone();
        if spec.category == super::spec::WordCategory::QuickFormat {
            let r = row.clone();
            ops.push(MenuItem::run(
                "编辑模板…",
                move |_ctx| m.open_quick_edit(&r),
                false,
            ));
        } else if spec.category == super::spec::WordCategory::CommonChars {
            // 与操作列按钮同一动作：直接切换，不带省略号（没有后续对话框）。
            let r = row.clone();
            let label = if row.common_now {
                "设为生僻字"
            } else {
                "设为常用字"
            };
            ops.push(MenuItem::run(
                label,
                move |_ctx| m.toggle_common_row(&r),
                false,
            ));
            // 整类操作：一次处理这个字所属的整个 Unicode 块。
            //
            // 入口放在**当前行**而不是让用户填码位区间——他在候选里看见 `ㄅ` 觉得烦，
            // 心里想的是「这类东西别出来」，而不是「3100 到 312F 别出来」。
            //
            // ★ **两个方向都给，不按当前行的判定取反。** 取反会造成一个死锁：域外字符
            // 默认判常用，而它**能出现在列表里的前提就是已被设为生僻**（列表只有默认字表
            // 加用户覆盖过的字），于是取反后永远只剩「全部设为常用」，够不着「全部设为
            // 生僻」。整类的方向本就与某一行现在是什么无关——一类里可以有的常用有的生僻。
            //
            // 汉字块不出现此项（不是灰显）：整类操作对 8104 个默认字没有意义，core 也拒绝。
            if row.block_bulk_editable {
                // 生僻在前：来用这个功能的人十有八九是想把某类符号关掉。
                // 副标题给码位范围，让人点之前知道圈的是多大一片。
                //
                // ⚠️ 范围**可能为空**：emoji 是一个跨二十多个块的字符类（core 的
                // `CharClass::range_text` 对它返回空串），给不出连续码位段。无脑套
                // `U+{}` 会渲染出一个孤零零的「U+」，比不显示更糟。
                // 措辞按「范围为空」而不是按「类名叫 emoji」分支：将来再有别的跨块字符类
                // 时这句照样对，而写死 emoji 会在那时静默变成一句错话。
                let subtitle = match row.block_range.as_str() {
                    "" => "跨多个 Unicode 区块".to_string(),
                    r => format!("U+{r}"),
                };
                for common in [false, true] {
                    let m = mgr.clone();
                    let r = row.clone();
                    let label = format!(
                        "将「{}」全部设为{}…",
                        row.block,
                        super::spec::common_label(common)
                    );
                    ops.push(
                        MenuItem::run(label, move |_ctx| m.open_common_bulk(&r, common), false)
                            .subtitle(subtitle.clone()),
                    );
                }
            }
        } else if spec.ops.remove_rule {
            // Shadow 类别：`row.text` 是规则原文（列表显示的模板原文不能回填，见 activate_row），
            // `cand_id` 必须带上，否则提交会擦掉短语规则的稳定 id。
            let (c, t, k, pos, cid) = (
                row.code.clone(),
                row.text.clone(),
                row.kind.clone(),
                row.position,
                row.cand_id.clone(),
            );
            ops.push(MenuItem::run(
                "编辑…",
                move |_ctx| m.open_shadow_edit(&c, &t, &k, pos, &cid),
                false,
            ));
        } else {
            let (c, t, w, pos) = (row.code.clone(), row.text.clone(), row.weight, row.position);
            ops.push(MenuItem::run(
                "编辑…",
                move |_ctx| m.open_edit(&c, &t, w, pos),
                false,
            ));
        }
    }
    if spec.ops.claim_as_user {
        let m = mgr.clone();
        let (c, t, w, pos) = (row.code.clone(), row.text.clone(), row.weight, row.position);
        ops.push(MenuItem::run(
            "转为用户短语",
            move |_ctx| m.claim_phrase_as_user(&c, &t, w, pos),
            false,
        ));
    }
    if spec.ops.set_enabled {
        let m = mgr.clone();
        let (r, on) = (row.clone(), row.enabled);
        // 勾选态直接读行数据：菜单每次右击重建，取到的就是当刻的值。
        // 复选框那边还要维护 `enabled_sig` 是因为它常驻在行里、要跟着点击即时变。
        ops.push(
            MenuItem::run("启用", move |_ctx| m.do_set_enabled(&r, !on), on)
                .enabled(rops.set_enabled),
        );
    }
    // 快捷输入的调序：置顶在菜单里（上移/下移在操作列，那里点着更顺手）。
    // 停用项不参与排序（它不在候选里），故置灰而不是让它点了没反应。
    if spec.ops.reorder {
        let m = mgr.clone();
        let r = row.clone();
        let movable = row.move_index.is_some_and(|i| i > 0);
        ops.push(
            MenuItem::run("移到本类首位", move |_ctx| m.do_quick_move_top(&r), false)
                .enabled(movable),
        );
    }
    // 出厂条目才有「默认」可回到；用户自己加的条目没有，`row_ops` 已把它算进去
    // （那一项对用户条目恒 false，故整条菜单项不出现，而不是出现后灰着）。
    if spec.ops.reset_entry {
        let m = mgr.clone();
        let r = row.clone();
        let can = rops.reset_entry;
        ops.push(
            // 按类别分派（快捷输入的主键是 (kind,id)、常用字是那个字），见 `do_reset_entry`。
            MenuItem::run("恢复此条默认", move |_ctx| m.do_reset_entry(&r), false).enabled(can),
        );
    }
    if spec.ops.promote {
        let m = mgr.clone();
        let (c, t) = (row.code.clone(), row.text.clone());
        ops.push(MenuItem::run(
            "转正",
            move |_ctx| m.do_promote(&c, &t),
            false,
        ));
    }
    if spec.ops.remove_rule {
        let m = mgr.clone();
        let rule = row.clone();
        ops.push(MenuItem::run(
            "撤销",
            move |_ctx| m.undo_shadow_rule(&rule),
            false,
        ));
    }
    // 主词库 ⇄ 分库：移到别的词库（只这一条；多条用工具栏「移动到…」）。
    let moves = mgr.move_menu_items(vec![row.clone()]);
    if !moves.is_empty() {
        ops.push(MenuItem::submenu("移动到", moves));
    }
    push_group(&mut items, ops);

    let (m_t, m_c) = (mgr.clone(), mgr.clone());
    let (copy_text, copy_code) = (text, row.code.clone());
    let mut copies: Vec<MenuItem> = Vec::new();
    // 「编码 → 词条」跟着表格列序走：表格第一列是编码、第二列才是词条，菜单里反过来
    // 排就得每次重新读一遍才敢点。两处顺序一致时，"第几项"这个肌肉记忆才立得住。
    //
    // 「复制编码」只在这一列真有内容时给。常用字表的键就是那个字、没有编码维度，
    // `row.code` 恒空——给了也是复制一个空串，属于点了不知道发生没发生的那类项。
    // 系统词库表的 `code` 存的是库 id，不是编码。
    if !row.code.is_empty() && spec.category != WordCategory::SysDicts {
        copies.push(MenuItem::run(
            "复制编码",
            move |_ctx| copy_to_clipboard(&m_c, &copy_code),
            false,
        ));
    }
    copies.push(MenuItem::run(
        "复制词条",
        move |_ctx| copy_to_clipboard(&m_t, &copy_text),
        false,
    ));
    if spec.ops.share_text {
        let m = mgr.clone();
        // 取 `row.text` 而不是 `display_text()`：后者是**候选调整**那类的模板投影
        // （`phrase:{code}:{模板}` 里的模板原文），短语行两者恒同，但写 display_text
        // 会让「哪天给 shadow 也开了 share_text」时静默分发出规则模板而非短语正文。
        let (c, t) = (row.code.clone(), row.text.clone());
        copies.push(MenuItem::run(
            "复制为一键导入文本",
            move |_ctx| copy_share_text(&m, &c, &t),
            false,
        ));
    }
    push_group(&mut items, copies);

    if rops.remove {
        let m = mgr.clone();
        let (c, t) = (row.code.clone(), row.text.clone());
        let quick_row =
            (spec.category == super::spec::WordCategory::QuickFormat).then(|| row.clone());
        push_group(
            &mut items,
            vec![
                MenuItem::run(
                    "删除",
                    move |_ctx| match &quick_row {
                        // 快捷输入的主键是 (kind, id)，走专用确认——通用那条只带
                        // (code, text)，kind 丢在半路，确认之后就拼不出请求了。
                        Some(r) => m.request_quick_delete(r),
                        None => m.request_delete_row(&c, &t),
                    },
                    false,
                )
                // 与操作列「删除」按钮的 danger 同语义：菜单各项长得一样，颜色是唯一
                // 能在扫读时把不可逆操作与紧邻的那组复制项拦开的信号。
                .danger(),
            ],
        );
    }
    items
}

/// 往菜单里追加一组，组前自动补分隔线；**组为空则整组连同分隔线一起省掉**。
///
/// 词频这类只有批量操作、没有任何行级操作的类别，操作组会一项不剩；无条件写下分隔线
/// 就会在菜单里留一条孤线。windui 弹出时也会兜底折叠（`normalize_separators`），
/// 但在生成侧就不产生更直接——这样"这一组有没有内容"是可单测的，不必依赖渲染层。
fn push_group(items: &mut Vec<MenuItem>, group: Vec<MenuItem>) {
    if group.is_empty() {
        return;
    }
    if !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items.extend(group);
}

/// 写剪贴板并给一条 toast 回执。
///
/// 走平台单例而非 `EventCtx::clipboard_set`：菜单项动作是无参 `Fn()`，没有 `ctx`。
/// 剪贴板不同于原生文件对话框——它不起模态消息泵，在菜单项里同步调用是安全的，
/// 不必绕 `defer_blocking`（windui 自己的 toast 右键「复制内容」也是这么做的）。
pub(super) fn copy_to_clipboard(mgr: &DictManagerState, s: &str) {
    use windui::core::ClipboardProvider;
    if s.is_empty() {
        return;
    }
    windui::platform::Clipboard.set_text(s);
    mgr.notify_ok("已复制");
}

/// 「复制为一键导入文本」：把这一条拼成 `wind:p1` 分发格式写进剪贴板。
///
/// 生成不出来时**报错而不是退而求其次**：`phrase_share_text` 拒绝的三种情形
/// （编码带空白 / 编码非可打印 ASCII / 正文带换行制表）都会让对方那边整行失效，
/// 而失败点在他导入的那一刻、不在这里。当场说清楚，好过让人把一串废文本发出去。
fn copy_share_text(mgr: &DictManagerState, code: &str, text: &str) {
    use windui::core::ClipboardProvider;
    let Some(s) = crate::pages::phrase_import::phrase_share_text(code, text) else {
        mgr.notify_err("这条短语的编码或内容拼不出分发文本，未复制");
        return;
    };
    windui::platform::Clipboard.set_text(&s);
    mgr.notify_ok("已复制为一键导入文本");
}

/// 行尾操作（按当前 spec 的 ops 增减）：启用开关 / 查看 / 编辑 / 转正 / 撤销 / 删除。
/// `disp` 为页内显示下标，行数据从 `display_rows` 取（与表格正文同源同序；
/// 数据变化必然重建正文并重新调用本生成器，下标不会陈旧）。
fn build_row_actions(mgr: &DictManagerState, disp: usize) -> Element {
    let spec = mgr.current_spec();
    let Some(row) = mgr.display_row(disp) else {
        return Element::leaf();
    };
    // 与右键菜单同源的行级能力（见 `row_menu_items` 里的同名变量）。
    let rops = super::spec::row_ops(spec.category, &row);
    let target = row_accessibility_target(spec.category, &row, disp);
    let mut r = Element::row().cross(Align::Center).spacing(6);

    // 启用开关（短语）：勾选即调 `phrase.setEnabled` 即时生效。
    // 逐行现建 signal：本生成器每次正文重建都会重跑，而 windui 0.12 起表格正文自持
    // `SignalScope`，重建时连同旧子节点一并回收这一批构建期信号，故不再需要本仓那个
    // 按显示下标复用的手工池（它反而会在回收后留下悬垂句柄，一读即 panic）。
    // 有「启用」列的类别（系统词库表）开关在列里，不在操作列再放一个。
    if spec.ops.set_enabled && !spec.columns.iter().any(|c| c.field == WordField::Enabled) {
        let sig = signal(row.enabled);
        let m = mgr.clone();
        let phrase = row.clone();
        let label = if spec.category == WordCategory::PhraseSystem {
            "启用"
        } else {
            ""
        };
        r = r.child(
            Element::checkbox(label, sig)
                .accessibility_label(format!("启用{target}"))
                .small()
                .on_toggle(move |_| {
                    let v = !sig.get();
                    sig.set(v);
                    m.do_set_enabled(&phrase, v);
                }),
        );
    }

    // 行内调序（快捷输入）。windui 没有拖拽重排控件，只能一对小按钮。
    //
    // 箭头用 `↑`/`↓` 而不是 `▲`/`▼`：与方案管理的调序菜单同一套字形（那边用作快捷键提示），
    // 实心三角在小号按钮里显得又黑又胖，两枚并排挤在操作列里尤其重。
    //
    // ⚠️ 传给状态层的是 `move_index`（候选内下标），不是行号——停用项占着行号却不在
    // 候选里，用行号会让「上移一位」跳过好几条。停用项 `move_index` 为 None，
    // 两个按钮一并置灰。
    if spec.ops.reorder {
        let can_up = row.move_index.is_some_and(|i| i > 0);
        // 下移不设上界：越界由 core 侧 clamp 到末尾（条目数会因停用而变，UI 这边
        // 算不准「最后一条是谁」，硬算反而会把最后一行的按钮错误地留成可点）。
        let can_down = row.move_index.is_some();
        let (mu, md) = (mgr.clone(), mgr.clone());
        let (ru, rd) = (row.clone(), row.clone());
        r = r
            .child(
                Element::button("↑")
                    .accessibility_label(format!("上移{target}"))
                    .small()
                    .outline_soft()
                    .enabled(can_up)
                    .on_click(move |_| mu.do_quick_move(&ru, -1)),
            )
            .child(
                Element::button("↓")
                    .accessibility_label(format!("下移{target}"))
                    .small()
                    .outline_soft()
                    .enabled(can_down)
                    .on_click(move |_| md.do_quick_move(&rd, 1)),
            );
    }

    // 系统词库表：「查看」进词条表、「信息」弹头部信息。
    if spec.ops.view && spec.category == WordCategory::SysDicts {
        let (m, id) = (mgr.clone(), row.code.clone());
        r = r.child(
            Element::button("查看")
                .accessibility_label(format!("查看{target}"))
                .small()
                .outline_soft()
                .on_click(move |_| m.enter_sys_dict(&id)),
        );
    } else if spec.ops.view {
        // 只读查看（系统短语）。「转为用户短语」在该对话框内，不占操作列宽度。
        let m = mgr.clone();
        let (c, t, w, pos) = (row.code.clone(), row.text.clone(), row.weight, row.position);
        r = r.child(
            Element::button("查看")
                .accessibility_label(format!("查看{target}"))
                .small()
                .outline_soft()
                .on_click(move |_| m.open_view(&c, &t, w, pos)),
        );
    }

    if spec.ops.info {
        let (m, id) = (mgr.clone(), row.code.clone());
        r = r.child(
            Element::button("信息")
                .accessibility_label(format!("查看{target}的信息"))
                .small()
                .outline_soft()
                .on_click(move |_| m.open_sys_info(&id)),
        );
    }
    if spec.ops.add_to_user {
        let m = mgr.clone();
        r = r.child(
            Element::button("加进用户词库")
                .accessibility_label(format!("加进用户词库，{target}"))
                .small()
                .outline_soft()
                .on_click(move |_| m.add_sys_entry_to_user(disp)),
        );
    }

    // 字符类：所有行操作收进一枚菜单按钮。
    //
    // ★ 2026-09-18 之前这里是三枚并排小按钮（「常用」「生僻」「编辑」），操作列为此
    // 要占掉列宽配比的三分之一（`actions_weight` = 3.5），腾不出地方显示优先级。
    // 换成菜单后列宽需求塌回一枚按钮，省出的宽度给了新的「优先」列。
    //
    // ⚠️ 旧注释说「表格没有『按钮弹菜单』的 API」——**那是错的**：
    // `EventCtx::show_dropdown_menu` 一直都在（windui 的 `Dropdown` 就用它），
    // 按钮的 `on_click` 拿到的 `ctx.bounds()` 正是按钮自身的矩形。
    //
    // 菜单内容与右键**同源**（`row_menu_items`），不另写一套：两处分头维护的话，
    // 迟早只有一处跟上新操作，而用户看到的是「右键有、按钮没有」。
    //
    // ★ 操作列不能空：本页的主操作全在右键菜单的话，用户第一眼会以为这页是只读的。
    //
    // ⚠️ 文案用省略号而不是 `▾`：离屏截图（软渲染回退）里 `▾` 渲染成豆腐块，说明这
    // 字形不在每条渲染路径的回退字体里都有。省略号与本页菜单项（「查看…」「移动到…」）
    // 同一个记号，覆盖面最广，「点了还有后续」这层意思也一样传达得到。
    //
    // ⚠️ 与参照实现（windui `Dropdown::open`）**差一步**：它在弹菜单前有一行
    // `self.hover = false`，理由是「打开后宿主独占指针，控件收不到 Leave，不清会留下
    // 悬停边框」。`Element::button` 没有清 hover 的口子（它在 Up 分支把自己置成
    // `BtnState::Hover`），所以菜单开着期间按钮的悬停边框会留到下次指针移动。
    // 视觉瑕疵、不影响操作；要根治得动 windui 那边，别误以为这里已经与 Dropdown 等价。
    if spec.category == super::spec::WordCategory::Charsets {
        let m = mgr.clone();
        r = r.child(
            Element::button("操作…")
                .accessibility_label(format!("打开操作菜单，{target}"))
                .small()
                .outline_soft()
                .on_click(move |ctx| {
                    let items = row_menu_items(&m, disp);
                    // 空菜单不弹：什么都不显示的浮层比没反应更费解。行取不到时
                    // （下标陈旧）`row_menu_items` 返回空。
                    if !items.is_empty() {
                        ctx.show_dropdown_menu(ctx.bounds(), items);
                    }
                }),
        );
    }

    // 编辑（快捷输入走 open_quick_edit，候选调整走 open_shadow_edit，其余走 open_edit）
    if rops.edit {
        let m = mgr.clone();
        if spec.category == super::spec::WordCategory::QuickFormat {
            let row_q = row.clone();
            r = r.child(
                Element::button("编辑")
                    .accessibility_label(format!("编辑{target}"))
                    .small()
                    .outline_soft()
                    .on_click(move |_| m.open_quick_edit(&row_q)),
            );
        } else if spec.category == super::spec::WordCategory::CommonChars {
            // **直接切换，不弹对话框**：这一类只有一个二值属性，为改一个 bool 开一层
            // 模态、再点确定，比它本身的操作还重。按钮文案说的是「点下去会变成什么」。
            let row_c = row.clone();
            let label = if row.common_now {
                "设为生僻"
            } else {
                "设为常用"
            };
            r = r.child(
                Element::button(label)
                    .accessibility_label(format!("将{target}{label}"))
                    .small()
                    .outline_soft()
                    .on_click(move |_| m.toggle_common_row(&row_c)),
            );
        } else if spec.ops.remove_rule {
            // Shadow 类别：预填现值打开 shadow 对话框。
            // `row.text` 是规则的原始文本（列表显示的模板原文不能回填，见 activate_row）；
            // `cand_id` 必须带上，否则提交会擦掉短语规则的稳定 id。
            let (c, t, k, pos, cid) = (
                row.code.clone(),
                row.text.clone(),
                row.kind.clone(),
                row.position,
                row.cand_id.clone(),
            );
            r = r.child(
                Element::button("编辑")
                    .accessibility_label(format!("编辑{target}"))
                    .small()
                    .outline_soft()
                    .on_click(move |_| m.open_shadow_edit(&c, &t, &k, pos, &cid)),
            );
        } else {
            let (c, t, w, pos) = (row.code.clone(), row.text.clone(), row.weight, row.position);
            r = r.child(
                Element::button("编辑")
                    .accessibility_label(format!("编辑{target}"))
                    .small()
                    .outline_soft()
                    .on_click(move |_| m.open_edit(&c, &t, w, pos)),
            );
        }
    }

    if spec.ops.promote {
        let m = mgr.clone();
        let (c, t) = (row.code.clone(), row.text.clone());
        r = r.child(
            Element::button("转正")
                .accessibility_label(format!("转为正式词条，{target}"))
                .small()
                .outline_soft()
                .on_click(move |_| m.do_promote(&c, &t)),
        );
    }
    // 候选调整：撤销规则（轻量，直接执行不确认）。
    if spec.ops.remove_rule {
        let m = mgr.clone();
        let rule = row.clone();
        r = r.child(
            Element::button("撤销")
                .accessibility_label(format!("撤销{target}"))
                .small()
                .outline_soft()
                .on_click(move |_| m.undo_shadow_rule(&rule)),
        );
    }
    // 删除词条（确认后执行）。
    //
    // ⚠️ 判据用 `rops`（行级）而不是 `spec.ops`（类别级）：快捷输入的出厂条目不可删，
    // 只能停用。用类别级判据会在出厂条目上也摆出删除按钮，而它按下去只会收到一句
    // core 的报错——用户看到的是「有这个按钮，但点了就出错」。
    //
    // 主键也要按类别分流：快捷输入是 `(kind, id)`，通用路径发的是 `(code, text)`，
    // 发错的症状正是 core 回一句「缺少参数 kind」。这与右键菜单是同一份判据的两个
    // 落点，改一处漏一处就会不一致（`quick_format_factory_row_offers_no_delete`
    // 同时钉住两侧）。
    if rops.remove {
        let m = mgr.clone();
        let (c, t) = (row.code.clone(), row.text.clone());
        let quick_row =
            (spec.category == super::spec::WordCategory::QuickFormat).then(|| row.clone());
        r = r.child(
            Element::button("删除")
                .accessibility_label(format!("删除{target}"))
                .small()
                .outline_soft()
                .danger()
                .on_click(move |_| match &quick_row {
                    Some(rq) => m.request_quick_delete(rq),
                    None => m.request_delete_row(&c, &t),
                }),
        );
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn dict_accessibility_names_follow_homophones_in_both_table_layouts() {
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "pinyin".into(),
            name: "拼音".into(),
            kind: "pinyin".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.sub_tab.set(0);
        let names = || {
            let mut tree = Tree::new();
            let root = build_table(&mgr).build(&mut tree);
            tree.root = Some(root);
            layout(&mut tree);
            let mut stack = vec![root];
            let mut result = Vec::new();
            while let Some(id) = stack.pop() {
                let node = tree.get(id).unwrap();
                if let Some(label) = &node.accessibility_label {
                    result.push(label.resolve().into_owned());
                }
                stack.extend(node.children.iter().copied());
            }
            result
        };
        for category in [WordCategory::UserDict, WordCategory::UserLib] {
            if category == WordCategory::UserLib {
                mgr.libs
                    .memory
                    .borrow_mut()
                    .insert("pinyin".into(), "人名".into());
            }
            assert_eq!(mgr.current_category(), category);
            mgr.apply_rows(&json!({"items": [
                {"code": "shenyan", "text": "沈砚"},
                {"code": "shenyan", "text": "沈燕"}
            ], "total": 2}));
            mgr.cats.narrow.set(false);
            let wide = names();
            assert!(wide.iter().any(|s| s.starts_with("按编码排序")));
            mgr.cats.narrow.set(true);
            let compact = names();
            for word in ["沈砚", "沈燕"] {
                let target = format!("「{word}」，编码 shenyan");
                for action in ["选择", "编辑", "删除"] {
                    assert!(wide.contains(&format!("{action}{target}")), "{wide:?}");
                }
                assert!(compact.contains(&format!("选择{target}")));
                assert!(compact.contains(&format!("打开操作菜单，{target}")));
            }
        }
        mgr.domain.set(DOMAIN_PHRASE);
        mgr.sub_tab.set(0);
        mgr.cats.narrow.set(false);
        mgr.apply_rows(&json!([
            {"code": "huobi", "category": "货币符号", "text": "$SYMBOL", "enabled": true, "isSystem": true}
        ]));
        let phrases = names();
        for action in ["启用", "查看"] {
            assert!(phrases.contains(&format!("{action}系统短语「货币符号」，编码 huobi")));
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn dict_accessibility_identifies_system_phrase_filter() {
        let mgr = DictManagerState::new();
        mgr.domain.set(DOMAIN_PHRASE);
        mgr.sub_tab.set(0);
        let mut tree = Tree::new();
        tree.root = Some(build_toolbar(&mgr).build(&mut tree));
        layout(&mut tree);
        let count = tree
            .focusable_order()
            .into_iter()
            .filter_map(|id| tree.get(id)?.accessibility_label.as_ref())
            .filter(|label| label.resolve() == "系统短语筛选")
            .count();
        assert_eq!(count, 1);
    }

    #[test]
    fn dict_accessibility_separates_rule_scope_and_omits_templates_and_history() {
        let mut row = WordRow {
            code: "shenyan".into(),
            text: "沈砚".into(),
            kind: "pin".into(),
            position: 1,
            ..Default::default()
        };
        let target = |cat, row: &WordRow| row_accessibility_target(cat, row, 2);
        assert_eq!(
            target(WordCategory::Shadow, &row),
            "「沈砚」，编码 shenyan，固定在第 2 位"
        );
        row.kind = "delete".into();
        row.code = "*".into();
        assert_eq!(
            target(WordCategory::Shadow, &row),
            "「沈砚」，全部编码，隐藏候选"
        );
        row.code = "example".into();
        row.text = "https://example.invalid/?token=sample".into();
        row.cand_id = "phrase:example:$TEMPLATE".into();
        for cat in [
            WordCategory::Shadow,
            WordCategory::UrlHistory,
            WordCategory::QuickHistory,
            WordCategory::PhraseUser,
            WordCategory::QuickFormat,
            WordCategory::MailSuffix,
        ] {
            let name = target(cat, &row);
            assert!(name.contains('3'));
            assert!(!name.contains("token") && !name.contains("TEMPLATE"));
        }
    }

    #[test]
    fn compact_dict_headers_and_trigger_codes_fit_at_minimum_width() {
        for cat in [
            WordCategory::Freq,
            WordCategory::Temp,
            WordCategory::PhraseSystem,
            WordCategory::QuickFormat,
            WordCategory::Shadow,
        ] {
            let spec = super::super::spec::spec_for(cat);
            let cols = spec
                .columns
                .iter()
                .map(|c| compact_column(cat, c))
                .collect::<Vec<_>>();
            let sum = cols.iter().map(|(_, w)| *w).sum::<f32>() + 1.1;
            for (name, weight) in cols {
                let width = 382.0 * weight / sum;
                let minimum = 2.0 * 14.0 + 8.0 + 2.0 + 14.0 * name.chars().count() as f32;
                assert!(width >= minimum, "{cat:?} {name} {width} < {minimum}");
                if cat == WordCategory::PhraseSystem && name == "触发码" {
                    assert!(width >= 116.0, "leave room for bianhao without truncation");
                }
            }
        }
    }

    #[test]
    fn quick_help_uses_the_current_trigger_and_handles_unbound_state() {
        assert!(quick_help("未设置").contains("设置"));
        assert!(!quick_help("未设置").contains("1+2*3"));
        assert!(quick_help("分号 ( ; )").contains("分号 ( ; )"));
        assert!(quick_help("斜杠 ( / ) 等 2 个").contains("斜杠 ( / )"));
    }

    use crate::pages::dict::spec::{LogicalTab, WordCategory};
    use crate::state::SchemaInfo;
    use serde_json::json;
    use windui::core::Tree;
    use windui::geometry::Size;

    #[test]
    fn completion_rules_edit_uses_original_key_and_retains_a_failed_draft() {
        use super::super::state::DOMAIN_COMPLETION;
        let _guard = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        mgr.domain.set(DOMAIN_COMPLETION);
        for (sub, old, new, method) in [
            (0, "old.example", "reader@new.example", "mailSuffix.update"),
            (
                1,
                "https://docs.example/a",
                "https://docs.example/b",
                "urlHistory.update",
            ),
        ] {
            mgr.sub_tab.set(sub);
            mgr.on_nav_changed();
            mgr.apply_rows(&json!({"items":[{"text":old}], "total":1, "presets":[]}));
            assert!(mgr.current_spec().ops.edit);
            activate_row(&mgr, 0);
            assert!(mgr.completion_add_visible.get());
            assert_eq!(mgr.edit_text.get(), old);
            mgr.edit_text.set(new.to_string());
            crate::rpc::force_mock_error(method, Some("修改目标已存在"));
            mgr.submit_completion();
            crate::rpc::force_mock_error(method, None);
            assert!(mgr.completion_add_visible.get());
            assert_eq!(mgr.edit_text.get(), new);
            assert_eq!(mgr.completion_original.get().as_deref(), Some(old));
            crate::rpc::take_mock_calls();
            mgr.submit_completion();
            let calls = crate::rpc::take_mock_calls();
            assert!(
                calls
                    .iter()
                    .any(|(m, p)| m == method && *p == json!({"oldText":old,"text":new}))
            );
            assert!(
                !calls
                    .iter()
                    .any(|(m, _)| m.ends_with(".delete") || m.ends_with(".add"))
            );
            assert!(!mgr.completion_add_visible.get());
            mgr.open_add();
            assert_eq!(mgr.completion_original.get(), None);
            assert!(mgr.edit_text.get().is_empty());
            mgr.completion_add_visible.set(false);
        }
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    #[test]
    fn completion_add_personal_mail_paging_and_clear_leave_preset_configuration_alone() {
        use super::super::state::DOMAIN_COMPLETION;
        let _guard = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        mgr.domain.set(DOMAIN_COMPLETION);
        mgr.sub_tab.set(0);
        let set_page = |total: usize, domains: &[&str]| {
            let rows = if total > 0 {
                vec![json!({"text":"personal.example","count":1})]
            } else {
                vec![]
            };
            crate::rpc::force_mock_reply(
                "mailSuffix.listPaged",
                Some(json!({"total": total, "items": rows, "presets": domains})),
            );
        };
        let domains = ["custom.example", "other.example"];
        set_page(101, &domains);
        mgr.on_nav_changed();
        assert_eq!(mgr.build_list_params()["personalOnly"], true);
        assert_eq!(mgr.total.get(), 101);
        assert_eq!(mgr.visible_rows().len(), 1);
        assert_eq!(mgr.visible_rows()[0].text, "personal.example");
        mgr.next_page();
        assert_eq!(mgr.visible_rows().len(), 1);
        mgr.request_clear();
        assert!(mgr.confirm_msg.get().contains("个人后缀"));
        crate::rpc::take_mock_calls();
        set_page(0, &domains);
        mgr.confirm_pending();
        let calls = crate::rpc::take_mock_calls();
        assert!(calls.iter().any(|(method, _)| method == "mailSuffix.clearPersonal"));
        assert!(calls.iter().all(|(method, _)| method != "config.setItems"));
        assert!(mgr.visible_rows().is_empty());
        assert_eq!(mgr.page_status.get(), "个人后缀共 0 条");
        assert!(mgr.empty_msg.get().contains("还没有个人后缀"));
        crate::rpc::force_mock_reply("mailSuffix.listPaged", None);
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    #[test]
    fn completion_add_buttons_open_and_submit_a_single_text_value() {
        use super::super::state::DOMAIN_COMPLETION;
        use windui::event::{MouseButton, PointerEvent, PointerKind};
        use windui::geometry::Point;
        let _guard = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        mgr.domain.set(DOMAIN_COMPLETION);
        for (tab, (cat, rpc, sample)) in [
            (WordCategory::MailSuffix, "mailSuffix.add", "@example.com"),
            (
                WordCategory::UrlHistory,
                "urlHistory.add",
                "https://example.com/docs",
            ),
            (WordCategory::QuickHistory, "quickHistory.add", "请查收附件"),
        ]
        .into_iter()
        .enumerate()
        {
            mgr.sub_tab.set(tab);
            mgr.on_nav_changed();
            assert_eq!(mgr.current_category(), cat);
            let mut tree = Tree::new();
            let root = pane_header(&mgr).width(620).build(&mut tree);
            tree.root = Some(root);
            tree.layout_root(Size::new(620, 120), &mut windui::text::NullTextEngine);
            let button = tree.focusable_order()[0];
            let rect = tree.abs_bounds(button);
            assert!(rect.w > 0 && rect.h > 0, "the Add button must be visible");
            let point = Point::new(rect.x + rect.w / 2, rect.y + rect.h / 2);
            let (mut hover, mut capture) = (None, None);
            for kind in [PointerKind::Down, PointerKind::Up] {
                tree.dispatch_pointer(
                    PointerEvent::single(kind, point, MouseButton::Left),
                    &mut hover,
                    &mut capture,
                );
            }
            assert!(mgr.completion_add_visible.get());
            assert!(!mgr.edit_visible.get(), "no code or weight fields");
            assert_eq!(mgr.completion_add_target.get(), cat);
            mgr.edit_text.set(sample.to_string());
            crate::rpc::force_mock_error(rpc, Some("未能写入"));
            mgr.submit_completion();
            crate::rpc::force_mock_error(rpc, None);
            assert!(mgr.completion_add_visible.get());
            assert_eq!(mgr.edit_text.get(), sample);
            crate::rpc::take_mock_calls();
            mgr.submit_completion();
            assert!(!mgr.completion_add_visible.get());
            let calls = crate::rpc::take_mock_calls();
            assert!(
                calls
                    .iter()
                    .any(|(m, args)| m == rpc && *args == json!({"text":sample}))
            );
            assert!(calls.iter().any(|(m, _)| m == mgr.current_spec().rpc.list));
        }
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    /// 「*」说明行：只在候选调整出现；拼音/英文域恒显示，其它域看表里有无 `*` 行。
    #[test]
    fn star_hint_follows_category_domain_and_rows() {
        let star = WordRow::from_json(
            WordCategory::Shadow,
            &json!({ "code": "*", "word": "屏", "type": "delete" }),
        );
        let plain = WordRow::from_json(
            WordCategory::Shadow,
            &json!({ "code": "ab", "word": "阿", "type": "delete" }),
        );
        let shadow = WordCategory::Shadow;
        assert!(star_hint_visible(shadow, DomainKind::Pinyin, &[]));
        assert!(star_hint_visible(
            shadow,
            DomainKind::English,
            std::slice::from_ref(&plain)
        ));
        assert!(!star_hint_visible(
            shadow,
            DomainKind::Codetable,
            std::slice::from_ref(&plain)
        ));
        assert!(star_hint_visible(
            shadow,
            DomainKind::Codetable,
            &[plain, star.clone()]
        ));
        assert!(
            !star_hint_visible(WordCategory::UserDict, DomainKind::Pinyin, &[star]),
            "其它类别不显示"
        );
    }

    /// 勾选状态和窄窗下搜索框仍占据操作区左端，整列批量按钮不会挤掉它。
    #[test]
    fn toolbar_search_shrinks_but_stays_inside() {
        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![crate::state::SchemaInfo {
            id: "wb".into(),
            name: "五笔".into(),
            kind: "codetable".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.sub_tab.set(0);
        mgr.on_nav_changed();
        let row = WordRow::from_json(WordCategory::UserDict, &json!({"code":"aa","text":"甲"}));
        mgr.toggle_selected(&row);
        let search_bounds = |w: i32| {
            let mut tree = Tree::new();
            let rid = build_toolbar(&mgr).width(w).build(&mut tree);
            tree.root = Some(rid);
            tree.layout_root(Size::new(w, 110), &mut windui::text::NullTextEngine);
            let row1 = tree.get(rid).unwrap().children[0];
            let holder = *tree.get(row1).unwrap().children.iter()
                .find(|id| tree.get(**id).unwrap().effective_visible())
                .expect("可见的搜索框");
            let search = *tree.get(holder).unwrap().children.last().unwrap();
            tree.abs_bounds(search)
        };
        for width in [348, 640, 900] {
            let search = search_bounds(width);
            assert_eq!(search.x, 0, "搜索框靠左");
            assert!(
                search.w >= 120 && search.x + search.w <= width,
                "{search:?}"
            );
        }
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    #[test]
    fn select_page_control_updates_rows_without_moving_the_first_result() {
        use windui::event::{MouseButton, PointerEvent, PointerKind};
        use windui::geometry::Point;
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "pinyin".into(),
            name: "拼音".into(),
            kind: "pinyin".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.apply_rows(&json!({"items":[
            {"code":"ling","text":"凌","weight":80},
            {"code":"ling","text":"铃","weight":60}
        ],"total":2}));
        let mut tree = Tree::new();
        let root = Element::col()
            .fill()
            .child(build_toolbar(&mgr))
            .child(build_table(&mgr).weight(1.0))
            .child(build_selection_bar(&mgr))
            .child(build_pagination(&mgr))
            .build(&mut tree);
        tree.root = Some(root);
        let layout = |tree: &mut Tree| {
            tree.layout_root(Size::new(394, 330), &mut windui::text::NullTextEngine);
        };
        layout(&mut tree);
        let children = tree.get(root).unwrap().children.clone();
        let toolbar = tree.get(children[0]).unwrap().children[0];
        let select_page = *tree.get(toolbar).unwrap().children.last().unwrap();
        let start = tree.abs_bounds(children[1]).y;
        for count in [2, 0] {
            let rect = tree.abs_bounds(select_page);
            assert!(rect.w > 0 && rect.x + rect.w <= 394);
            let point = Point::new(rect.x + 5, rect.y + rect.h / 2);
            let (mut hover, mut capture) = (None, None);
            for kind in [PointerKind::Down, PointerKind::Up] {
                tree.dispatch_pointer(
                    PointerEvent::single(kind, point, MouseButton::Left),
                    &mut hover,
                    &mut capture,
                );
            }
            layout(&mut tree);
            assert_eq!(mgr.selected_count.get(), count);
            assert_eq!(tree.get(children[2]).unwrap().effective_visible(), count > 0);
            assert_eq!(tree.abs_bounds(children[1]).y, start);
        }
    }

    /// 分库问题提示：选中有问题的分库才占一行，其余时候不占位。
    #[test]
    fn lib_notice_only_for_a_library_with_issues() {
        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![crate::state::SchemaInfo {
            id: "wb".into(),
            name: "五笔".into(),
            kind: "codetable".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.sub_tab.set(0);
        mgr.reload();
        let layout = |mgr: &DictManagerState| {
            let root = Element::col()
                .width(800)
                .height(600)
                .child(build_lib_notice(mgr))
                .child(Element::leaf().width_match().weight(1.0));
            let mut tree = Tree::new();
            let rid = root.build(&mut tree);
            tree.root = Some(rid);
            tree.layout_root(Size::new(800, 600), &mut windui::text::NullTextEngine);
            let kids = tree.get(rid).unwrap().children.clone();
            (tree.abs_bounds(kids[0]).h, tree.abs_bounds(kids[1]).h)
        };
        let (_, rest) = layout(&mgr);
        assert_eq!(rest, 600, "主词库上不占位");
        mgr.select_lib(Some("hangye".into()));
        let (bar, rest) = layout(&mgr);
        assert!(bar > 0 && bar < 40, "提示高 {bar}");
        assert_eq!(bar + rest, 600);
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    /// 导入/导出对话框必须能真的搭起来并完成布局。
    ///
    /// windui 的部件约束多是**运行时 downcast**（`config_button` 那类 `debug_assert!`），
    /// 编译期一律放行——「特殊模式」节就因为给 `segmented` 加了 `.small()` 而一打开就崩，
    /// 编译和既有测试全绿。目标方案下拉与提示条是新加的部件组合，这里过一遍布局。
    #[test]
    fn io_dialogs_build_and_layout() {
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![
            SchemaInfo {
                id: "wb".into(),
                name: "五笔86".into(),
                kind: "codetable".into(),
                ..Default::default()
            },
            SchemaInfo {
                id: "mx".into(),
                name: "五笔拼音混输".into(),
                kind: "mixed".into(),
                ..Default::default()
            },
        ];
        // 走真实构造，不在夹具里另抄一份 skip —— 抄一份就等于把偏移 bug 一起复制进测试。
        mgr.io_target_items.set(mgr.io_target_item_list());
        // 混输目标：提示条非空、勾选行只剩候选调整——恰是最容易出问题的那一档。
        mgr.io_target.set(1);
        mgr.io_scope_note.set("混输方案说明".into());
        mgr.io_auto_note.set("已自动切换".into());
        mgr.import_confirm_visible.set(true);
        mgr.export_visible.set(true);

        let mut tree = Tree::new();
        let root = Element::stack()
            .width(800)
            .height(600)
            .child(crate::pages::dict::dialogs::build_dict_dialogs(&mgr))
            .build(&mut tree);
        tree.root = Some(root);
        layout(&mut tree);
    }

    /// 组装最小词库页视图（同 build_page 的表格接线：导航 effect + host_signal 表格），
    /// 复现「切换类别 → 整表重建」的真实多帧时序。
    fn table_view(mgr: &DictManagerState) -> Element {
        let dom_v = mgr.domain;
        let sub_v = mgr.sub_tab;
        let m_eff = mgr.clone();
        let effect = reactive_effect(
            move || {
                dom_v
                    .version()
                    .wrapping_mul(1_000_003)
                    .wrapping_add(sub_v.version())
            },
            move || m_eff.on_nav_changed(),
        );
        let m_tbl = mgr.clone();
        let host = Element::host_signal(mgr.table_epoch, move |_| build_table(&m_tbl));
        Element::stack()
            .width(800)
            .height(600)
            .child(host)
            .child(effect)
    }

    fn layout(tree: &mut Tree) {
        tree.layout_root(Size::new(800, 600), &mut windui::text::NullTextEngine);
    }

    /// (表头单元格数, 正文行数) —— 表格结构 col[header, divider, scroll[col(挂正文 widget)]]。
    fn table_shape(tree: &Tree) -> (usize, usize) {
        let root = tree.root.unwrap();
        let table = tree.get(root).unwrap().children[0]; // host 容器的首子 = 表格
        let table = tree.get(table).unwrap().children[0]; // host_signal 内层（重建宿主的子）
        let header = tree.get(table).unwrap().children[0];
        let scroll = *tree.get(table).unwrap().children.last().unwrap();
        let body = tree.get(scroll).unwrap().children[0];
        (
            tree.get(header).unwrap().children.len(),
            tree.get(body).unwrap().children.len(),
        )
    }

    fn menu_labels(items: &[MenuItem]) -> Vec<String> {
        items
            .iter()
            .filter(|i| !i.separator)
            .map(|i| i.label.clone())
            .collect()
    }

    #[test]
    fn personal_library_menu_keeps_page_selection_and_scheme_tools_in_context() {
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "pinyin".into(),
            name: "拼音".into(),
            kind: "pinyin".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.sub_tab.set(0);
        let labels = || menu_labels(&library_actions(&mgr));
        assert!(labels().iter().any(|l| l == "导出方案数据…"));
        assert!(labels().iter().any(|l| l == "系统词库统计…"));
        assert!(labels().iter().any(|l| l == "刷新"));
        assert!(!labels().iter().any(|l| l == "全选本页"));
        mgr.apply_rows(&json!({"items":[
            {"code":"ling","text":"凌","weight":80},
            {"code":"ling","text":"铃","weight":60}
        ],"total":2}));
        assert!(labels().iter().any(|l| l == "全选本页"));
        mgr.toggle_select_page();
        assert!(labels().iter().any(|l| l == "取消本页全选"));
    }

    /// 菜单里**不出现行内容本身**（词条 / 编码）。
    ///
    /// ★ 菜单宽度按最宽项算：整句短语或长编码放进去，一行长文本就把整个菜单撑成一大片，
    /// 操作反而看不清。曾用它当"作用对象"的标题，但菜单本就弹在指针处、紧贴被右击那行，
    /// 标注的收益抵不过这个代价。判据查**任何项**都不含行内容，而不只是首项——
    /// 换个位置塞回去同样会撑宽。
    #[test]
    fn row_menu_never_echoes_row_content() {
        let mgr = DictManagerState::new();
        let long = "这是一条很长很长的短语内容会把菜单撑得很宽";
        mgr.apply_rows(&json!([
            { "code": "averylongcodehere", "text": long, "weight": 1000, "enabled": true, "isSystem": true },
        ]));
        for it in row_menu_items(&mgr, 0) {
            assert!(
                !it.label.contains(long) && !it.label.contains("averylongcodehere"),
                "菜单项「{}」回显了行内容，会把菜单撑宽",
                it.label
            );
            assert!(
                it.subtitle.is_none(),
                "副标题同样会撑宽（且让行高变高），项「{}」不该有",
                it.label
            );
        }
    }

    /// 系统短语：只读类别。菜单给「查看/启用/复制」，并把藏在查看对话框二层的
    /// 「转为用户短语」提到一层（`OpFlags::claim_as_user` 的注释说明它是因操作列
    /// 挤不下才下沉的，右键菜单没有宽度约束）。
    #[test]
    fn system_phrase_row_menu_surfaces_claim_as_user() {
        let mgr = DictManagerState::new();
        mgr.apply_rows(&json!([
            { "code": "rq", "text": "$date", "weight": 1000, "enabled": true, "isSystem": true },
        ]));
        let items = row_menu_items(&mgr, 0);
        assert_eq!(
            menu_labels(&items),
            [
                "查看…",
                "转为用户短语",
                "启用",
                "复制编码",
                "复制词条",
                "复制为一键导入文本"
            ]
        );
        assert!(items.iter().find(|i| i.label == "启用").unwrap().checked);
        assert!(
            !items.iter().any(|i| i.label == "删除"),
            "系统短语不可删除，菜单里不该出现"
        );
    }

    /// 「复制为一键导入文本」是**短语两级专有**（`OpFlags::share_text`）。
    ///
    /// ★ 判据挂在 ops 上而不是写成 `category == PhraseUser`：`wind:p1` 只承载
    /// `code` + `text` 二元组，用户词库的 weight、词频的 count、候选调整的 candId
    /// 它一个都表达不了。给这些类别开等于生成一串**看着像、装进去缺一半**的文本，
    /// 而缺的那一半在对方导入成功之后才显形（词序不对、规则失效），无从归因。
    #[test]
    fn share_as_import_text_is_phrase_only() {
        const LABEL: &str = "复制为一键导入文本";

        // 用户短语：有
        let mgr = DictManagerState::new();
        mgr.sub_tab.set(1);
        assert_eq!(
            mgr.current_spec().category,
            WordCategory::PhraseUser,
            "前提：域 0 的第二个子标签是用户短语"
        );
        mgr.apply_rows(&json!({ "items": [
            { "code": "kx", "text": "(＾▽＾)", "weight": 1000, "enabled": true },
        ], "total": 1 }));
        assert!(
            menu_labels(&row_menu_items(&mgr, 0))
                .iter()
                .any(|l| l == LABEL),
            "用户短语该有分发入口"
        );

        // 用户词库：没有
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "wb".into(),
            name: "五笔".into(),
            kind: "codetable".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.on_nav_changed();
        mgr.apply_rows(&json!({ "items": [
            { "code": "aaaa", "text": "工", "weight": 0 },
        ], "total": 1 }));
        assert_eq!(mgr.current_spec().category, WordCategory::UserDict, "前提");
        assert!(
            !menu_labels(&row_menu_items(&mgr, 0))
                .iter()
                .any(|l| l == LABEL),
            "★ 用户词库的 weight 分发格式装不下，不该有这个入口"
        );
    }

    /// 用户词库：可编辑可删除、无查看/转正/启用开关。菜单必须与操作列同一套 ops 判据
    /// ——两处各写一份分支，加类别时必漏一边。
    #[test]
    fn user_dict_row_menu_matches_the_action_column_ops() {
        // 分库列表取自 mock：不开它就看运气，得等别的测试恰好开着 mock 时取到。
        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "wb".into(),
            name: "五笔".into(),
            kind: "codetable".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.on_nav_changed();
        mgr.apply_rows(&json!({ "items": [
            { "code": "aaaa", "text": "工", "weight": 0 },
        ], "total": 1 }));
        let spec = mgr.current_spec();
        assert!(
            spec.ops.edit && spec.ops.remove,
            "前提：用户词库可编辑可删除"
        );

        let items = row_menu_items(&mgr, 0);
        assert_eq!(
            menu_labels(&items),
            // 「移动到」：mock 里这个方案有分库，主词库的词可以移过去。
            ["编辑…", "移动到", "复制编码", "复制词条", "删除"]
        );
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    /// 在表格第 `row` 行第 `col` 格上双击（Down cc=2 + Up，同真实点击分发）。
    fn double_click_cell(tree: &mut Tree, row: usize, col: usize) {
        use windui::event::{MouseButton, PointerEvent, PointerKind};
        let root = tree.root.unwrap();
        let scroll = *tree.get(root).unwrap().children.last().unwrap();
        let body = tree.get(scroll).unwrap().children[0];
        let tr = tree
            .get(tree.get(body).unwrap().children[row])
            .unwrap()
            .children[0];
        let cell = tree.get(tr).unwrap().children[col];
        let b = tree.abs_bounds(cell);
        let at = windui::geometry::Point::new(b.x + b.w / 2, b.y + b.h / 2);
        let (mut hover, mut capture) = (None, None);
        let down = PointerEvent {
            kind: PointerKind::Down,
            pos: at,
            button: MouseButton::Left,
            click_count: 2,
            mods: windui::event::Mods::default(),
        };
        tree.dispatch_pointer(down, &mut hover, &mut capture);
        tree.dispatch_pointer(
            PointerEvent::single(PointerKind::Up, at, MouseButton::Left),
            &mut hover,
            &mut capture,
        );
    }

    /// 走真实点击分发：一级词库表双击某行进入该库的词条表，二级词条表双击某行打开加词对话框。
    #[test]
    fn double_clicking_system_dict_rows_dispatches() {
        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "py".into(),
            name: "全拼".into(),
            kind: "pinyin".into(),
            scheme: "full".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.on_nav_changed();
        mgr.open_sys_cats();
        let layout = |mgr: &DictManagerState| {
            let mut tree = Tree::new();
            let root = build_table(mgr).build(&mut tree);
            tree.root = Some(root);
            tree.layout_root(Size::new(900, 600), &mut windui::text::NullTextEngine);
            tree
        };
        // 一级：双击「名称」格（第 1 列）
        let code = mgr.display_row(2).expect("一级表有第 3 行").code;
        let mut tree = layout(&mgr);
        double_click_cell(&mut tree, 2, 1);
        assert_eq!(mgr.cats.viewing.get().as_deref(), Some(code.as_str()));
        assert_eq!(mgr.current_category(), WordCategory::SysEntries);
        // 二级：双击词条行 = 加进用户词库
        let mut tree = layout(&mgr);
        double_click_cell(&mut tree, 1, 1);
        assert!(mgr.edit_visible.get(), "二级表双击仍是加进用户词库");
        assert_eq!(mgr.edit_text.get(), "词1");
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    #[test]
    fn system_subtable_heading_leaves_the_current_sort_alone() {
        use windui::event::{CursorShape, MouseButton, PointerEvent, PointerKind};
        use windui::geometry::Point;

        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "py".into(),
            name: "全拼".into(),
            kind: "pinyin".into(),
            scheme: "full".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.on_nav_changed();
        mgr.open_sys_cats();
        activate_row(&mgr, 0);
        assert!(mgr.cats.has_tables());
        let selected_sort = Some(SortKey::asc(0));
        mgr.sort.set(selected_sort);
        let mut tree = Tree::new();
        let table = build_table(&mgr).width(800).height(600).build(&mut tree);
        tree.root = Some(table);
        layout(&mut tree);
        let header = tree.get(table).unwrap().children[0];
        let cells = tree.get(header).unwrap().children.clone();
        let mut static_count = 0;
        for (i, cell) in cells.iter().enumerate() {
            let bounds = tree.abs_bounds(*cell);
            let point = Point::new(bounds.x + bounds.w / 2, bounds.y + bounds.h / 2);
            let hit = tree.hit_test(point).expect("列头可命中");
            let sortable = mgr
                .current_spec()
                .columns
                .get(i)
                .is_some_and(|c| super::super::sys_cats::sys_sortable(c.field));
            if sortable {
                assert_eq!(tree.cursor_at(hit), CursorShape::Hand);
            } else {
                static_count += 1;
                assert_eq!(tree.cursor_at(hit), CursorShape::Arrow);
                let (mut hover, mut capture) = (None, None);
                for kind in [PointerKind::Down, PointerKind::Up] {
                    tree.dispatch_pointer(
                        PointerEvent::single(kind, point, MouseButton::Left),
                        &mut hover,
                        &mut capture,
                    );
                }
                assert_eq!(mgr.sort.get(), selected_sort);
            }
        }
        assert_eq!(static_count, 2, "子表和操作都是静态列头");
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    /// 系统词库两级的右键菜单与双击：一级「查看词条 / 信息 / 启用」（主库的启用灰掉），二级
    /// 「加进用户词库」+ 复制；一级双击等同 [查看]，二级双击加词。
    #[test]
    fn system_dict_menus_and_double_click() {
        let _g = crate::rpc::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("WIND_RPC_MOCK", "1") };
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "py".into(),
            name: "全拼".into(),
            kind: "pinyin".into(),
            scheme: "full".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        mgr.on_nav_changed();
        mgr.open_sys_cats();
        let main = row_menu_items(&mgr, 0);
        assert_eq!(
            menu_labels(&main),
            ["查看词条", "信息…", "启用", "复制词条"]
        );
        assert!(!main[2].enabled, "主库的启用灰掉");
        assert!(row_menu_items(&mgr, 1)[2].enabled);
        activate_row(&mgr, 2);
        assert_eq!(
            mgr.cats.viewing.get().as_deref(),
            Some("cell_idiom"),
            "一级表双击进入该库，同 [查看]"
        );
        assert_eq!(
            menu_labels(&row_menu_items(&mgr, 0)),
            ["加进用户词库…", "复制编码", "复制词条"]
        );
        activate_row(&mgr, 1);
        assert!(mgr.edit_visible.get());
        assert_eq!(mgr.edit_text.get(), "词1");
        // 表格建得出来（启用格是勾选框、操作列是按钮）
        for _ in 0..2 {
            let mut tree = Tree::new();
            let root = build_table(&mgr).build(&mut tree);
            tree.root = Some(root);
            tree.layout_root(Size::new(800, 600), &mut windui::text::NullTextEngine);
            mgr.leave_sys_dict();
        }
        unsafe { std::env::remove_var("WIND_RPC_MOCK") };
    }

    /// ★★ 快捷输入：**出厂条目不可删、不可改模板**，用户自己加的才可以。
    ///
    /// 这是本页第一个「同类别里两种行权限不同」的域，判据在 `spec::row_ops` 一处，
    /// 菜单与操作列都读它。曾经操作列漏读、仍用类别级 `spec.ops.remove`，于是出厂条目上
    /// 也摆出了删除按钮，按下去收到 core 一句「缺少参数 kind」（通用删除路径发的是
    /// `(code, text)`，而快捷输入的主键是 `(kind, id)`）——两个症状同一个根因。
    #[test]
    fn quick_format_factory_row_offers_no_delete() {
        let mgr = DictManagerState::new();
        mgr.domain.set(DOMAIN_QUICK);
        mgr.on_nav_changed();
        mgr.apply_rows(&json!([
            { "kind": "date", "id": "date.cn", "text": "$Y年", "displayPos": 1,
              "moveIndex": 0, "enabled": true, "adjusted": true, "user": false, "sample": "2026年" },
            { "kind": "date", "id": "date.u1", "text": "$Y/$M", "displayPos": 2,
              "moveIndex": 1, "enabled": true, "adjusted": false, "user": true, "sample": "2026/8" }
        ]));

        // 第 0 行：出厂条目——能停用、能恢复默认，但不能删、不能改模板
        let factory = menu_labels(&row_menu_items(&mgr, 0));
        assert!(
            !factory.iter().any(|l| l == "删除"),
            "★ 出厂条目不该有删除入口: {factory:?}"
        );
        assert!(
            !factory.iter().any(|l| l == "编辑模板…"),
            "★ 出厂条目的模板不可改: {factory:?}"
        );
        assert!(
            factory.iter().any(|l| l == "启用"),
            "但可以停用: {factory:?}"
        );
        assert!(
            factory.iter().any(|l| l == "恢复此条默认"),
            "调整过的出厂条目可恢复: {factory:?}"
        );

        // 第 1 行：用户条目——可删、可改模板；「恢复此条默认」对它无意义，应禁用
        let mine = row_menu_items(&mgr, 1);
        let labels = menu_labels(&mine);
        assert!(
            labels.iter().any(|l| l == "删除"),
            "用户条目可删: {labels:?}"
        );
        assert!(
            labels.iter().any(|l| l == "编辑模板…"),
            "用户条目可改模板: {labels:?}"
        );
        assert!(
            !mine
                .iter()
                .find(|i| i.label == "恢复此条默认")
                .map(|i| i.enabled)
                .unwrap_or(false),
            "用户条目没有「默认」可回到，该项应禁用"
        );
    }

    /// 没有任何行级操作的类别（词频只有批量清空），菜单不该因为"操作组为空"而留下孤立分隔线。
    ///
    /// ★ 症状很轻微、很容易漏：菜单里凭空多一条线，功能全对。判据直接查连续/首尾分隔线，
    /// 而不是比对某个类别的期望列表——后者只锁住写测试那天的那一个类别。
    #[test]
    fn empty_op_group_leaves_no_stray_separator() {
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "wb".into(),
            name: "五笔".into(),
            kind: "codetable".into(),
            ..Default::default()
        }];
        mgr.domain.set(GLOBAL_DOMAINS);
        // 逐个走一遍该域的所有子标签，任何一类都不许出现孤线。
        let mut saw_empty_group = 0;
        for (i, tab) in mgr.tabs_for_domain().into_iter().enumerate() {
            mgr.sub_tab.set(i);
            mgr.on_nav_changed();
            mgr.apply_rows(&json!({ "items": [
                { "code": "aaaa", "text": "工", "weight": 1, "count": 1 },
            ], "total": 1 }));
            let spec = mgr.current_spec();
            if !(spec.ops.view
                || spec.ops.edit
                || spec.ops.claim_as_user
                || spec.ops.set_enabled
                || spec.ops.promote
                || spec.ops.remove_rule)
            {
                saw_empty_group += 1;
            }
            let items = row_menu_items(&mgr, 0);
            if items.is_empty() {
                continue;
            }
            assert!(
                !items[0].separator && !items[items.len() - 1].separator,
                "{tab:?}：菜单首尾不该是分隔线"
            );
            for w in items.windows(2) {
                assert!(
                    !(w[0].separator && w[1].separator),
                    "{tab:?}：出现连续分隔线，说明某一组为空却仍写下了分隔线"
                );
            }
        }
        // 自证有效：本轮必须真的遇到过"操作组为空"的类别，否则上面的断言只是空转。
        assert!(
            saw_empty_group > 0,
            "该域下没有任何「无行级操作」的类别，这条测试没测到要防的情况——\
             ops 配置若有调整，换一个仍有空操作组的数据域"
        );
    }

    /// 回归守护：表格正文反复重建，活跃 signal 槽位不增长。
    ///
    /// 行内「启用」开关的 signal 由 `build_row_actions` **逐行现建**，回收全靠 windui 表格
    /// 自持的 `SignalScope`（0.12 起，见其 CHANGELOG「重建子树时构建期信号永久累积」）。
    /// 本仓曾为绕开旧版「arena 只增不减」写过一个按显示下标复用的手工池，上游修掉根因后
    /// 那个池反而会在回收后留下悬垂句柄。这条断言同时锁两端：上游若丢掉回收、或本仓再退回
    /// 池化，系统短语每敲一个搜索键泄漏一批槽位的老问题就会立刻现形。
    #[test]
    fn table_rebuild_does_not_leak_signals() {
        let mgr = DictManagerState::new();
        let rows = |n: i64| {
            json!([
                { "code": "rq", "text": "$date", "weight": n, "enabled": true, "isSystem": true },
                { "code": "dd", "text": "(^_^)", "weight": n, "enabled": false, "isSystem": true },
            ])
        };
        mgr.apply_rows(&rows(1000));
        let mut tree = Tree::new();
        let root = table_view(&mgr).build(&mut tree);
        tree.root = Some(root);
        layout(&mut tree);
        assert_eq!(table_shape(&tree).1, 1, "默认只展示已启用的短语");

        // 首轮重建后取基线：建树那一轮还含着不属于行的一次性信号。
        mgr.apply_rows(&rows(1));
        layout(&mut tree);
        let base = windui::signal::stats().live;
        for i in 2..22 {
            mgr.apply_rows(&rows(i));
            layout(&mut tree);
        }
        let after = windui::signal::stats().live;
        assert_eq!(
            after,
            base,
            "20 轮正文重建后活跃 signal 应回到基线（泄漏 {} 个）",
            after as i64 - base as i64
        );
    }

    /// 越界下标（数据刚被换掉、菜单构建器拿到旧下标）返回空菜单而不是 panic。
    /// 空 `Vec` 在框架侧就是"不弹"，正是想要的行为。
    #[test]
    fn row_menu_on_a_stale_index_yields_nothing() {
        let mgr = DictManagerState::new();
        assert!(row_menu_items(&mgr, 7).is_empty());
    }

    /// 接线守护：在**真实表格**上派发右键，菜单要真的弹出来。
    ///
    /// 上面几条只验证菜单内容——`.on_row_context_menu` 忘了接、或接到了错误的节点
    /// （表格结构是 col[header, divider, scroll[body]]，挂错一层就没反应），它们照样全绿。
    #[test]
    fn right_clicking_a_table_row_opens_the_menu() {
        use windui::event::{MouseButton, PointerEvent, PointerKind};
        use windui::geometry::Point;

        let mgr = DictManagerState::new();
        mgr.apply_rows(&json!([
            { "code": "rq", "text": "$date", "weight": 1000, "enabled": true, "isSystem": true },
            { "code": "dd", "text": "(^_^)", "weight": 1000, "enabled": false, "isSystem": true },
        ]));
        let mut tree = Tree::new();
        let root = table_view(&mgr).build(&mut tree);
        tree.root = Some(root);
        layout(&mut tree);
        assert_eq!(table_shape(&tree).1, 1, "默认只展示已启用的短语");

        // 表头约 38px 高，首行落在其下。x=100 在编码列内。
        let (mut hover, mut capture) = (None, None);
        let res = tree.dispatch_pointer(
            PointerEvent::single(PointerKind::Down, Point::new(100, 60), MouseButton::Right),
            &mut hover,
            &mut capture,
        );
        let menu = res.menu.expect("右击正文行应弹出行菜单");
        assert!(
            menu.items.iter().any(|i| i.label == "复制编码"),
            "弹出的应是词库行菜单，实际：{:?}",
            menu_labels(&menu.items)
        );
    }

    #[test]
    fn nav_switch_and_back_rebuilds_table_with_data() {
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "wb".into(),
            name: "五笔".into(),
            kind: "codetable".into(),
            scheme: String::new(),
            hidden: false,
        }];
        // 初始类别 = 系统短语，注入 2 行。
        mgr.apply_rows(&json!([
            { "code": "rq", "text": "$date", "weight": 1000, "enabled": true, "isSystem": true },
            { "code": "dd", "text": "(^_^)", "weight": 1000, "enabled": false, "isSystem": true },
        ]));

        let mut tree = Tree::new();
        let root = table_view(&mgr).build(&mut tree);
        tree.root = Some(root);
        layout(&mut tree);
        assert_eq!(
            table_shape(&tree),
            (3, 1),
            "初始：系统短语 2 数据列 + 操作列，1 条已启用"
        );
        assert!(
            mgr.current_spec().ops.reset_default,
            "系统短语应有恢复默认操作"
        );

        // 切到五笔域用户词库：effect 触发 on_nav_changed（reload 后数据到达以 apply_rows 模拟）。
        mgr.domain.set(GLOBAL_DOMAINS);
        layout(&mut tree);
        mgr.apply_rows(&json!({ "items": [
            { "code": "aaaa", "text": "工", "weight": 0 },
            { "code": "ggkg", "text": "王中", "weight": 5 },
            { "code": "wghg", "text": "程序", "weight": 3 },
        ], "total": 3 }));
        layout(&mut tree);
        assert_eq!(
            table_shape(&tree),
            (4, 3),
            "切换后：用户词库 3 数据列 + 操作列，3 行"
        );

        // 切回命令短语（系统短语）：表格应重建回短语列集并显示数据。
        mgr.domain.set(DOMAIN_PHRASE);
        layout(&mut tree);
        mgr.apply_rows(&json!([
            { "code": "rq", "text": "$date", "weight": 1000, "enabled": true, "isSystem": true },
            { "code": "dd", "text": "(^_^)", "weight": 1000, "enabled": false, "isSystem": true },
        ]));
        layout(&mut tree);
        assert_eq!(table_shape(&tree), (3, 1), "切回后：系统短语列集恢复，1 条已启用");
        assert!(
            mgr.current_spec().ops.reset_default,
            "切回系统短语后恢复默认操作应可用（按钮 visible_when 据此显隐）"
        );
        assert!(mgr.empty_msg.get().is_empty(), "有数据时不应显示空态提示");
    }

    /// 命令行深链（`--page dict --schema wb --type shadow`）在挂着导航 effect 的真实
    /// 视图里跑完整多帧：定位后 effect 会在下一帧触发 `on_nav_changed`——若 `navigate_to`
    /// 没有提前对齐 `last_domain`/`sub_tab_memory`，这里会被打回用户词库的 3 列。
    #[test]
    fn deep_link_lands_on_shadow_tab_across_layout_frames() {
        let mgr = DictManagerState::new();
        *mgr.schemas.borrow_mut() = vec![SchemaInfo {
            id: "wb".into(),
            name: "五笔".into(),
            kind: "codetable".into(),
            scheme: String::new(),
            hidden: false,
        }];

        let mut tree = Tree::new();
        let root = table_view(&mgr).build(&mut tree);
        tree.root = Some(root);
        layout(&mut tree);

        assert_eq!(
            mgr.apply_deep_link("wb", Some(LogicalTab::Shadow)),
            None,
            "五笔（码表）域有候选调整，应完全命中、无降级提示"
        );
        layout(&mut tree); // effect 在这一帧跑 on_nav_changed
        // 候选调整走服务端分页，返回 `{items,total}`（裸数组会被 parse_list 读成空表）。
        mgr.apply_rows(&json!({ "items": [
            { "code": "ab", "word": "阿", "type": "pin", "position": 1 },
            { "code": "cd", "word": "屏", "type": "delete" },
        ], "total": 2 }));
        layout(&mut tree);

        assert_eq!(mgr.current_category(), WordCategory::Shadow);
        assert_eq!(
            table_shape(&tree),
            (5, 2),
            "候选调整 4 数据列（编码/词/类型/位置）+ 操作列，2 行"
        );
    }
}
