//! Editable Mistypo palettes and GPUI Kit color mapping.
use gpui_kit::{
  App, Global, Hsla, Window,
  component::{Theme, ThemeMode},
  rgb,
};

pub(super) struct Palette {
  pub primary: u32,
  pub text: u32,
  pub secondary: u32,
  pub disabled: u32,
  pub background: u32,
  pub card: u32,
  pub bar: u32,
  pub menu: u32,
  pub dialog: u32,
  pub hover: u32,
  pub border: u32,
  pub icon_border: u32,
  pub error: u32,
  pub success: u32,
  pub warning: u32,
  pub info: u32,
  pub on_primary: u32,
  pub on_error: u32,
}

const DARK: Palette = Palette {
  primary: 0x27BBFA,
  text: 0xE0E0E0,
  secondary: 0xA0A0A0,
  disabled: 0x6C6C6C,
  background: 0x121212,
  card: 0x1E1E1E,
  bar: 0x272727,
  menu: 0x2E2E2E,
  dialog: 0x383838,
  hover: 0x383838,
  border: 0x383838,
  icon_border: 0x9DB9CA,
  error: 0xEF5350,
  success: 0x66BB6A,
  warning: 0xFFA726,
  info: 0x29B6F6,
  on_primary: 0x07131A,
  on_error: 0x171111,
};

const LIGHT: Palette = Palette {
  primary: 0x27BBFA,
  text: 0x192735,
  secondary: 0x43586A,
  disabled: 0x788899,
  background: 0xF3F7FA,
  card: 0xFFFFFF,
  bar: 0xE8F0F6,
  menu: 0xFFFFFF,
  dialog: 0xF1F6FA,
  hover: 0xDBEAF5,
  border: 0xCCD9E4,
  icon_border: 0x647E90,
  error: 0xB7282A,
  success: 0x277744,
  warning: 0x914F02,
  info: 0x006B9B,
  on_primary: 0x07131A,
  on_error: 0xFFFFFF,
};

pub(super) fn palette(dark: bool) -> &'static Palette {
  if dark { &DARK } else { &LIGHT }
}

pub(super) fn color(hex: u32) -> Hsla {
  rgb(hex).into()
}

// Windows returns an ARGB value; the color palette uses RGB.
#[link(name = "dwmapi")]
unsafe extern "system" {
  fn DwmGetColorizationColor(color: *mut u32, opaque: *mut i32) -> i32;
}

fn windows_accent() -> Option<u32> {
  let (mut argb, mut opaque) = (0, 0);
  let result = unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) };
  (result >= 0).then_some(argb & 0xff_ffff)
}

fn mix(a: u32, b: u32, n: u32, denominator: u32) -> u32 {
  [0, 8, 16].into_iter().fold(0, |acc, s| {
    let x = (a >> s) & 0xff;
    let y = (b >> s) & 0xff;
    acc | (((x * (denominator - n) + y * n) / denominator) << s)
  })
}

fn contrast(a: u32, b: u32) -> f64 {
  fn luminance(c: u32) -> f64 {
    let linear = |n| {
      let x = f64::from(n) / 255.0;
      if x <= 0.04045 {
        x / 12.92
      } else {
        ((x + 0.055) / 1.055).powf(2.4)
      }
    };
    0.2126 * linear((c >> 16) & 255) + 0.7152 * linear((c >> 8) & 255) + 0.0722 * linear(c & 255)
  }
  let (a, b) = (luminance(a), luminance(b));
  (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn readable_accent(raw: u32, p: &Palette) -> u32 {
  let toward = if contrast(0, p.background) > contrast(0xff_ffff, p.background) {
    0
  } else {
    0xff_ffff
  };
  (0..=24)
    .map(|step| mix(raw, toward, step, 24))
    .find(|&candidate| contrast(candidate, p.background) >= 4.5)
    .unwrap_or(toward)
}

pub(super) fn accent_rgb(dark: bool, follow_windows: bool) -> u32 {
  let base = palette(dark);
  if follow_windows {
    windows_accent()
      .map(|raw| readable_accent(raw, base))
      .unwrap_or(base.primary)
  } else {
    base.primary
  }
}

struct Applied(bool, u32, bool);
impl Global for Applied {}

pub(super) fn apply_with_accent(
  dark: bool,
  follow_windows: bool,
  window: Option<&mut Window>,
  cx: &mut App,
) {
  let primary = accent_rgb(dark, follow_windows);
  if cx
    .try_global::<Applied>()
    .is_some_and(|p| (p.0, p.1, p.2) == (dark, primary, follow_windows))
  {
    return;
  }
  let on_primary = if follow_windows {
    if contrast(primary, 0) > contrast(primary, 0xff_ffff) {
      0
    } else {
      0xff_ffff
    }
  } else {
    palette(dark).on_primary
  };
  let primary_hover = if follow_windows {
    mix(primary, palette(dark).text, 1, 8)
  } else {
    palette(dark).info
  };

  Theme::change(
    if dark {
      ThemeMode::Dark
    } else {
      ThemeMode::Light
    },
    window,
    cx,
  );
  let p = palette(dark);
  Theme::update(cx, |theme| {
    theme.foreground = color(p.text);
    theme.background = color(p.background);
    theme.muted = color(p.card);
    theme.muted_foreground = color(p.secondary);
    theme.border = color(p.border);
    theme.input = color(p.border);
    theme.ring = color(primary);
    theme.primary = color(primary);
    theme.primary_hover = color(primary_hover);
    theme.primary_active = color(primary);
    theme.primary_foreground = color(on_primary);
    theme.secondary = color(p.card);
    theme.secondary_hover = color(p.hover);
    theme.secondary_active = color(p.bar);
    theme.secondary_foreground = color(p.text);
    theme.accent = color(p.hover);
    theme.accent_foreground = color(p.text);
    theme.popover = color(p.menu);
    theme.popover_foreground = color(p.text);
    theme.colors.list = color(p.menu);
    theme.list_hover = color(p.hover);
    theme.list_active = color(p.hover);
    theme.list_active_border = color(primary);
    theme.list_highlight_foreground = color(primary);
    theme.sidebar = color(p.card);
    theme.sidebar_foreground = color(p.text);
    theme.sidebar_border = color(p.border);
    theme.sidebar_accent = color(p.hover);
    theme.sidebar_accent_foreground = color(p.text);
    theme.sidebar_primary = color(primary);
    theme.sidebar_primary_foreground = color(on_primary);
    theme.title_bar = color(p.bar);
    theme.title_bar_border = color(p.border);
    theme.tab_bar = color(p.bar);
    theme.tab = color(p.card);
    theme.tab_active = color(p.hover);
    theme.tab_foreground = color(p.secondary);
    theme.tab_active_foreground = color(p.text);
    theme.selection = color(primary).opacity(0.25);
    theme.link = color(if follow_windows { primary } else { p.info });
    theme.link_hover = color(primary);
    theme.link_active = color(if follow_windows {
      primary_hover
    } else {
      p.info
    });
    theme.danger = color(p.error);
    theme.danger_hover = color(p.error).opacity(0.85);
    theme.danger_active = color(p.error);
    theme.danger_foreground = color(p.on_error);
    theme.success = color(p.success);
    theme.warning = color(p.warning);
    theme.info = color(p.info);
  });
  cx.set_global(Applied(dark, primary, follow_windows));
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/desktop/theme.rs"
  ));
}
