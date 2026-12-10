use super::super::{Setting, SettingsView, directed, paragraph, theme, tr};
use gpui_kit::{
  component::{Disableable, button::Button, switch::Switch},
  prelude::FluentBuilder,
  *,
};

fn layout_detail_range(label: &str) -> Option<std::ops::Range<usize>> {
  let trimmed =
    label.trim_end_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{2069}' | '\u{202c}'));
  if !trimmed.ends_with(')') {
    return None;
  }
  let mut depth = 0;
  for (start, ch) in trimmed.char_indices().rev() {
    match ch {
      ')' => depth += 1,
      '(' => {
        depth -= 1;
        if depth == 0 {
          return Some(start..trimmed.len());
        }
      }
      _ => {}
    }
  }
  None
}

fn layout_label(rtl: bool, name: &str, secondary: Hsla) -> StyledText {
  let label = directed(rtl, name);
  let highlights = layout_detail_range(&label).map(|range| {
    (
      range,
      HighlightStyle {
        color: Some(secondary),
        ..Default::default()
      },
    )
  });
  StyledText::new(label).with_highlights(highlights)
}

impl SettingsView {
  fn toggle_language(&mut self, id: &str, enabled: bool) {
    let cfg = self.cfg.borrow();
    let he = cfg.he();
    if self.preview {
      if let Some(layout) = self.layouts.iter_mut().find(|layout| layout.id == id) {
        layout.enabled = enabled;
      }
      return;
    }
    self.message = cfg
      .controls
      .set_language_enabled(id, enabled)
      .err()
      .map(|err| format!("{}: {err}", tr(he, "languages.toggle_error")));
    self.layouts = cfg.controls.languages();
  }

  pub(in super::super) fn languages_page(
    &self,
    panel: Div,
    he: bool,
    rtl: bool,
    p: &theme::Palette,
    cx: &mut Context<Self>,
  ) -> Div {
    let count = self.layouts.iter().filter(|layout| layout.enabled).count();
    let color = theme::color(p.secondary);
    let copy = |key| paragraph(rtl, tr(he, key));
    let show_toggles = self.layouts.len() > 2;
    panel
      .p_4()
      .gap_3()
      .child(copy("languages.help"))
      .child(copy("languages.windows_hint"))
      .text_color(color)
      .when(count < 2, |d| {
        d.child(
          div()
            .text_sm()
            .text_color(color)
            .child(copy("languages.missing")),
        )
      })
      .children(self.layouts.iter().map(|layout| {
        div()
          .flex()
          .gap_3()
          .items_center()
          .justify_between()
          .bg(theme::color(p.bar))
          .rounded_md()
          .px_3()
          .py_2()
          .when(rtl, |d| d.flex_row_reverse())
          .child(
            div()
              .flex_1()
              .min_w_0()
              .when(rtl, |d| d.text_right())
              .text_color(theme::color(p.text))
              .child(layout_label(rtl, &layout.name, color)),
          )
          .when(show_toggles, |d| {
            let key = layout.id.clone();
            d.child(
              Switch::new(SharedString::from(format!("layout-toggle-{key}")))
                .checked(layout.enabled)
                .disabled(layout.enabled && count <= 2)
                .accessibility_label(directed(rtl, &layout.name))
                .on_change(cx.listener(move |view, next: &bool, _, cx| {
                  view.toggle_language(&key, *next);
                  cx.notify();
                })),
            )
          })
      }))
      .when(show_toggles && count == 2, |d| {
        d.child(
          div()
            .text_sm()
            .text_color(color)
            .child(copy("languages.minimum")),
        )
      })
      .child(
        div()
          .flex()
          .gap_2()
          .when(rtl, |d| d.flex_row_reverse())
          .child(
            Button::new("windows-language-settings")
              .outline()
              .label(tr(he, "languages.windows_settings"))
              .disabled(self.preview)
              .on_click(|_, _, cx| cx.open_url("ms-settings:regionlanguage")),
          )
          .child(
            Button::new("refresh-layouts")
              .outline()
              .label(tr(he, "languages.refresh"))
              .on_click(cx.listener(|view, _, _, cx| {
                view.change(Setting::Refresh);
                cx.notify();
              })),
          ),
      )
  }
}
