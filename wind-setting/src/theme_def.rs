//! 设置窗口的亮/暗主题定义（对齐 wind-ui-rust examples/ime.rs 配色）。
//!
//! 通过 `App::theme_handle()` 在运行期切换：标题栏的"亮/暗"按钮调
//! `handle.set(theme_for(dark))` 即可整窗换肤（所有 `*_role` 节点自动跟随）。

use windui::prelude::*;

/// 设置行 hint 悬浮提示的换行宽度（逻辑 px）。设置窗口比库默认场景更宽，
/// 稍微放宽避免过短说明也被强制拆成两三行。
pub const TOOLTIP_MAX_W: f32 = 320.0;

/// 表单行排版（`Element::setting_row` / `setting_row_desc` / `field` 一并适用）。
///
/// 这些值原是 `widgets.rs` 顶部的一组私有常量，本仓自建的行构造器逐个读它们；行的实现
/// 收敛到库之后，它们的去处只能是主题——库刻意不让尺寸进构造器签名（一个应用里的表单行
/// 必须整齐划一，逐行传尺寸只会让每处各写一个近似值）。
///
/// 层次策略仍是**字号分层**（标题 14 / 说明 12）而非字重：DirectWrite 下雅黑 300–500 均落
/// Regular（细分字重无效），600 起才是 Bold，而整页行标题全加粗过重、显乱。
///
/// 说明最多展示两行，窄窗口下的余文仍由控件提供悬停提示。
fn apply_form_theme(t: &mut Theme) {
    t.form.label_size = Some(14.0);
    t.form.label_weight = Some(500);
    t.form.desc_size = Some(12.0);
    t.form.row_height = Some(40);
    t.form.gap = Some(12);
    t.form.row_pad_y = Some(10);
    t.form.label_max_lines = Some(1);
    t.form.desc_max_lines = Some(2);
    t.anim.fast = Some(85);
    t.anim.normal = Some(145);
    t.anim.slow = Some(210);
}

/// 亮色主题，紫色强调配白字。
pub fn light_theme() -> Theme {
    let mut t = Theme::default();
    let p = &mut t.palette;
    p.accent = Color::hex(0x5946BD);
    // 同 accent::derive 亮档，HSL 亮度分别乘 0.90 和 0.77。
    p.accent_hover = Color::hex(0x4F3DAC);
    p.accent_active = Color::hex(0x443493);
    p.on_accent = Color::WHITE;
    p.bg = Color::hex(0xF6F6FB);
    p.surface = Color::hex(0xFFFFFF);
    p.surface_alt = Color::hex(0xF1F3F8);
    p.text = Color::hex(0x1C2234);
    p.text_muted = Color::hex(0x505A70);
    p.danger = Color::hex(0xBA3048);
    p.text_disabled = Color::hex(0xB6BDC9);
    p.border = Color::hex(0xDCE0EC);
    p.divider = Color::hex(0xE7EAF2);
    // track 兼作 outline_soft 按钮静默边（须深于 border，禁用边才有层级）与开关关闭轨道。
    p.track = Color::hex(0xBCC4D4);
    // 输入框提示（"待填写"语义）。
    p.placeholder = Color::hex(0x68738A);
    p.text_subtle = Color::hex(0x68738A);
    // 反色表面按 windui 的约定取正文色 / 窗口底：亮档 tooltip、toast 随之用本仓的蓝灰，
    // 暗档实底按钮换深字时的深字候选也是 `on_surface_inverse`。
    p.surface_inverse = p.text;
    p.on_surface_inverse = p.bg;
    t.metrics.border_width = Len::Physical { px: 1.0 };
    t.metrics.border_width_focus = Len::Physical { px: 2.0 };
    t.tooltip.max_width = Some(TOOLTIP_MAX_W);
    apply_form_theme(&mut t);
    t
}

/// 暗色主题，浅紫色强调配深色字。
pub fn dark_theme() -> Theme {
    let mut t = Theme::dark();
    let p = &mut t.palette;
    p.accent = Color::hex(0xAD9DFF);
    p.accent_hover = Color::hex(0xC0B4FF);
    p.accent_active = Color::hex(0x9988F1);
    p.on_accent = Color::hex(0x17132D);
    // 强调色当前景就用它本身：本仓的暗档强调色（含主题色派生的，见 `accent::derive`）已保证
    // 在卡片上 ≥ 4.5:1。windui 默认再提亮 35%，库画的焦点环、描边按钮会与本仓按
    // `Role::Accent` 画的选中字、图标出现色差。
    p.accent_text = Some(p.accent);
    p.bg = Color::hex(0x161928);
    p.surface = Color::hex(0x1A2333);
    p.surface_alt = Color::hex(0x111420);
    p.text = Color::hex(0xEBEEF5);
    p.text_muted = Color::hex(0xBBC4D9);
    p.danger = Color::hex(0xFF93A1);
    p.text_disabled = Color::hex(0x8893AE);
    p.border = Color::hex(0x313950);
    // 分割线须在暗色卡片(0x1A2333)上可辨（历史教训：太接近会不可见）。
    p.divider = Color::hex(0x2C374C);
    // track 兼作 outline_soft 按钮静默边（须深/亮于 border）与开关关闭轨道。
    p.track = Color::hex(0x46516A);
    // 输入框提示（"待填写"语义）。
    p.placeholder = Color::hex(0x9CA9C1);
    p.text_subtle = Color::hex(0x9CA9C1);
    // 反色表面同亮档。
    p.surface_inverse = p.text;
    p.on_surface_inverse = p.bg;
    t.metrics.border_width = Len::Physical { px: 1.0 };
    t.metrics.border_width_focus = Len::Physical { px: 2.0 };
    t.tooltip.max_width = Some(TOOLTIP_MAX_W);
    apply_form_theme(&mut t);
    t
}

