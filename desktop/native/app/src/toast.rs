//! The web's toasts (web/src/lib/toast.ts, Toaster.tsx and styles.css .toaster / .toast): short messages in a column
//! under the top bar's right end, the newest last, at most five. A message the same as one shown replaces it; a click
//! closes one; an error stays 8 s, the others 4 s. The app's one window draws them (`layer`) over what it shows.

use std::time::Duration;

use gpui_kit::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, tooltip::Tooltip, v_flex};

use crate::palette::tokens;

/// The kind of a message: its icon and border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Info,
    Success,
    Error,
}

struct Toast {
    id: u64,
    kind: Kind,
    message: SharedString,
}

#[derive(Default)]
struct Toasts {
    shown: Vec<Toast>,
    next: u64,
}

impl Global for Toasts {}

const MAX_SHOWN: usize = 5;

pub fn info(message: impl Into<SharedString>, cx: &mut App) {
    push(Kind::Info, message.into(), cx);
}

pub fn success(message: impl Into<SharedString>, cx: &mut App) {
    push(Kind::Success, message.into(), cx);
}

pub fn error(message: impl Into<SharedString>, cx: &mut App) {
    push(Kind::Error, message.into(), cx);
}

pub fn push(kind: Kind, message: impl Into<SharedString>, cx: &mut App) {
    let ms = if kind == Kind::Error { 8000 } else { 4000 };
    push_for(kind, message, ms, cx);
}

/// A message shown for `ms` milliseconds.
pub fn push_for(kind: Kind, message: impl Into<SharedString>, ms: u64, cx: &mut App) {
    let message: SharedString = message.into();
    let id = cx.update_default_global(|toasts: &mut Toasts, _| {
        toasts.next += 1;
        let id = toasts.next;
        toasts.shown.retain(|t| t.message != message);
        toasts.shown.push(Toast { id, kind, message });
        let over = toasts.shown.len().saturating_sub(MAX_SHOWN);
        toasts.shown.drain(..over);
        id
    });
    cx.refresh_windows();
    let shown_for = Duration::from_millis(ms);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(shown_for).await;
        cx.update(|cx| dismiss(id, cx));
    })
    .detach();
}

fn dismiss(id: u64, cx: &mut App) {
    let gone = cx.update_default_global(|toasts: &mut Toasts, _| {
        let before = toasts.shown.len();
        toasts.shown.retain(|t| t.id != id);
        toasts.shown.len() != before
    });
    if gone {
        cx.refresh_windows();
    }
}

/// The messages shown now (the UI test counts them).
pub fn shown(cx: &App) -> Vec<(Kind, SharedString)> {
    cx.try_global::<Toasts>().map(|t| t.shown.iter().map(|t| (t.kind, t.message.clone())).collect()).unwrap_or_default()
}

/// The messages over the window: 56 px from the top (under the top bar) and 16 px from the right, at most 420 px wide;
/// over a dialog too (one of the settings' copies its text). The caller is `relative`.
pub fn layer(cx: &App) -> Option<AnyElement> {
    let toasts = cx.try_global::<Toasts>().filter(|t| !t.shown.is_empty())?;
    let t = tokens(cx);
    let close = es_i18n::msg().common.close;
    Some(
        deferred(
            v_flex()
                .absolute()
                .top(px(56.))
                .right(px(16.))
                .max_w(px(420.))
                .gap(px(8.))
                .children(toasts.shown.iter().map(|toast| {
                    let id = toast.id;
                    let (icon, color, border) = match toast.kind {
                        Kind::Info => (IconName::Info, t.accent, t.border),
                        Kind::Success => (IconName::CircleCheck, t.ok, t.ok),
                        Kind::Error => (IconName::TriangleAlert, t.danger, t.danger),
                    };
                    h_flex()
                        .id(("toast", id))
                        .occlude()
                        .items_start()
                        .gap(px(8.))
                        .px(px(14.))
                        .py(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(border)
                        .bg(t.surface)
                        .shadow_lg()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(t.text)
                        .cursor_pointer()
                        .child(Icon::new(icon).size(px(15.)).flex_none().mt(px(2.)).text_color(color))
                        .child(div().min_w_0().child(toast.message.clone()))
                        .tooltip(move |window, cx| Tooltip::new(close).build(window, cx))
                        .on_click(move |_, _, cx| dismiss(id, cx))
                })),
        )
        .with_priority(100)
        .into_any_element(),
    )
}
