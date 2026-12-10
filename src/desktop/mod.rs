mod config;
mod locales;
pub(super) mod theme;
mod tray_menu;
mod view;

use crate::platform::windows::{
  input::{Engine, SingleInstance},
  update,
};
use config::{Config, set_startup};
use gpui_kit::*;
use locales::tr;
use std::{cell::RefCell, rc::Rc};
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use tray_menu::Tray;
use view::open_settings;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

fn error(prefix: &str, error: impl std::fmt::Display) {
  let text: Vec<u16> = format!("{prefix}: {error}")
    .encode_utf16()
    .chain([0])
    .collect();
  let title: Vec<u16> = "Mistypo".encode_utf16().chain([0]).collect();
  unsafe {
    MessageBoxW(
      std::ptr::null_mut(),
      text.as_ptr(),
      title.as_ptr(),
      MB_ICONERROR | MB_OK,
    );
  }
}

enum Event {
  Open,
  UpdateAvailable(String),
  Exit,
  ShowTray(i32, i32),
  ThemeChanged,
  ToggleEnabled,
}

async fn smoke_minimize(window: AnyWindowHandle, cx: &mut AsyncApp) -> bool {
  use raw_window_handle::{HasWindowHandle, RawWindowHandle};
  use std::time::Duration;
  use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_MINIMIZE, SW_RESTORE};
  let state = |window: &mut Window| -> Option<bool> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
      return None;
    };
    Some(unsafe { IsIconic(handle.hwnd.get() as _) } != 0)
  };
  for (command, expected) in [(SW_MINIMIZE, true), (SW_RESTORE, false)] {
    if window
      .update(cx, |_, w, _| view::chrome::show_window(w, command))
      .is_err()
    {
      return false;
    }
    let mut matched = false;
    for _ in 0..30 {
      cx.background_executor()
        .timer(Duration::from_millis(20))
        .await;
      if window.update(cx, |_, w, _| state(w)).ok().flatten() == Some(expected) {
        matched = true;
        break;
      }
    }
    if !matched {
      return false;
    }
  }
  true
}

