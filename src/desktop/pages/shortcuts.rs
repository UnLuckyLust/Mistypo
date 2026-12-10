use super::super::{Setting, SettingsView, action_id, action_key, paragraph, row, theme, tr};
use gpui_kit::{component::button::Button, prelude::FluentBuilder, *};
use mistypo::hotkey::Action;

impl SettingsView {
  pub(in super::super) fn shortcuts_page(
    &self,
    panel: Div,
    he: bool,
    rtl: bool,
    p: &theme::Palette,
    cx: &mut Context<Self>,
  ) -> Div {
    let bindings = Action::ALL.map(|a| self.cfg.borrow().controls.binding(a));
    let bare_typing = bindings.iter().any(|binding| binding.is_bare_typing_key());
    let border = theme::color(p.border);
    let hint = |key| {
      div()
        .text_sm()
        .text_color(theme::color(p.secondary))
        .child(paragraph(rtl, tr(he, key)))
    };
    panel
      .children(Action::ALL.into_iter().map(|action| {
        let label = if self.capture == Some(action) {
          tr(he, "shortcuts.capture").into()
        } else {
          bindings[action_id(action)].label()
        };
        div()
          .when(action != Action::Line, |d| {
            d.border_t_1().border_color(border)
          })
          .child(row(
            rtl,
            tr(he, action_key(action)),
            Button::new(("shortcut", action_id(action) as u64))
              .outline()
              .min_w(px(110.))
              .label(label)
              .on_click(cx.listener(move |view, _, window, cx| {
                view.begin_capture(action, window, cx);
              })),
          ))
      }))
      .child(
        div()
          .flex()
          .flex_col()
          .gap_2()
          .p_4()
          .border_t_1()
          .border_color(border)
          .when(bare_typing, |d| {
            d.child(
              div()
                .text_sm()
                .text_color(theme::color(p.warning))
                .child(paragraph(rtl, tr(he, "shortcuts.bare_key_warning"))),
            )
          })
          .child(hint("shortcuts.help"))
          .child(hint("shortcuts.scope"))
          .child(hint("shortcuts.reserved"))
          .child(
            div()
              .flex()
              .gap_2()
              .when(rtl, |d| d.flex_row_reverse())
              .child(
                Button::new("shortcuts-reset")
                  .outline()
                  .label(tr(he, "shortcuts.reset"))
                  .on_click(cx.listener(|view, _, _, cx| {
                    view.stop_capture();
                    view.change(Setting::Reset);
                    cx.notify();
                  })),
              )
              .when(self.capture.is_some(), |d| {
                d.child(
                  Button::new("capture-cancel")
                    .outline()
                    .label(tr(he, "shortcuts.cancel_capture"))
                    .on_click(cx.listener(|view, _, _, cx| {
                      view.stop_capture();
                      cx.notify();
                    })),
                )
              }),
          ),
      )
  }
}
