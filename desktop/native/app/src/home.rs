//! The app on a server. For now the top bar (where the app is connected, "연결 대상 바꾸기…") and the lectures of the
//! library: the library tree, the viewer and the rest come next (P3–P6).

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::{Docs, EasyStudy};
use crate::{ChangeConnection, VERSION};

impl EasyStudy {
    pub fn render_home(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = es_i18n::msg();
        let theme = cx.theme().clone();
        let Some(conn) = &self.connection else { return div() };
        let place = match &conn.remote {
            Some(origin) => (m.main.connected_remote)(origin.trim_end_matches('/')),
            None => m.main.connected_local.to_string(),
        };
        let server_version = conn.health.version.clone().unwrap_or_default();
        let body = match &conn.docs {
            Docs::Loading => div().text_color(theme.muted_foreground).child(m.main.loading).into_any_element(),
            Docs::Failed(e) => div().text_color(theme.danger).child((m.main.load_failed)(e)).into_any_element(),
            Docs::Loaded(docs) if docs.is_empty() => div().text_color(theme.muted_foreground).child(m.main.no_lectures).into_any_element(),
            Docs::Loaded(docs) => v_flex()
                .child(div().pb_2().text_sm().text_color(theme.muted_foreground).child((m.main.lectures)(docs.len())))
                .children(docs.iter().map(|doc| {
                    h_flex()
                        .py_2()
                        .gap_3()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(div().flex_1().child(doc.title.clone()))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(format!("{} p", doc.page_count)))
                }))
                .into_any_element(),
        };
        div().size_full().flex().flex_col().child(
            h_flex()
                .px_4()
                .py_2()
                .gap_3()
                .border_b_1()
                .border_color(theme.border)
                .child(div().font_weight(FontWeight::BOLD).child("easy-study"))
                .child(div().text_sm().text_color(theme.muted_foreground).child(place))
                .child(div().flex_1())
                .when(!server_version.is_empty(), |bar| bar.child(div().text_xs().text_color(theme.muted_foreground).child(format!("server {server_version} · app {VERSION}"))))
                .child(Button::new("change-connection").small().outline().label(m.main.change_connection).on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(ChangeConnection), cx);
                })),
        )
        .child(div().id("home").flex_1().overflow_y_scroll().child(v_flex().w_full().max_w(px(860.)).mx_auto().p_6().child(body)))
    }
}
