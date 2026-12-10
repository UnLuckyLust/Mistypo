use super::super::{Setting, SettingsView, UpdateStatus, directed, paragraph, theme, tr};
use crate::platform::windows::update as updater;
use gpui_kit::{
  component::{
    Disableable,
    button::{Button, ButtonVariants},
    notification::NotificationType,
    switch::Switch,
  },
  prelude::FluentBuilder,
  *,
};

impl SettingsView {
  pub(in crate::desktop) fn notify_update(
    &mut self,
    variant: NotificationType,
    message: SharedString,
    _window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    self.update_alert = Some((variant, message));
    if !self.update_alert_hovered {
      self.start_update_alert_timer(cx);
    }
    cx.notify();
  }

  fn check_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.preview || self.dev || matches!(self.update, UpdateStatus::Checking) {
      return;
    }
    self.update = UpdateStatus::Checking;
    cx.notify();
    let task = cx
      .background_executor()
      .spawn(async move { updater::prepare() });
    cx.spawn_in(window, async move |view, cx| {
      let result = task.await;
      let _ = view.update_in(cx, |view, window, cx| {
        let (he, rtl) = {
          let cfg = view.cfg.borrow();
          (cfg.he(), cfg.locale().rtl())
        };
        let (status, variant, notice) = match result {
          Ok(Some(update)) => {
            let message = format!("{} {}", tr(he, "about.update_ready"), update.version());
            (
              UpdateStatus::Ready(update),
              NotificationType::Success,
              directed(rtl, &message),
            )
          }
          Ok(None) => (
            UpdateStatus::Current,
            NotificationType::Info,
            directed(rtl, tr(he, "about.update_current")),
          ),
          Err(err) => (
            UpdateStatus::Failed,
            NotificationType::Error,
            directed(rtl, &format!("{}: {err}", tr(he, "about.update_error"))),
          ),
        };
        view.update = status;
        view.notify_update(variant, notice, window, cx);
        cx.notify();
      });
    })
    .detach();
  }

  fn install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.preview || self.dev {
      return;
    }
    let UpdateStatus::Ready(update) = std::mem::replace(&mut self.update, UpdateStatus::Checking)
    else {
      return;
    };
    cx.notify();
    let task = cx
      .background_executor()
      .spawn(async move { update.launch() });
    let handle = window.window_handle();
    cx.spawn(async move |view, cx| match task.await {
      Ok(()) => cx.update(|cx| cx.quit()),
      Err(err) => {
        let _ = handle.update(cx, |_, window, cx| {
          let _ = view.update(cx, |view, cx| {
            let (he, rtl) = {
              let cfg = view.cfg.borrow();
              (cfg.he(), cfg.locale().rtl())
            };
            let message = format!("{}: {err}", tr(he, "about.update_error"));
            view.update = UpdateStatus::Failed;
            view.notify_update(NotificationType::Error, directed(rtl, &message), window, cx);
            cx.notify();
          });
        });
      }
    })
    .detach();
  }

  pub(in super::super) fn about_page(
    &self,
    panel: Div,
    he: bool,
    rtl: bool,
    p: &theme::Palette,
    cx: &mut Context<Self>,
  ) -> Div {
    let muted = theme::color(p.secondary);
    let copy = |key| paragraph(rtl, tr(he, key));
    let hint = |key| div().text_sm().text_color(muted).child(copy(key));
    let update_controls = match &self.update {
      UpdateStatus::Ready(_) => div()
        .flex()
        .gap_2()
        .when(rtl, |d| d.flex_row_reverse())
        .child(
          Button::new("install-update")
            .primary()
            .label(tr(he, "about.update_install"))
            .on_click(cx.listener(|view, _, window, cx| view.install_update(window, cx))),
        )
        .child(
          Button::new("cancel-update")
            .outline()
            .label(tr(he, "about.update_cancel"))
            .on_click(cx.listener(|view, _, _, cx| {
              view.update = UpdateStatus::Idle;
              cx.notify();
            })),
        ),
      _ => div().flex().child(
        Button::new("check-update")
          .outline()
          .label(tr(
            he,
            match self.update {
              UpdateStatus::Available => "about.update_download",
              UpdateStatus::Checking => "about.update_checking",
              _ => "about.update_check",
            },
          ))
          .disabled(self.dev || self.preview || matches!(self.update, UpdateStatus::Checking))
          .on_click(cx.listener(|view, _, window, cx| view.check_update(window, cx))),
      ),
    };
    let startup_label = tr(he, "about.update_on_startup");
    let startup_toggle = div()
      .flex()
      .items_center()
      .gap_2()
      .when(rtl, |d| d.flex_row_reverse())
      .child(paragraph(rtl, startup_label))
      .child(
        Switch::new("check-updates-on-startup")
          .checked(self.cfg.borrow().check_updates_on_startup)
          .accessibility_label(startup_label)
          .on_change(cx.listener(|view, _, _, cx| {
            view.change(Setting::CheckUpdatesOnStartup);
            cx.notify();
          })),
      );
    panel
      .p_4()
      .gap_3()
      .child(copy("about.summary"))
      .child(copy("about.usage"))
      .child(copy("about.tray"))
      .child(copy("about.privacy"))
      .child(hint("about.limits"))
      .child(
        div()
          .pt_3()
          .border_t_1()
          .border_color(theme::color(p.border))
          .flex()
          .flex_col()
          .gap_2()
          .child(
            div()
              .flex()
              .flex_col()
              .gap_3()
              .items_start()
              .when(rtl, |d| d.items_end())
              .child(update_controls)
              .child(startup_toggle),
          )
          .when(self.dev || self.preview, |d| {
            d.child(hint("about.update_unavailable"))
          }),
      )
  }
}
