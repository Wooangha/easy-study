//! The web client's look (web/src/styles.css `:root` tokens) as the kit's theme: its colors in light and dark, the
//! 14px base size (the kit's rem: every `text_sm()`, `p_2()` … scales with it) and its radii. `theme.json` maps the
//! tokens (--surface, --border, --text, --muted, --accent …) onto the kit's color slots — the kit's "background" is the
//! web's --surface (white: dialogs, inputs, menus are white there), the page's --bg is painted where the web shows
//! it (the library's shelf). [`tokens`] gives the tokens themselves to what the app draws on its own (the library's
//! rows, badges …), as the web's CSS uses them.
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme, Icon, Theme, ThemeSet, WindowExt, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// web/src/styles.css's color tokens (--bg … --ok-soft) of the theme in use.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub bg: Hsla,
    pub surface: Hsla,
    pub surface_2: Hsla,
    pub surface_3: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_strong: Hsla,
    pub accent_soft: Hsla,
    pub accent_contrast: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub warn: Hsla,
    pub warn_soft: Hsla,
    pub ok: Hsla,
    pub ok_soft: Hsla,
    pub viewer_bg: Hsla,
}

const LIGHT: [u32; 20] = [
    0xf5f6f8, 0xffffff, 0xf2f4f7, 0xe7eaf0, 0xe3e6eb, 0xcdd2da, 0x1c2230, 0x465063, 0x7a8395, 0x4b6bf5, 0x3656e0, 0xeef1ff, 0xffffff, 0xd33f49,
    0xfdeff0, 0xa86a0c, 0xfff5e0, 0x23875c, 0xe7f6ee, 0xe6e9ee,
];
const DARK: [u32; 20] = [
    0x0e1015, 0x161920, 0x1c2029, 0x252a35, 0x282d38, 0x3a4150, 0xe5e8ee, 0xb5bccb, 0x868fa2, 0x7b91ff, 0x9aabff, 0x1e2542, 0x0e1015, 0xff6b72,
    0x3a1c21, 0xf0b44c, 0x36291a, 0x4cc38a, 0x173326, 0x0a0c10,
];

fn of(values: [u32; 20]) -> Tokens {
    let c = |i: usize| -> Hsla { rgb(values[i]).into() };
    Tokens {
        bg: c(0),
        surface: c(1),
        surface_2: c(2),
        surface_3: c(3),
        border: c(4),
        border_strong: c(5),
        text: c(6),
        text_2: c(7),
        muted: c(8),
        accent: c(9),
        accent_strong: c(10),
        accent_soft: c(11),
        accent_contrast: c(12),
        danger: c(13),
        danger_soft: c(14),
        warn: c(15),
        warn_soft: c(16),
        ok: c(17),
        ok_soft: c(18),
        viewer_bg: c(19),
    }
}

/// CSS `color-mix(in srgb, a weight, b)`: `weight` of `a`, the rest of `b`.
pub fn mix(a: Hsla, b: Hsla, weight: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let m = |x: f32, y: f32| x * weight + y * (1. - weight);
    Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) }.into()
}

/// The tokens of the light or dark theme, whichever is in use.
pub fn tokens(cx: &App) -> Tokens {
    of(if cx.theme().mode.is_dark() { DARK } else { LIGHT })
}

/// A deletion's question (palette::confirm with the red OK).
pub fn confirm_deletion(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    then: impl Fn(&mut Window, &mut App) + 'static,
) {
    confirm(window, cx, title, description, ok, true, then);
}

/// A question as the web's confirm dialog: 취소 (.ghost-btn) and the OK (.primary-btn, red when it deletes: the kit's
/// own danger button is a pale one). Enter answers yes, Esc no. An empty description is left out.
pub fn confirm(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    danger: bool,
    then: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (title, description, ok) = (title.into(), description.into(), ok.into());
    let then = Rc::new(then);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let t = tokens(cx);
        let cancel = es_i18n::msg().common.cancel;
        let (yes, click) = (then.clone(), then.clone());
        alert
            .title(title.clone())
            .when(!description.is_empty(), |a| a.description(description.clone()))
            .show_cancel(true)
            .cancel_text(cancel)
            .ok_text(ok.clone())
            .on_ok(move |_, window, cx| {
                yes(window, cx);
                true
            })
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(8.))
                    .child(dialog_cancel("confirm-cancel", cancel, &t).on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(dialog_ok("confirm-ok", ok.clone(), danger, &t).on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        click(window, cx);
                    })),
            )
    });
}

/// 취소 of a dialog (the web's .confirm-actions .ghost-btn).
pub fn dialog_cancel(id: impl Into<ElementId>, label: impl Into<SharedString>, t: &Tokens) -> Stateful<Div> {
    let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
    h_flex()
        .id(id)
        .flex_none()
        .h(px(34.))
        .px(px(14.))
        .rounded(px(8.))
        .border_1()
        .border_color(t.border)
        .bg(t.surface)
        .text_color(t.text)
        .text_size(px(13.5))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .child(label.into())
}

