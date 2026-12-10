#[path = "chrome.rs"]
pub(super) mod chrome;
#[path = "pages/mod.rs"]
mod pages;
#[path = "rtl.rs"]
mod rtl;
pub(super) use rtl::directed;
use rtl::paragraph;

use super::{
  config::{
    Appearance, CHECK_UPDATES_ON_STARTUP, CLOSE_TO_TRAY, Config, OPEN_SETTINGS_ON_STARTUP, STARTUP,
    SYSTEM_ACCENT, save, save_shortcuts, set_startup, unique,
  },
  locales::{Locale, tr},
  theme,
  tray_menu::{TaskbarIcon, Tray},
};
use crate::platform::windows::{input::LanguageLayout, update::Prepared};
use gpui_kit::{
  base::{LayoutDirection, Toast, ToastTransitionStatus},
  component::{
    ActiveTheme, Icon as UiIcon, IconName, Side,
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
    notification::NotificationType,
    scroll::ScrollableElement,
    switch::Switch,
  },
  prelude::FluentBuilder,
  *,
};
use mistypo::hotkey::{ALT, Action, Binding, CTRL, SHIFT, WIN, named_vk};
use std::{cell::RefCell, rc::Rc, sync::atomic::Ordering::Relaxed};

const MIN_WINDOW_WIDTH: f32 = 800.;
const MIN_WINDOW_HEIGHT: f32 = 600.;

enum UpdateStatus {
  Idle,
  Checking,
  Available,
  Current,
  Ready(Prepared),
  Failed,
}