/// 按明暗标志取主题。
pub fn theme_for(dark: bool) -> Theme {
    if dark { dark_theme() } else { light_theme() }
}

/// 按明暗取主题，并换上给定的强调色组（`None` 保留设置窗默认配色）。
///
/// 只动强调色五个槽位（含 `accent_text`）：底色、卡片、文字等仍是设置窗自己的（见 [`crate::accent`] 的取舍）。
/// 用到强调色的静态控件一律走角色色（`bg_role_alpha` / `bg_gradient_roles` / `tint_role`），
/// 换这五个槽位即整窗跟随。
pub fn theme_with_accent(dark: bool, accent: Option<crate::accent::AccentSet>) -> Theme {
    let mut t = theme_for(dark);
    if let Some(a) = accent {
        let p = &mut t.palette;
        p.accent = a.accent;
        p.accent_hover = a.hover;
        p.accent_active = a.active;
        p.on_accent = a.on_accent;
        p.accent_text = Some(a.accent);
    }
    t
}

/// 检测系统是否为暗色（窗口默认主题随系统，不持久化用户切换）。
///
/// Windows：读注册表 `AppsUseLightTheme`（0=暗 / 1=亮）。
/// 失败或非 Windows：回退暗色（与 ime.rs 一致，暗色效果最佳）。
pub fn system_dark() -> bool {
    #[cfg(windows)]
    {
        // 直接调用 winreg API，避免原先启动 reg.exe 子进程带来的 50-200ms 开销。
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(key) =
            hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            && let Ok(v) = key.get_value::<u32, _>("AppsUseLightTheme")
        {
            return v == 0; // 0 = 暗色
        }
        true
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 守护：强调色只能经调色板（角色色）取用。把默认色写成静态色的控件不会跟随
    /// 「主题色：跟随输入法」——换了主题它还是蓝的，而且截图上要切到非默认主题才看得出来。
    #[test]
    fn accent_hex_only_lives_in_theme_def() {
        let palette_hex = ["5946BD", "4F3DAC", "443493", "AD9DFF", "C0B4FF", "9988F1"];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root];
        let mut hits = Vec::new();
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs")
                    && !p.ends_with("theme_def.rs")
                    && !p.ends_with("accent.rs")
                {
                    let text = std::fs::read_to_string(&p).unwrap().to_uppercase();
                    for h in palette_hex {
                        if text.contains(&format!("0X{h}")) {
                            hits.push(format!("{} 含 0x{h}", p.display()));
                        }
                    }
                }
            }
        }
        assert!(
            hits.is_empty(),
            "强调色要用 Role::Accent* 取，别写静态色：\n{}",
            hits.join("\n")
        );
    }

    #[test]
    fn setting_descriptions_and_primary_buttons_are_readable() {
        for t in [light_theme(), dark_theme()] {
            let p = t.palette;
            assert!(crate::accent::contrast(p.text_subtle, p.surface) >= 4.5);
            assert!(crate::accent::contrast(p.danger, p.surface) >= 4.5);
            assert!(crate::accent::contrast(p.accent, p.on_accent) >= 4.5);
            assert!(crate::accent::contrast(p.accent, p.surface) >= 4.5);
        }
    }

    /// 默认暗档的强调前景就是强调色本身，不经 windui 的 35% 提亮（理由见 `dark_theme`）。
    #[test]
    fn dark_accent_text_is_accent() {
        let p = dark_theme().palette;
        assert_eq!(p.accent_text(), p.accent);
    }

    /// 反色表面取本仓自己的正文色 / 窗口底，不落到 windui 默认的 slate。
    #[test]
    fn surface_inverse_follows_own_palette() {
        for dark in [false, true] {
            let p = theme_for(dark).palette;
            assert_eq!(p.surface_inverse, p.text, "dark={dark}");
            assert_eq!(p.on_surface_inverse, p.bg, "dark={dark}");
        }
    }

    #[test]
    fn theme_with_accent_only_touches_accent_slots() {
        let set = crate::accent::AccentSet {
            accent: Color::hex(0x05875F),
            hover: Color::hex(0x047A56),
            active: Color::hex(0x046849),
            on_accent: Color::WHITE,
        };
        let base = theme_for(false);
        let t = theme_with_accent(false, Some(set));
        assert_eq!(t.palette.accent, set.accent);
        assert_eq!(t.palette.accent_hover, set.hover);
        assert_eq!(t.palette.accent_active, set.active);
        assert_eq!(t.palette.accent_text(), set.accent);
        assert_eq!(
            theme_with_accent(true, Some(set)).palette.accent_text(),
            set.accent,
            "暗档强调前景不再另行提亮"
        );
        assert_eq!(t.palette.surface, base.palette.surface);
        assert_eq!(t.palette.text, base.palette.text);
        assert_eq!(
            theme_with_accent(true, None).palette.accent,
            theme_for(true).palette.accent
        );
    }
}