pub fn run() {
  let preview = std::env::args().any(|a| a == "--preview-settings");
  let smoke = std::env::args().any(|a| a == "--smoke-test");
  let dev = cfg!(debug_assertions) || std::env::args().any(|a| a == "--dev");
  let config = Rc::new(RefCell::new(Config::read()));
  let he = config.borrow().he();
  let _instance = if preview || smoke {
    None
  } else {
    match SingleInstance::acquire() {
      Ok(Some(instance)) => Some(instance),
      Ok(None) => return,
      Err(err) => {
        error(tr(he, "errors.start"), err);
        return;
      }
    }
  };
  let engine = if preview || smoke {
    None
  } else {
    match Engine::start(config.borrow().controls.clone()) {
      Ok(engine) => Some(engine),
      Err(err) => {
        error(tr(he, "errors.engine"), err);
        return;
      }
    }
  };
  if !preview && !smoke && !dev {
    if let Err(e) = set_startup(config.borrow().startup) {
      error(tr(he, "errors.save"), e);
    }
  }
  gpui_kit::application()
    .with_assets(gpui_kit::assets::Assets)
    .with_quit_mode(if preview || smoke {
      QuitMode::LastWindowClosed
    } else {
      QuitMode::Explicit
    })
    .run(move |cx| {
      gpui_kit::init(cx);
      view::set_layout_direction(config.borrow().locale().rtl(), cx);
      config.borrow().apply(None, cx);
      if preview || smoke {
        let task = open_settings(config.clone(), None, true, dev, cx);
        if smoke {
          cx.spawn(async move |cx| {
            let Ok((window, _view)) = task.await else {
              std::process::exit(2);
            };
            if !smoke_minimize(window, cx).await {
              std::process::exit(4);
            }
            let (events, _receiver) = async_channel::bounded(1);
            let tray_task = cx.update(|cx| tray_menu::open((32, 32), &config.borrow(), events, cx));
            let Ok((_tray_window, _tray_view)) = tray_task.await else {
              std::process::exit(3);
            };
            cx.update(|cx| cx.quit());
          })
          .detach();
        } else {
          task.detach_and_log_err(cx);
        }
        return;
      }
      let (events, rx) = async_channel::bounded(16);
      let tray = match Tray::new() {
        Ok(tray) => Rc::new(tray),
        Err(err) => {
          error(tr(he, "errors.tray"), err);
          cx.quit();
          return;
        }
      };
      tray.update(&config.borrow());
      tray_menu::watch_system_theme(events.clone());
      if config.borrow().open_settings_on_startup {
        let _ = events.try_send(Event::Open);
      }
      if !dev && config.borrow().check_updates_on_startup {
        let events = events.clone();
        cx.background_executor()
          .spawn(async move {
            if let Ok(Some(version)) = update::available_version() {
              let _ = events.send(Event::UpdateAvailable(version)).await;
            }
          })
          .detach();
      }
      let input_events = events.clone();
      TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        let action = match event {
          TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
          } => Event::Open,
          TrayIconEvent::Click {
            position,
            button: MouseButton::Right,
            button_state: MouseButtonState::Up,
            ..
          } => Event::ShowTray(position.x.round() as i32, position.y.round() as i32),
          _ => return,
        };
        let _ = input_events.try_send(action);
      }));
      cx.spawn(async move |cx| {
        let _engine = engine;
        let mut handle: Option<AnyWindowHandle> = None;
        let mut settings_view: Option<WeakEntity<view::SettingsView>> = None;
        let mut popup: Option<AnyWindowHandle> = None;
        while let Ok(event) = rx.recv().await {
          match event {
            Event::Exit => {
              cx.update(|cx| cx.quit());
              break;
            }
            Event::ToggleEnabled => {
              let cfg = config.borrow();
              cfg
                .controls
                .enabled
                .fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
              tray.update(&cfg);
              if let Some(settings) = handle {
                let _ = settings.update(cx, |_, window, _| window.refresh());
              }
            }
            Event::ThemeChanged => {
              let cfg = config.borrow();
              tray.update(&cfg);
              if let Some(menu) = popup.take() {
                let _ = menu.update(cx, |_, window, _| window.remove_window());
              }
              if let Some(settings) = handle {
                let _ = settings.update(cx, |_, window, cx| cfg.apply(Some(window), cx));
              }
            }
            Event::ShowTray(x, y) => {
              if let Some(menu) = popup.take() {
                if menu
                  .update(cx, |_, window, _| window.remove_window())
                  .is_ok()
                {
                  continue;
                }
              }
              let cfg = config.borrow();
              tray.update(&cfg);
              let task = cx.update(|cx| tray_menu::open((x, y), &cfg, events.clone(), cx));
              drop(cfg);
              if let Ok((window, _)) = task.await {
                popup = Some(window);
              }
            }
            event @ (Event::Open | Event::UpdateAvailable(_)) => {
              let available = match event {
                Event::UpdateAvailable(version) if config.borrow().check_updates_on_startup => {
                  Some(version)
                }
                Event::UpdateAvailable(_) => continue,
                _ => None,
              };
              if let Some(menu) = popup.take() {
                let _ = menu.update(cx, |_, window, _| window.remove_window());
              }
              let mut available = available;
              if let Some(existing) = handle {
                if let Some(view) = settings_view.as_ref().and_then(WeakEntity::upgrade) {
                  let activate = available.take().is_none_or(|version| {
                    existing
                      .update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| {
                          view.show_available_update(version, window, cx)
                        })
                      })
                      .unwrap_or(false)
                  });
                  if activate {
                    let _ = existing.update(cx, |_, window, _| window.activate_window());
                  }
                  continue;
                }
              }
              let task =
                cx.update(|cx| open_settings(config.clone(), Some(tray.clone()), false, dev, cx));
              match task.await {
                Ok((window, view)) => {
                  if let Some(version) = available {
                    let _ = window.update(cx, |_, window, cx| {
                      view.update(cx, |view, cx| {
                        view.show_available_update(version, window, cx)
                      })
                    });
                  }
                  handle = Some(window);
                  settings_view = Some(view.downgrade());
                }
                Err(err) => error(tr(config.borrow().he(), "errors.window"), err),
              }
            }
          }
        }
      })
      .detach();
    });
}