fn action_id(action: Action) -> usize {
  match action {
    Action::Line => 0,
    Action::Mirror => 1,
  }
}
fn action_key(action: Action) -> &'static str {
  match action {
    Action::Line => "shortcuts.line",
    Action::Mirror => "shortcuts.mirror",
  }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
  General,
  Languages,
  Shortcuts,
  About,
}
impl Tab {
  fn key(self) -> &'static str {
    match self {
      Self::General => "nav.general",
      Self::Languages => "nav.languages",
      Self::Shortcuts => "nav.shortcuts",
      Self::About => "nav.about",
    }
  }
}
pub(super) struct SettingsView {
  taskbar_icon: TaskbarIcon,
  cfg: Rc<RefCell<Config>>,
  tray: Option<Rc<Tray>>,
  tab: Tab,
  layouts: Vec<LanguageLayout>,
  update: UpdateStatus,
  update_alert: Option<(NotificationType, SharedString)>,
  update_alert_hovered: bool,
  update_alert_timeout: Option<Task<()>>,
  message: Option<String>,
  preview: bool,
  dev: bool,
  capture: Option<Action>,
  capture_focus: FocusHandle,
  previous_mods: u32,
  modifier_tap: Option<u32>,
}
#[derive(Clone, Copy)]
enum Setting {
  Enabled,
  Switch,
  Startup,
  CloseToTray,
  OpenSettingsOnStartup,
  CheckUpdatesOnStartup,
  SystemAccent,
  Interface(&'static str),
  Appearance(Appearance),
  Refresh,
  Reset,
}
impl SettingsView {
  pub(super) fn show_available_update(
    &mut self,
    version: String,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> bool {
    if !matches!(self.update, UpdateStatus::Idle | UpdateStatus::Current) {
      return false;
    }
    self.stop_capture();
    self.tab = Tab::About;
    self.update = UpdateStatus::Available;
    let (he, rtl) = {
      let cfg = self.cfg.borrow();
      (cfg.he(), cfg.locale().rtl())
    };
    let message = format!("{} {version}", tr(he, "about.update_available"));
    self.notify_update(NotificationType::Info, directed(rtl, &message), window, cx);
    cx.notify();
    true
  }

  fn dismiss_update_alert(&mut self, cx: &mut Context<Self>) {
    self.update_alert = None;
    self.update_alert_hovered = false;
    self.update_alert_timeout = None;
    cx.notify();
  }

  pub(super) fn start_update_alert_timer(&mut self, cx: &mut Context<Self>) {
    let timer = cx
      .background_executor()
      .timer(std::time::Duration::from_secs(5));
    self.update_alert_timeout = Some(cx.spawn(async move |view, cx| {
      timer.await;
      let _ = view.update(cx, |view, cx| {
        view.update_alert = None;
        cx.notify();
      });
    }));
  }

  fn update_toast(
    &self,
    variant: NotificationType,
    message: SharedString,
    he: bool,
    rtl: bool,
    p: &theme::Palette,
    window: &Window,
    cx: &mut Context<Self>,
  ) -> Div {
    let theme = cx.theme();
    let (icon, color) = match variant {
      NotificationType::Info => (IconName::Info, theme.info),
      NotificationType::Success => (IconName::CircleCheck, theme.success),
      NotificationType::Warning => (IconName::TriangleAlert, theme.warning),
      NotificationType::Error => (IconName::CircleX, theme.danger),
    };
    let close = chrome::chrome_icon_button(
      "update-notice-close",
      UiIcon::empty().path("icons/window-close.svg"),
      tr(he, "window.close"),
      theme::color(p.text),
      theme::color(p.error),
      cx,
    )
    .w(px(28.))
    .h(px(28.))
    .on_click(cx.listener(|view, _, _, cx| {
      cx.stop_propagation();
      view.dismiss_update_alert(cx);
    }));
    div()
      .absolute()
      .top(px(chrome::TITLEBAR_HEIGHT) + window.rem_size())
      .left_0()
      .right_0()
      .px_4()
      .flex()
      .justify_center()
      .child(
        Toast::new("update-toast")
          .transition_status(ToastTransitionStatus::Present)
          .occlude()
          .flex()
          .items_center()
          .gap_2()
          .w_full()
          .max_w(px(382.))
          .border_1()
          .border_color(cx.theme().border)
          .bg(cx.theme().tokens.popover)
          .rounded(cx.theme().radius_lg)
          .shadow_lg()
          .px_4()
          .py_3p5()
          .text_sm()
          .when(rtl, |d| d.flex_row_reverse())
          .on_hover(cx.listener(|view, hovered, _, cx| {
            view.update_alert_hovered = *hovered;
            if *hovered {
              view.update_alert_timeout = None;
            } else if view.update_alert.is_some() {
              view.start_update_alert_timer(cx);
            }
            cx.notify();
          }))
          .child(
            div()
              .w(px(28.))
              .flex_shrink_0()
              .flex()
              .items_center()
              .justify_center()
              .child(UiIcon::new(icon).text_color(color)),
          )
          .child(div().flex_1().min_w_0().text_center().child(message))
          .child(
            div()
              .w(px(28.))
              .flex_shrink_0()
              .when(!self.update_alert_hovered, |d| d.invisible())
              .child(close),
          ),
      )
  }

  fn change(&mut self, what: Setting) {
    let mut cfg = self.cfg.borrow_mut();
    let he = cfg.he();
    let result = match what {
      Setting::Enabled => {
        cfg.controls.enabled.fetch_xor(true, Relaxed);
        Ok(())
      }
      Setting::Switch => {
        let next = !cfg.controls.switch.load(Relaxed);
        let result = if self.preview {
          Ok(())
        } else {
          save("SwitchLanguage", &u32::from(next))
        };
        result.map(|_| cfg.controls.switch.store(next, Relaxed))
      }
      Setting::Startup => {
        let next = !cfg.startup;
        // Never point HKCU Run at a temporary dev copy.
        let result = if self.preview || self.dev {
          Ok(())
        } else {
          set_startup(next).and_then(|_| save(STARTUP, &u32::from(next)))
        };
        result.map(|_| cfg.startup = next)
      }
      Setting::OpenSettingsOnStartup => {
        let next = !cfg.open_settings_on_startup;
        let result = if self.preview {
          Ok(())
        } else {
          save(OPEN_SETTINGS_ON_STARTUP, &u32::from(next))
        };
        result.map(|_| cfg.open_settings_on_startup = next)
      }
      Setting::CheckUpdatesOnStartup => {
        let next = !cfg.check_updates_on_startup;
        let result = if self.preview {
          Ok(())
        } else {
          save(CHECK_UPDATES_ON_STARTUP, &u32::from(next))
        };
        result.map(|_| cfg.check_updates_on_startup = next)
      }
      Setting::CloseToTray => {
        let next = !cfg.close_to_tray;
        let result = if self.preview {
          Ok(())
        } else {
          save(CLOSE_TO_TRAY, &u32::from(next))
        };
        result.map(|_| cfg.close_to_tray = next)
      }
      Setting::SystemAccent => {
        let next = !cfg.system_accent;
        let result = if self.preview {
          Ok(())
        } else {
          save(SYSTEM_ACCENT, &u32::from(next))
        };
        result.map(|_| cfg.system_accent = next)
      }
      Setting::Interface(next) => {
        let next = next.to_string();
        let result = if self.preview {
          Ok(())
        } else {
          save("Language", &next)
        };
        result.map(|_| cfg.language = next)
      }
      Setting::Appearance(next) => {
        let result = if self.preview {
          Ok(())
        } else {
          save("Appearance", &next.key())
        };
        result.map(|_| cfg.appearance = next)
      }
      Setting::Refresh => {
        self.layouts = cfg.controls.languages();
        Ok(())
      }
      Setting::Reset => {
        let bindings = Action::ALL.map(Action::default_binding);
        let result = if self.preview {
          Ok(())
        } else {
          save_shortcuts(bindings)
        };
        result.map(|_| {
          for action in Action::ALL {
            cfg
              .controls
              .set_binding(action, bindings[action_id(action)]);
          }
        })
      }
    };
    self.message = result
      .err()
      .map(|err| format!("{}: {err}", tr(he, "errors.save")));
    if let Some(tray) = &self.tray {
      tray.update(&cfg);
    }
  }

  fn stop_capture(&mut self) {
    self.capture = None;
    self.previous_mods = 0;
    self.modifier_tap = None;
    let cfg = self.cfg.borrow();
    cfg.controls.set_capture_sink(None);
    cfg.controls.set_capturing(false);
  }

  fn begin_capture(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
    self.stop_capture();
    self.capture = Some(action);
    self.message = None;
    self.capture_focus.focus(window, cx);
    if !self.preview {
      let (tx, rx) = async_channel::bounded(1);
      let controls = self.cfg.borrow().controls.clone();
      controls.set_capturing(true);
      controls.set_capture_sink(Some(tx));
      cx.spawn(async move |view, cx| {
        if let Ok(binding) = rx.recv().await {
          let _ = view.update(cx, |view, cx| {
            if view.capture == Some(action) {
              view.finish_capture(binding);
              cx.notify();
            }
          });
        }
      })
      .detach();
    }
    cx.notify();
  }

  fn finish_capture(&mut self, binding: Binding) {
    let Some(action) = self.capture else { return };
    self.stop_capture();
    let cfg = self.cfg.borrow();
    let he = cfg.he();
    let mut all = Action::ALL.map(|a| cfg.controls.binding(a));
    all[action_id(action)] = binding;
    if !unique(all) {
      self.message = Some(tr(he, "shortcuts.duplicate").into());
      return;
    }
    let result = if self.preview {
      Ok(())
    } else {
      save_shortcuts(all)
    };
    if let Err(err) = result {
      self.message = Some(format!("{}: {err}", tr(he, "errors.save")));
      return;
    }
    cfg.controls.set_binding(action, binding);
    if let Some(tray) = &self.tray {
      tray.update(&cfg);
    }
  }

  fn setting_switch(
    &self,
    id: &'static str,
    label: &'static str,
    checked: bool,
    action: Setting,
    rtl: bool,
    cx: &mut Context<Self>,
  ) -> Div {
    let switch = Switch::new(id)
      .checked(checked)
      .accessibility_label(label)
      .on_change(cx.listener(move |view, _, window, cx| {
        view.change(action);
        view.cfg.borrow().apply(Some(window), cx);
        cx.notify();
      }));
    row(rtl, label, switch)
  }

  fn setting_menu(
    &self,
    id: &'static str,
    label: &'static str,
    current: &'static str,
    choices: Vec<(&'static str, Setting, bool)>,
    rtl: bool,
    cx: &mut Context<Self>,
  ) -> Div {
    let view = cx.weak_entity();
    let dropdown = Button::new(id)
      .outline()
      .w(px(156.))
      .accessibility_label(current)
      .child(
        div()
          .flex()
          .w_full()
          .gap_2()
          .justify_between()
          .items_center()
          .when(rtl, |d| d.flex_row_reverse())
          .child(
            div()
              .min_w_0()
              .text_ellipsis()
              .child(directed(rtl, current)),
          )
          .child(
            UiIcon::empty()
              .path("icons/chevron-down.svg")
              .w(px(16.))
              .h(px(16.)),
          ),
      )
      // The kit mirrors logical popover anchors for RTL.
      .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
        choices.iter().fold(
          menu.check_side(Side::Right).min_w(px(156.)),
          |menu, &(label, action, checked)| {
            let view = view.clone();
            menu.item(
              PopupMenuItem::element(move |_, _| {
                div()
                  .flex_1()
                  .min_w_0()
                  .whitespace_nowrap()
                  .text_ellipsis()
                  .when(rtl, |d| d.text_right())
                  .child(directed(rtl, label))
              })
              .accessibility_label(label)
              .checked(checked)
              .on_click(move |_, window, cx| {
                let _ = view.update(cx, |view, cx| {
                  view.change(action);
                  let cfg = view.cfg.borrow();
                  cfg.apply(Some(window), cx);
                  set_layout_direction(cfg.locale().rtl(), cx);
                  cx.notify();
                });
              }),
            )
          },
        )
      });
    row(rtl, label, dropdown)
  }
}

fn row(rtl: bool, label: &'static str, control: impl IntoElement) -> Div {
  div()
    .flex()
    .items_center()
    .justify_between()
    .gap_4()
    .min_h(px(51.))
    .px_4()
    .py_2()
    .when(rtl, |d| d.flex_row_reverse())
    .child(
      div()
        .flex_1()
        .min_w_0()
        .when(rtl, |d| d.text_right())
        .child(paragraph(rtl, label)),
    )
    .child(div().flex_shrink_0().child(control))
}

fn modifiers(m: &Modifiers) -> u32 {
  (if m.control { CTRL } else { 0 })
    | (if m.alt { ALT } else { 0 })
    | (if m.shift { SHIFT } else { 0 })
    | (if m.platform { WIN } else { 0 })
}

fn modifier_vk(mask: u32) -> Option<u32> {
  match mask {
    CTRL => Some(0x11),
    ALT => Some(0x12),
    SHIFT => Some(0x10),
    WIN => Some(0x5b),
    _ => None,
  }
}

impl Render for SettingsView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let (he, rtl, enabled, accent, glyph, dark) = {
      let cfg = self.cfg.borrow();
      (
        cfg.he(),
        cfg.locale().rtl(),
        cfg.controls.enabled.load(Relaxed),
        cfg.system_accent,
        cfg.locale().glyph(),
        cfg.appearance.dark(window.appearance()),
      )
    };
    self
      .taskbar_icon
      .refresh_for_locale(enabled, dark, accent, glyph, window);
    let p = theme::palette(dark);
    let border = theme::color(p.border);
    let danger = theme::color(p.error);
    let titlebar = self.titlebar(window, cx, he, p);
    let navigation = self.navigation(he, rtl, p, cx);
    let panel = div()
      .flex()
      .flex_col()
      .gap_1()
      .bg(theme::color(p.card))
      .border_1()
      .border_color(border)
      .rounded_lg()
      .when(rtl, |d| d.text_right());
    let panel = match self.tab {
      Tab::General => self.general_page(panel, he, rtl, p, cx),
      Tab::Languages => self.languages_page(panel, he, rtl, p, cx),
      Tab::Shortcuts => self.shortcuts_page(panel, he, rtl, p, cx),
      Tab::About => self.about_page(panel, he, rtl, p, cx),
    };
    let body = div()
      .id("settings-body")
      .track_focus(&self.capture_focus)
      .on_key_down(cx.listener(|view, e: &KeyDownEvent, _, cx| {
        if view.preview && view.capture.is_some() {
          cx.stop_propagation();
          view.modifier_tap = None;
          if let Some(binding) = named_vk(&e.keystroke.key)
            .and_then(|vk| Binding::new(vk, modifiers(&e.keystroke.modifiers)))
          {
            view.finish_capture(binding);
          } else {
            view.message = Some(tr(view.cfg.borrow().he(), "shortcuts.unmapped").into());
          }
          cx.notify();
        }
      }))
      .on_modifiers_changed(cx.listener(|view, e: &ModifiersChangedEvent, _, cx| {
        if view.preview && view.capture.is_some() {
          let next = modifiers(&e.modifiers);
          if view.previous_mods == 0 {
            view.modifier_tap = modifier_vk(next);
          } else if next == 0 {
            if let Some(binding) = view.modifier_tap.take().and_then(|vk| Binding::new(vk, 0)) {
              view.finish_capture(binding);
              cx.notify();
            }
          } else if next != view.previous_mods {
            view.modifier_tap = None;
          }
          view.previous_mods = next;
        }
      }))
      .flex_1()
      .min_w_0()
      .min_h_0()
      .overflow_y_scrollbar()
      .flex()
      .flex_col()
      .gap_3()
      .p_4()
      .child(panel)
      .when_some(self.message.clone(), |d, msg| {
        d.child(
          div()
            .rounded_md()
            .px_3()
            .py_2()
            .bg(theme::color(p.dialog))
            .text_color(danger)
            .when(rtl, |d| d.text_right())
            .child(paragraph(rtl, &msg)),
        )
      });