/// The answer of a dialog (the web's .primary-btn; .is-danger's red when it deletes).
pub fn dialog_ok(id: impl Into<ElementId>, label: impl Into<SharedString>, danger: bool, t: &Tokens) -> Stateful<Div> {
    let color = if danger { t.danger } else { t.accent };
    let hover = if danger { Hsla { l: t.danger.l * 0.85, ..t.danger } } else { t.accent_strong };
    h_flex()
        .id(id)
        .flex_none()
        .h(px(34.))
        .px(px(14.))
        .rounded(px(8.))
        .border_1()
        .border_color(color)
        .bg(color)
        .text_color(t.accent_contrast)
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(hover).border_color(hover))
        .child(label.into())
}

/// The web's `.ghost-btn`: an icon and a label in a bordered button that darkens under the pointer.
pub fn ghost_button(id: impl Into<ElementId>, icon: IconName, label: impl Into<SharedString>, t: &Tokens) -> Stateful<Div> {
    let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
    h_flex()
        .id(id)
        .flex_none()
        .h(px(30.))
        .gap(px(6.))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(t.border)
        .bg(t.surface)
        .text_size(px(13.))
        .text_color(t.text)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .child(Icon::new(icon).size(px(15.)))
        .child(label.into())
}

/// An item of a menu as the web's .popover-item: 13 px, the icon before the label, a dimmed hint at the end, the
/// accent's soft color under the pointer (red when it deletes). The kit's item pads 8 px a side; the web's pads 10,
/// and its highlight covers the item's whole width.
pub fn menu_item(icon: Option<IconName>, label: impl Into<SharedString>, hint: Option<impl Into<SharedString>>, danger: bool) -> PopupMenuItem {
    let (label, hint) = (label.into(), hint.map(Into::into));
    PopupMenuItem::element(move |_, cx| {
        let t = tokens(cx);
        h_flex()
            .flex_1()
            .min_w_0()
            .mx(px(-8.))
            .px(px(10.))
            .py(px(7.))
            .gap(px(8.))
            .rounded(px(6.))
            .text_size(px(13.))
            .line_height(px(19.))
            .hover(|s| s.bg(t.accent_soft))
            .when(danger, |d| d.text_color(t.danger))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .children(icon.map(|i| Icon::new(i).size(px(15.)).flex_none()))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label.clone())),
            )
            .children(hint.clone().map(|h: SharedString| {
                div()
                    .ml_auto()
                    .pl(px(8.))
                    .flex_none()
                    // The web's 45 % of a 200 px menu's item.
                    .max_w(px(80.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .text_color(t.muted)
                    .child(h)
            }))
    })
}

/// The web's `.digest-badge`: a small rounded label (정리본, 정리 중 …).
pub fn pill(label: impl Into<SharedString>, bg: Hsla, fg: Hsla, icon: Option<IconName>) -> Div {
    h_flex()
        .flex_none()
        .gap(px(3.))
        .px(px(7.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .line_height(px(18.))
        .when_some(icon, |p, icon| p.child(Icon::new(icon).size(px(10.))))
        .child(label.into())
}

/// Installs the light and dark themes; `Theme::change` (app.rs apply_theme) then loads the one of the mode.
pub fn install(cx: &mut App) {
    let set: ThemeSet = serde_json::from_str(include_str!("theme.json")).expect("theme.json");
    let pick = |dark: bool| set.themes.iter().find(|t| t.mode.is_dark() == dark).cloned().map(Rc::new).expect("a theme of each mode");
    let (light, dark) = (pick(false), pick(true));
    Theme::update(cx, |theme| {
        // The web's .toaster: under the top bar, at most 420px wide.
        theme.notification.margins.top = px(56.);
        theme.notification.width = px(420.);
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    let mode = Theme::global(cx).mode;
    Theme::change(mode, None, cx);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_theme_file_has_both_modes_and_the_web_tokens() {
        let set: gpui_kit::component::ThemeSet = serde_json::from_str(include_str!("theme.json")).unwrap();
        assert_eq!(set.themes.len(), 2);
        let light = set.themes.iter().find(|t| !t.mode.is_dark()).unwrap();
        assert_eq!(light.font_size, Some(14.));
        let raw: serde_json::Value = serde_json::from_str(include_str!("theme.json")).unwrap();
        // --surface, --text and --accent of web/src/styles.css.
        assert_eq!(raw["themes"][0]["colors"]["background"], "#ffffff");
        assert_eq!(raw["themes"][0]["colors"]["foreground"], "#1c2230");
        assert_eq!(raw["themes"][0]["colors"]["primary.background"], "#4b6bf5");
        assert_eq!(raw["themes"][1]["colors"]["background"], "#161920");
    }

    // theme.json and the tokens say the same.
    #[test]
    fn the_tokens_match_the_theme_file() {
        let raw: serde_json::Value = serde_json::from_str(include_str!("theme.json")).unwrap();
        for (i, values) in [super::LIGHT, super::DARK].into_iter().enumerate() {
            let colors = &raw["themes"][i]["colors"];
            for (slot, token) in [("background", 1), ("list.background", 1), ("muted.background", 2), ("border", 4), ("foreground", 6), ("muted.foreground", 8), ("primary.background", 9), ("list.active.background", 11)] {
                assert_eq!(colors[slot], format!("#{:06x}", values[token]), "{slot}");
            }
        }
    }
}
