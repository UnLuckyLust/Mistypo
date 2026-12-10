use super::{SettingsView, Tab, directed, theme, tr};

pub(super) const TITLEBAR_HEIGHT: f32 = 43.;
use gpui_kit::{
  base::StyledExt,
  component::{
    Icon, Theme,
    button::{Button, ButtonCustomVariant, ButtonVariants},
  },
  prelude::FluentBuilder,
  *,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::UI::WindowsAndMessaging::{
  SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, ShowWindowAsync,
};

pub(in crate::desktop) fn show_window(window: &Window, cmd: i32) {
  let Ok(handle) = HasWindowHandle::window_handle(window) else {
    return;
  };
  let RawWindowHandle::Win32(handle) = handle.as_raw() else {
    return;
  };
  unsafe {
    ShowWindowAsync(handle.hwnd.get() as _, cmd);
  }
}

pub(super) fn chrome_icon_button(
  id: impl Into<ElementId>,
  icon: Icon,
  label: &'static str,
  normal: Hsla,
  hover: Hsla,
  cx: &App,
) -> Button {
  let transparent = Theme::global(cx).transparent;
  let variant = ButtonCustomVariant::new(cx)
    .foreground(normal)
    .hover(transparent)
    .hover_foreground(hover)
    .active(transparent);
  Button::new(id)
    .custom(variant)
    .w(px(40.))
    .h(px(32.))
    .icon(icon)
    .tooltip(label)
}

impl SettingsView {
  pub(super) fn titlebar(&self, window: &Window, cx: &App, he: bool, p: &theme::Palette) -> Div {
    let active_theme = Theme::global(cx);
    let maximized = window.is_maximized();
    let rtl = self.cfg.borrow().locale().rtl();
    let close_config = self.cfg.clone();
    let preview = self.preview;
    let button = |id: &'static str, asset: &'static str, label, close| {
      chrome_icon_button(
        id,
        Icon::empty().path(asset),
        tr(he, label),
        theme::color(p.text),
        if close {
          theme::color(p.error)
        } else {
          active_theme.primary
        },
        cx,
      )
    };
    let drag = div()
      .relative()
      .h_full()
      .flex_1()
      .flex()
      .gap_2()
      .items_center()
      .px_4()
      .window_control_area(WindowControlArea::Drag)
      .child(div().text_sm().font_semibold().child(tr(he, "app.title")))
      .child(
        div()
          .text_sm()
          .text_color(theme::color(p.secondary))
          .child(directed(rtl, tr(he, "app.caption"))),
      );
    let buttons = div()
      .flex()
      .gap_1()
      .px_1()
      .child(
        button(
          "window-minimize",
          "icons/window-minimize.svg",
          "window.minimize",
          false,
        )
        .window_control_area(WindowControlArea::Min)
        .on_click(|_, w, cx| {
          cx.stop_propagation();
          show_window(w, SW_MINIMIZE);
        }),
      )
      .child(
        button(
          "window-zoom",
          if maximized {
            "icons/window-restore.svg"
          } else {
            "icons/window-maximize.svg"
          },
          if maximized {
            "window.restore"
          } else {
            "window.maximize"
          },
          false,
        )
        .window_control_area(WindowControlArea::Max)
        .on_click(|_, w, cx| {
          cx.stop_propagation();
          show_window(
            w,
            if w.is_maximized() {
              SW_RESTORE
            } else {
              SW_MAXIMIZE
            },
          );
        }),
      )
      .child(
        button(
          "window-close",
          "icons/window-close.svg",
          "window.close",
          true,
        )
        .window_control_area(WindowControlArea::Close)
        .on_click(move |_, w, cx| {
          if close_config.borrow().should_quit_on_close(preview) {
            cx.quit();
          } else {
            w.remove_window();
          }
        }),
      );
    // Follow Windows caption-button positions regardless of the interface language.
    div()
      .flex()
      .h(px(TITLEBAR_HEIGHT))
      .flex_shrink_0()
      .items_center()
      .bg(theme::color(p.bar))
      .border_b_1()
      .border_color(theme::color(p.border))
      .child(drag)
      .child(buttons)
  }

  pub(super) fn navigation(
    &self,
    he: bool,
    rtl: bool,
    p: &theme::Palette,
    cx: &mut Context<Self>,
  ) -> Div {
    let theme = Theme::global(cx);
    let accent = theme.primary;
    let transparent = theme.transparent;
    div()
      .w(px(146.))
      .flex_shrink_0()
      .flex()
      .flex_col()
      .gap_1()
      .p_3()
      .bg(theme::color(p.card))
      .border_color(theme::color(p.border))
      .when(rtl, |d| d.border_l_1())
      .when(!rtl, |d| d.border_r_1())
      .children(
        [Tab::General, Tab::Languages, Tab::Shortcuts, Tab::About]
          .into_iter()
          .map(|tab| {
            let selected = self.tab == tab;
            let variant = ButtonCustomVariant::new(cx)
              .color(if selected { accent } else { transparent })
              .foreground(theme::color(p.text))
              .hover_foreground(accent)
              .hover(theme::color(p.hover))
              .active(theme::color(p.bar));
            Button::new(("tab", tab as u64))
              .custom(variant)
              .w_full()
              .label(tr(he, tab.key()))
              .on_click(cx.listener(move |view, _, _, cx| {
                view.stop_capture();
                view.tab = tab;
                view.message = None;
                if tab == Tab::Languages {
                  view.layouts = view.cfg.borrow().controls.languages();
                }
                cx.notify();
              }))
          }),
      )
  }

  pub(super) fn footer(&self, he: bool, p: &theme::Palette) -> Div {
    div()
      .flex()
      .h(px(41.))
      .flex_shrink_0()
      .items_center()
      .justify_between()
      .border_t_1()
      .border_color(theme::color(p.border))
      .bg(theme::color(p.bar))
      .px_4()
      .child(
        div()
          .text_sm()
          .text_color(theme::color(p.secondary))
          .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
      )
      .child(
        Button::new("github")
          .ghost()
          .icon(Icon::empty().path("icons/github.svg"))
          .tooltip(tr(he, "footer.github"))
          .on_click(|_, _, cx| cx.open_url(crate::project::GITHUB_URL)),
      )
  }
}