    div()
      .relative()
      .size_full()
      .flex()
      .flex_col()
      .bg(theme::color(p.background))
      .text_color(theme::color(p.text))
      .child(titlebar)
      .child(
        div()
          .flex()
          .flex_1()
          .min_h_0()
          .when(rtl, |d| d.flex_row_reverse())
          .child(navigation)
          .child(body),
      )
      .child(self.footer(he, p))
      .when_some(self.update_alert.clone(), |root, (variant, message)| {
        root.child(self.update_toast(variant, message, he, rtl, p, window, cx))
      })
  }
}

pub(super) fn set_layout_direction(rtl: bool, cx: &mut App) {
  (if rtl {
    LayoutDirection::Rtl
  } else {
    LayoutDirection::Ltr
  })
  .set_global(cx);
}

pub(super) fn open_settings(
  config: Rc<RefCell<Config>>,
  tray: Option<Rc<Tray>>,
  preview: bool,
  dev: bool,
  cx: &mut App,
) -> Task<Result<(AnyWindowHandle, Entity<SettingsView>)>> {
  let bounds = Bounds::centered(None, size(px(720.), px(515.)), cx);
  gpui_kit::open_window(
    WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(bounds)),
      window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
      is_minimizable: true,
      titlebar: Some(TitlebarOptions {
        title: Some("Mistypo".into()),
        appears_transparent: true,
        ..Default::default()
      }),
      ..Default::default()
    },
    cx,
    move |window, cx| {
      config.borrow().apply(Some(window), cx);
      let close_config = config.clone();
      window.on_window_should_close(cx, move |_, cx| {
        if close_config.borrow().should_quit_on_close(preview) {
          cx.quit();
          false
        } else {
          true
        }
      });
      set_layout_direction(config.borrow().locale().rtl(), cx);
      cx.new(|cx| {
        cx.observe_window_activation(window, |view: &mut SettingsView, window, cx| {
          if !window.is_window_active() && view.capture.is_some() {
            view.stop_capture();
            cx.notify();
          }
        })
        .detach();
        cx.observe_window_appearance(window, |view: &mut SettingsView, window, cx| {
          view.cfg.borrow().apply(Some(window), cx);
          cx.notify();
        })
        .detach();
        cx.on_release(|view: &mut SettingsView, _| view.stop_capture())
          .detach();
        let layouts = config.borrow().controls.languages();
        SettingsView {
          taskbar_icon: TaskbarIcon::default(),
          cfg: config,
          tray,
          tab: Tab::General,
          layouts,
          update: UpdateStatus::Idle,
          update_alert: None,
          update_alert_hovered: false,
          update_alert_timeout: None,
          message: None,
          preview,
          dev,
          capture: None,
          capture_focus: cx.focus_handle(),
          previous_mods: 0,
          modifier_tap: None,
        }
      })
    },
  )
}
