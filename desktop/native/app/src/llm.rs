//! The LLM picker (web ProviderPicker.tsx): the provider, its model and the reasoning effort, each a dropdown, with
//! the compatibility rules of es_core::providers (a model change keeps the effort only when the new model supports
//! it). Unavailable providers are listed but cannot be chosen; their names are said under the picker. Shared by 설정 ›
//! 공부 and the chat's LLM choices.

use std::rc::Rc;

use es_api::ProviderInfo;
use es_core::providers::{ProviderChoice, effort_options, supported_effort};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub type OnChoice = Rc<dyn Fn(ProviderChoice, &mut Window, &mut App)>;

/// The picker for `choice` among `providers` (None while the server's health is not known).
pub fn provider_picker(id: &str, providers: Option<&[ProviderInfo]>, choice: Option<&ProviderChoice>, on_change: OnChoice, cx: &App) -> AnyElement {
    let m = &es_i18n::msg().llm;
    let theme = cx.theme();
    let Some(providers) = providers else {
        return div().text_sm().text_color(theme.muted_foreground).child(m.checking).into_any_element();
    };
    let current = choice.and_then(|c| providers.iter().find(|p| p.id == c.provider)).cloned();
    let provider_label = current.as_ref().map_or(m.none_available.to_string(), |p| p.label.clone());
    let provider_menu = {
        let (all, on_change, chosen) = (providers.to_vec(), on_change.clone(), choice.map(|c| c.provider.clone()));
        move |menu: gpui_kit::component::menu::PopupMenu, _: &mut Window, _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            all.iter().fold(menu, |menu, p| {
                let label = if p.available { p.label.clone() } else { format!("{}{}", p.label, m.unavailable_suffix) };
                let (on_change, pick) = (on_change.clone(), ProviderChoice { provider: p.id.clone(), model: p.default_model.clone(), effort: String::new() });
                menu.item(
                    PopupMenuItem::new(label)
                        .checked(chosen.as_deref() == Some(p.id.as_str()))
                        .disabled(!p.available)
                        .on_click(move |_, window, cx| on_change(pick.clone(), window, cx)),
                )
            })
        }
    };
    let mut row = h_flex().gap_1p5().flex_wrap().child(
        Button::new(SharedString::from(format!("{id}-provider")))
            .small()
            .outline()
            .label(provider_label)
            .dropdown_caret(true)
            .tooltip(m.choose)
            .disabled(providers.iter().all(|p| !p.available))
            .dropdown_menu(provider_menu),
    );
    if let (Some(info), Some(choice)) = (current.as_ref(), choice) {
        let model_label = info.models.iter().find(|x| x.id == choice.model).map_or_else(|| choice.model.clone(), |x| x.label.clone());
        let model_menu = {
            let (info, on_change, choice) = (info.clone(), on_change.clone(), choice.clone());
            move |menu: gpui_kit::component::menu::PopupMenu, _: &mut Window, _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
                info.models.iter().fold(menu, |menu, x| {
                    let pick = ProviderChoice { provider: info.id.clone(), model: x.id.clone(), effort: supported_effort(&info, &x.id, &choice.effort) };
                    let on_change = on_change.clone();
                    menu.item(PopupMenuItem::new(x.label.clone()).checked(x.id == choice.model).on_click(move |_, window, cx| on_change(pick.clone(), window, cx)))
                })
            }
        };
        row = row.child(
            Button::new(SharedString::from(format!("{id}-model")))
                .small()
                .outline()
                .label(model_label)
                .dropdown_caret(true)
                .tooltip(m.choose_model)
                .dropdown_menu(model_menu),
        );
        if info.efforts.as_ref().is_some_and(|e| !e.is_empty()) {
            let efforts: Vec<_> = effort_options(info, &choice.model).into_iter().cloned().collect();
            let effort_label = efforts.iter().find(|e| e.id == choice.effort).map_or(m.effort_default.to_string(), |e| (m.effort_option)(&e.label));
            let none = efforts.is_empty();
            let effort_menu = {
                let (on_change, choice) = (on_change.clone(), choice.clone());
                move |menu: gpui_kit::component::menu::PopupMenu, _: &mut Window, _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
                    let options = std::iter::once((String::new(), m.effort_default.to_string())).chain(efforts.iter().map(|e| (e.id.clone(), (m.effort_option)(&e.label))));
                    options.fold(menu, |menu, (id, label)| {
                        let pick = ProviderChoice { effort: id.clone(), ..choice.clone() };
                        let on_change = on_change.clone();
                        menu.item(PopupMenuItem::new(label).checked(id == choice.effort).on_click(move |_, window, cx| on_change(pick.clone(), window, cx)))
                    })
                }
            };
            row = row.child(
                Button::new(SharedString::from(format!("{id}-effort")))
                    .small()
                    .outline()
                    .label(effort_label)
                    .dropdown_caret(true)
                    .tooltip(if none { m.effort_not_supported } else { m.effort })
                    .disabled(none)
                    .dropdown_menu(effort_menu),
            );
        }
    }
    let unavailable: Vec<&ProviderInfo> = providers.iter().filter(|p| !p.available).collect();
    v_flex()
        .gap_1()
        .child(row)
        .when(!unavailable.is_empty(), |c| {
            let names = unavailable.iter().map(|p| p.label.as_str()).collect::<Vec<_>>().join(", ");
            let why = unavailable.iter().map(|p| format!("{}: {}", p.label, p.reason.as_deref().unwrap_or(m.unavailable))).collect::<Vec<_>>().join("\n");
            c.child(
                h_flex()
                    .id(SharedString::from(format!("{id}-unavailable")))
                    .gap_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(gpui_kit::component::Icon::new(IconName::Info).xsmall())
                    .child((m.unavailable_list)(&names))
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(why.clone()).build(window, cx)),
            )
        })
        .into_any_element()
}
