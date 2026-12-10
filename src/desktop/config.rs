use super::{locales::Locale, theme};
use crate::platform::windows::input::Controls;
use gpui_kit::{App, Window, WindowAppearance};
use mistypo::hotkey::{Action, Binding};
use std::{io, sync::Arc};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

pub(super) const CHECK_UPDATES_ON_STARTUP: &str = "CheckUpdatesOnStartup";
pub(super) const OPEN_SETTINGS_ON_STARTUP: &str = "OpenSettingsOnStartup";
pub(super) const CLOSE_TO_TRAY: &str = "CloseToTray";
pub(super) const SYSTEM_ACCENT: &str = "SystemAccent";
const SETTINGS: &str = r"Software\Mistypo";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub(super) const STARTUP: &str = "StartWithWindows";

pub(super) fn hive() -> RegKey {
  RegKey::predef(HKEY_CURRENT_USER)
}
pub(super) fn save<T: winreg::types::ToRegValue>(name: &str, value: &T) -> io::Result<()> {
  hive().create_subkey(SETTINGS)?.0.set_value(name, value)
}
pub(super) fn set_startup(on: bool) -> io::Result<()> {
  let (key, _) = hive().create_subkey(RUN)?;
  if on {
    let target = format!("\"{}\"", std::env::current_exe()?.display());
    if key.get_value::<String, _>("Mistypo").ok().as_ref() == Some(&target) {
      Ok(())
    } else {
      key.set_value("Mistypo", &target)
    }
  } else {
    match key.delete_value("Mistypo") {
      Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
      other => other,
    }
  }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Appearance {
  #[default]
  System,
  Dark,
  Light,
}
impl Appearance {
  pub(super) const ALL: [Self; 3] = [Self::System, Self::Dark, Self::Light];
  pub(super) fn key(self) -> &'static str {
    match self {
      Self::System => "system",
      Self::Dark => "dark",
      Self::Light => "light",
    }
  }
  pub(super) fn from_value(value: &str) -> Self {
    match value {
      "dark" => Self::Dark,
      "light" => Self::Light,
      _ => Self::System,
    }
  }
  pub(super) fn dark(self, system: WindowAppearance) -> bool {
    match self {
      Self::System => matches!(
        system,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
      ),
      Self::Dark => true,
      Self::Light => false,
    }
  }

  pub(super) fn label_key(self) -> &'static str {
    match self {
      Self::System => "common.system",
      Self::Dark => "appearance.dark",
      Self::Light => "appearance.light",
    }
  }
}

pub(super) struct Config {
  pub(super) controls: Arc<Controls>,
  pub(super) language: String,
  pub(super) startup: bool,
  pub(super) close_to_tray: bool,
  pub(super) open_settings_on_startup: bool,
  pub(super) check_updates_on_startup: bool,
  pub(super) system_accent: bool,
  pub(super) appearance: Appearance,
}
impl Config {
  pub(super) fn read() -> Self {
    let key = hive().open_subkey(SETTINGS).ok();
    let number = |name: &str| key.as_ref().and_then(|k| k.get_value::<u32, _>(name).ok());
    let string = |name: &str| {
      key
        .as_ref()
        .and_then(|k| k.get_value::<String, _>(name).ok())
    };
    let bindings = string("ShortcutsV4")
      .as_deref()
      .and_then(|s| parse_shortcuts(s, false))
      .or_else(|| {
        ["ShortcutsV3", "ShortcutsV2"]
          .into_iter()
          .find_map(|name| parse_shortcuts(&string(name)?, true))
      })
      .unwrap_or_else(|| {
        let stored = |current: &str, legacy: &str, action: Action| {
          number(current)
            .and_then(Binding::from_value)
            .or_else(|| number(legacy).and_then(|vk| Binding::new(vk, 0)))
            .unwrap_or_else(|| action.default_binding())
        };
        migrate_shortcuts([
          stored("ShortcutLine", "KeyLanguage", Action::Line),
          stored("ShortcutMirror", "KeyMirror", Action::Mirror),
        ])
      });
    Self {
      controls: Arc::new(Controls::new(
        setting_bool(number("SwitchLanguage"), false),
        bindings,
      )),
      language: string("Language").unwrap_or_else(|| "auto".into()),
      startup: setting_bool(number(STARTUP), true),
      close_to_tray: setting_bool(number(CLOSE_TO_TRAY), true),
      open_settings_on_startup: setting_bool(number(OPEN_SETTINGS_ON_STARTUP), false),
      check_updates_on_startup: setting_bool(number(CHECK_UPDATES_ON_STARTUP), true),
      system_accent: setting_bool(number(SYSTEM_ACCENT), true),
      appearance: string("Appearance")
        .as_deref()
        .map(Appearance::from_value)
        .unwrap_or_default(),
    }
  }
  pub(super) fn locale(&self) -> Locale {
    Locale::from_code(&self.language).unwrap_or_else(|| {
      if unsafe { GetUserDefaultUILanguage() & 0x3ff } == 0x0d {
        Locale::He
      } else {
        Locale::En
      }
    })
  }

  pub(super) fn he(&self) -> bool {
    self.locale() == Locale::He
  }

  pub(super) fn apply(&self, window: Option<&mut Window>, cx: &mut App) {
    let appearance = window
      .as_ref()
      .map_or_else(|| cx.window_appearance(), |window| window.appearance());
    theme::apply_with_accent(
      self.appearance.dark(appearance),
      self.system_accent,
      window,
      cx,
    );
  }

  pub(super) fn should_quit_on_close(&self, preview: bool) -> bool {
    preview || !self.close_to_tray
  }
}
pub(super) fn setting_bool(saved: Option<u32>, fallback: bool) -> bool {
  saved.map_or(fallback, |value| value != 0)
}
pub(super) fn unique(bindings: [Binding; 2]) -> bool {
  bindings[0] != bindings[1]
}

fn parse_shortcuts(value: &str, old: bool) -> Option<[Binding; 2]> {
  let mut parts = value.split(',');
  let line = Binding::from_value(parts.next()?.parse::<u32>().ok()?)?;
  // The middle slot was the now-removed full-block action.
  if old {
    parts.next()?;
  }
  let mirror = Binding::from_value(parts.next()?.parse::<u32>().ok()?)?;
  if parts.next().is_some() {
    return None;
  }
  let bindings = [line, mirror];
  if old {
    Some(migrate_shortcuts(bindings))
  } else {
    unique(bindings).then_some(bindings)
  }
}

fn migrate_shortcuts([line, mut mirror]: [Binding; 2]) -> [Binding; 2] {
  let default = Action::Mirror.default_binding();
  if mirror.modifiers() == 0 && matches!(mirror.vk(), 0x75 | 0x77) && line != default {
    mirror = default;
  }
  if mirror == line {
    // Preserve the correction binding rather than silently duplicating it.
    mirror = if line == default {
      Binding::new(0x77, 0).expect("F8 is bindable")
    } else {
      default
    };
  }
  [line, mirror]
}

pub(super) fn save_shortcuts(bindings: [Binding; 2]) -> io::Result<()> {
  save(
    "ShortcutsV4",
    &format!("{},{}", bindings[0].value(), bindings[1].value()),
  )
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/desktop/config.rs"
  ));
}
