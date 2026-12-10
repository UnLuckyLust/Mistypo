use super::{Config, Event, config::Appearance, theme, tr};
use gpui_kit::{
  component::{
    Sizable,
    button::{Button, ButtonVariants},
  },
  prelude::FluentBuilder,
  *,
};
use std::cell::Cell;
use tray_icon::{TrayIcon, TrayIconBuilder};
use windows_sys::Win32::{
  Foundation::POINT,
  Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
  System::Registry::{
    REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_THREAD_AGNOSTIC, RegNotifyChangeKeyValue,
  },
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

pub(super) fn system_dark() -> bool {
  RegKey::predef(HKEY_CURRENT_USER)
    .open_subkey(PERSONALIZE)
    .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
    .unwrap_or(1)
    == 0
}

pub(super) fn watch_system_theme(events: async_channel::Sender<Event>) {
  for path in [PERSONALIZE, r"Software\Microsoft\Windows\DWM"] {
    let events = events.clone();
    std::thread::spawn(move || {
      let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(path) else {
        return;
      };
      // Registry notifications avoid polling while the app sits in the tray.
      while !events.is_closed() {
        let status = unsafe {
          RegNotifyChangeKeyValue(
            key.raw_handle(),
            0,
            REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_THREAD_AGNOSTIC,
            std::ptr::null_mut(),
            0,
          )
        };
        if status != 0 {
          break;
        }
        let _ = events.try_send(Event::ThemeChanged);
      }
    });
  }
}

pub(super) struct Tray {
  icon: TrayIcon,
  icon_state: Cell<Option<IconStyle>>,
}

impl Tray {
  pub(super) fn new() -> tray_icon::Result<Self> {
    let icon = TrayIconBuilder::new()
      .with_menu_on_left_click(false)
      .with_menu_on_right_click(false)
      .with_tooltip("Mistypo")
      .with_icon(icon(IconStyle::new(true, system_dark(), true, 'A')))
      .build()?;
    Ok(Self {
      icon,
      icon_state: Cell::new(None),
    })
  }

  pub(super) fn update(&self, cfg: &Config) {
    use mistypo::hotkey::Action;
    use std::sync::atomic::Ordering::Relaxed;
    let dark = match cfg.appearance {
      Appearance::System => system_dark(),
      Appearance::Dark => true,
      Appearance::Light => false,
    };
    let style = IconStyle::new(
      cfg.controls.enabled.load(Relaxed),
      dark,
      cfg.system_accent,
      cfg.locale().glyph(),
    );
    if self.icon_state.get() != Some(style) && self.icon.set_icon(Some(icon(style))).is_ok() {
      self.icon_state.set(Some(style));
    }

    let line = cfg.controls.binding(Action::Line).label();
    let mirror = cfg.controls.binding(Action::Mirror).label();
    let he = cfg.he();
    let _ = self.icon.set_tooltip(Some(format!(
      "Mistypo | {} {line} | {} {mirror}",
      tr(he, "tray.line"),
      tr(he, "tray.mirror")
    )));
  }
}

pub(super) struct TrayMenu {
  settings_label: &'static str,
  exit_label: &'static str,
  toggle_label: &'static str,
  dark: bool,
  rtl: bool,
  events: async_channel::Sender<Event>,
  focus: FocusHandle,
}

impl Render for TrayMenu {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let palette = theme::palette(self.dark);
    let settings = self.events.clone();
    let exit = self.events.clone();
    let toggle = self.events.clone();
    let text_label = |label| {
      div()
        .w_full()
        .when(self.rtl, |e| e.text_right())
        .child(super::view::directed(self.rtl, label))
    };
    let separator = || {
      div()
        .mx_2()
        .h(px(1.))
        .flex_shrink_0()
        .bg(rgb(palette.border))
    };
    let style = |id| {
      Button::new(id)
        .ghost()
        .w_full()
        .with_size(gpui_kit::component::Size::Small)
        .text_color(rgb(palette.text))
    };
    div()
      .track_focus(&self.focus)
      .on_key_down(|key, window, _| {
        if key.keystroke.key == "escape" {
          window.remove_window();
        }
      })
      .size_full()
      .bg(rgb(palette.menu))
      .border_1()
      .border_color(rgb(palette.border))
      .p_1()
      .flex()
      .flex_col()
      .justify_center()
      .gap_1()
      .child(
        style("tray-settings")
          .accessibility_label(self.settings_label)
          .child(text_label(self.settings_label))
          .on_click(move |_, window, _| {
            window.remove_window();
            let _ = settings.try_send(Event::Open);
          }),
      )
      .child(separator())
      .child(
        style("tray-toggle")
          .accessibility_label(self.toggle_label)
          .child(text_label(self.toggle_label))
          .on_click(move |_, window, _| {
            window.remove_window();
            let _ = toggle.try_send(Event::ToggleEnabled);
          }),
      )
      .child(separator())
      .child(
        style("tray-exit")
          .accessibility_label(self.exit_label)
          .child(text_label(self.exit_label))
          .on_click(move |_, window, _| {
            window.remove_window();
            let _ = exit.try_send(Event::Exit);
          }),
      )
  }
}

fn placement(anchor: (i32, i32), cx: &App) -> (Bounds<Pixels>, Option<DisplayId>) {
  let width = px(176.);
  let height = px(121.);
  let monitor = unsafe {
    MonitorFromPoint(
      POINT {
        x: anchor.0,
        y: anchor.1,
      },
      MONITOR_DEFAULTTONEAREST,
    )
  };
  let display = DisplayId::new(monitor as usize as u64);
  if let Some(screen) = cx
    .displays()
    .into_iter()
    .find(|screen| screen.id() == display)
  {
    let mut info = MONITORINFO {
      cbSize: std::mem::size_of::<MONITORINFO>() as u32,
      ..Default::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
      let logical_width = screen.bounds().size.width.as_f32();
      let scale = (info.rcMonitor.right - info.rcMonitor.left) as f32 / logical_width;
      if scale.is_finite() && scale > 0. {
        let area = screen.visible_bounds();
        let cursor_x = px(anchor.0 as f32 / scale);
        let cursor_y = px(anchor.1 as f32 / scale);
        let max_x = (area.origin.x + area.size.width - width).max(area.origin.x);
        let max_y = (area.origin.y + area.size.height - height).max(area.origin.y);
        let x = (cursor_x - width).clamp(area.origin.x, max_x);
        let y = if cursor_y < area.origin.y + px(20.) {
          cursor_y + px(8.)
        } else {
          cursor_y - height - px(8.)
        }
        .clamp(area.origin.y, max_y);
        return (
          Bounds {
            origin: point(x, y),
            size: size(width, height),
          },
          Some(display),
        );
      }
    }
  }
  (Bounds::centered(None, size(width, height), cx), None)
}

pub(super) fn open(
  anchor: (i32, i32),
  cfg: &Config,
  events: async_channel::Sender<Event>,
  cx: &mut App,
) -> Task<Result<(AnyWindowHandle, Entity<TrayMenu>)>> {
  let (bounds, display_id) = placement(anchor, cx);
  let he = cfg.he();
  let dark = match cfg.appearance {
    Appearance::System => system_dark(),
    Appearance::Dark => true,
    Appearance::Light => false,
  };
  let rtl = cfg.locale().rtl();
  let enabled = cfg
    .controls
    .enabled
    .load(std::sync::atomic::Ordering::Relaxed);
  gpui_kit::open_window(
    WindowOptions {
      kind: WindowKind::PopUp,
      window_bounds: Some(WindowBounds::Windowed(bounds)),
      display_id,
      titlebar: None,
      is_resizable: false,
      is_minimizable: false,
      ..Default::default()
    },
    cx,
    move |window, cx| {
      cx.new(|cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe_window_activation(window, |_, window, _| {
          if !window.is_window_active() {
            window.remove_window();
          }
        })
        .detach();
        TrayMenu {
          settings_label: tr(he, "tray.settings"),
          exit_label: tr(he, "tray.exit"),
          toggle_label: tr(he, if enabled { "tray.pause" } else { "tray.resume" }),
          dark,
          rtl,
          events,
          focus,
        }
      })
    },
  )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IconStyle {
  enabled: bool,
  dark: bool,
  accent: u32,
  glyph: char,
}

impl IconStyle {
  fn new(enabled: bool, dark: bool, follow_windows: bool, glyph: char) -> Self {
    Self {
      enabled,
      dark,
      accent: theme::accent_rgb(dark, follow_windows),
      glyph,
    }
  }
}

// Use a Windows text font so the character has its normal shape rather than a
// hand-drawn bitmap. Work entirely in a small off-screen GDI bitmap.
fn glyph_alpha(glyph: char, edge: i32) -> Option<Vec<u8>> {
  use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{
      ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC,
      CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX,
      DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, GdiFlush, SelectObject,
      SetBkMode, SetTextColor, TRANSPARENT,
    },
  };
  let face: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
  let mut utf16 = [0; 2];
  let label = glyph.encode_utf16(&mut utf16);
  let info = BITMAPINFO {
    bmiHeader: BITMAPINFOHEADER {
      biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
      biWidth: edge,
      biHeight: -edge,
      biPlanes: 1,
      biBitCount: 32,
      biCompression: BI_RGB,
      ..Default::default()
    },
    ..Default::default()
  };
  unsafe {
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    if dc.is_null() {
      return None;
    }
    let mut bits = std::ptr::null_mut();
    let bitmap = CreateDIBSection(
      dc,
      &info,
      DIB_RGB_COLORS,
      &mut bits,
      std::ptr::null_mut(),
      0,
    );
    let font = CreateFontW(
      -(edge * 15 / 16),
      0,
      0,
      0,
      650,
      0,
      0,
      0,
      DEFAULT_CHARSET.into(),
      0,
      0,
      ANTIALIASED_QUALITY.into(),
      0,
      face.as_ptr(),
    );
    let data = if !bits.is_null() && !bitmap.is_null() && !font.is_null() {
      let old_bitmap = SelectObject(dc, bitmap);
      let old_font = SelectObject(dc, font);
      let byte_count = (edge * edge * 4) as usize;
      std::ptr::write_bytes(bits.cast::<u8>(), 0, byte_count);
      SetBkMode(dc, TRANSPARENT as i32);
      SetTextColor(dc, 0x00ff_ffff);
      let pad = (edge / 8).max(1);
      let mut rect = RECT {
        left: pad,
        top: 0,
        right: edge - pad,
        bottom: edge,
      };
      let drawn = DrawTextW(
        dc,
        label.as_ptr(),
        label.len() as i32,
        &mut rect,
        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
      );
      GdiFlush();
      let data = (drawn > 0).then(|| {
        std::slice::from_raw_parts(bits.cast::<u8>(), byte_count)
          .chunks_exact(4)
          .map(|pixel| pixel[0])
          .collect()
      });
      SelectObject(dc, old_font);
      SelectObject(dc, old_bitmap);
      data
    } else {
      None
    };
    DeleteDC(dc);
    if !font.is_null() {
      DeleteObject(font);
    }
    if !bitmap.is_null() {
      DeleteObject(bitmap);
    }
    data
  }
}

// Text APIs center the font's line box, not the painted character. Center the
// alpha bounds instead, keeping half-pixel offsets for odd-sized glyphs.
fn center_ink(mask: &[u8], edge: i32) -> Option<Vec<u8>> {
  let (mut left, mut top, mut right, mut bottom) = (edge, edge, -1, -1);
  for (i, _) in mask.iter().enumerate().filter(|(_, a)| **a != 0) {
    let (x, y) = (i as i32 % edge, i as i32 / edge);
    left = left.min(x);
    right = right.max(x);
    top = top.min(y);
    bottom = bottom.max(y);
  }
  if right < left || bottom < top {
    return None;
  }
  let dx = left + right - (edge - 1);
  let dy = top + bottom - (edge - 1);
  let sample = |x: i32, y: i32| -> u32 {
    if (0..edge).contains(&x) && (0..edge).contains(&y) {
      u32::from(mask[(y * edge + x) as usize])
    } else {
      0
    }
  };
  Some(
    (0..edge * edge)
      .map(|i| {
        let (x, y) = (i % edge * 2 + dx, i / edge * 2 + dy);
        let (x0, y0) = (x.div_euclid(2), y.div_euclid(2));
        let (wx, wy) = (x.rem_euclid(2) as u32, y.rem_euclid(2) as u32);
        ((sample(x0, y0) * (2 - wx) * (2 - wy)
          + sample(x0 + 1, y0) * wx * (2 - wy)
          + sample(x0, y0 + 1) * (2 - wx) * wy
          + sample(x0 + 1, y0 + 1) * wx * wy
          + 2)
          / 4) as u8
      })
      .collect(),
  )
}

fn pixels(style: IconStyle, edge: i32) -> Vec<u8> {
  let p = theme::palette(style.dark);
  let foreground = if style.enabled {
    style.accent
  } else {
    p.disabled
  };
  const LATIN: [u8; 9] = [
    0b00100, 0b00100, 0b01010, 0b01010, 0b01010, 0b11111, 0b10001, 0b10001, 0b10001,
  ];
  const ALEPH: [u8; 9] = [
    0b10001, 0b10001, 0b01010, 0b01010, 0b00100, 0b01010, 0b01010, 0b10001, 0b10001,
  ];
  let rows = if style.glyph == '\u{05d0}' {
    ALEPH
  } else {
    LATIN
  };
  let mask = glyph_alpha(style.glyph, edge).and_then(|mask| center_ink(&mask, edge));
  let mut out = Vec::with_capacity((edge * edge * 4) as usize);
  for y in 0..edge {
    for x in 0..edge {
      let gx = (x as f32 + 0.5) * 16.0 / edge as f32;
      let gy = (y as f32 + 0.5) * 16.0 / edge as f32;
      let dx = (2.0 - gx).max(gx - 14.0).max(0.0);
      let dy = (2.0 - gy).max(gy - 14.0).max(0.0);
      let r = dx.hypot(dy);
      let alpha = ((2.35 - r) * 270.0).clamp(0.0, 255.0) as u8;
      let border = !(1.15..=14.85).contains(&gx) || !(1.15..=14.85).contains(&gy) || r > 1.24;
      // Five source columns stretched to seven logical pixels for 16px taskbar legibility.
      let row = (gy - 3.5).floor() as i32;
      let col = ((gx - 4.5) * (5.0 / 7.0)).floor() as i32;
      let glyph = (0..9).contains(&row)
        && (0..5).contains(&col)
        && rows[row as usize] & (0b10000 >> col) != 0;
      let base = if border { p.icon_border } else { p.bar };
      let a = if border {
        0
      } else {
        mask.as_ref().map_or(u32::from(glyph) * 255, |pixels| {
          u32::from(pixels[(y * edge + x) as usize])
        })
      };
      let c = [0, 8, 16].into_iter().fold(0, |rgb, s| {
        let (b, f) = ((base >> s) & 0xff, (foreground >> s) & 0xff);
        rgb | (((b * (255 - a) + f * a + 127) / 255) << s)
      });
      out.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, alpha]);
    }
  }
  out
}

fn icon(style: IconStyle) -> tray_icon::Icon {
  tray_icon::Icon::from_rgba(pixels(style, 16), 16, 16).expect("valid Mistypo icon")
}

// The view owns the HICON provided to its Windows taskbar entry.
#[derive(Default)]
pub(super) struct TaskbarIcon(
  Option<(
    IconStyle,
    windows_sys::Win32::UI::WindowsAndMessaging::HICON,
  )>,
);

impl TaskbarIcon {
  pub(super) fn refresh_for_locale(
    &mut self,
    enabled: bool,
    dark: bool,
    follow_windows: bool,
    glyph: char,
    window: &Window,
  ) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
      DestroyIcon, ICON_BIG, ICON_SMALL, SendMessageW, WM_SETICON,
    };
    let style = IconStyle::new(enabled, dark, follow_windows, glyph);
    if self.0.is_some_and(|(old, _)| old == style) {
      return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
      return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
      return;
    };
    unsafe {
      let icon = create_window_icon(style);
      if icon.is_null() {
        return;
      }
      let hwnd = handle.hwnd.get() as _;
      SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
      SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
      if let Some((_, previous)) = self.0.replace((style, icon)) {
        DestroyIcon(previous);
      }
    }
  }
}

impl Drop for TaskbarIcon {
  fn drop(&mut self) {
    if let Some((_, icon)) = self.0.take() {
      unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon(icon);
      }
    }
  }
}

unsafe fn create_window_icon(
  style: IconStyle,
) -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
  use windows_sys::Win32::{
    Graphics::Gdi::{
      BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
      DeleteObject,
    },
    UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO},
  };
  const EDGE: i32 = 32;
  let mut data = pixels(style, EDGE);
  for pixel in data.chunks_exact_mut(4) {
    pixel.swap(0, 2);
  }
  let info = BITMAPINFO {
    bmiHeader: BITMAPINFOHEADER {
      biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
      biWidth: EDGE,
      biHeight: -EDGE,
      biPlanes: 1,
      biBitCount: 32,
      biCompression: BI_RGB,
      ..Default::default()
    },
    ..Default::default()
  };
  let mut target = std::ptr::null_mut();
  let bitmap = unsafe {
    CreateDIBSection(
      std::ptr::null_mut(),
      &info,
      DIB_RGB_COLORS,
      &mut target,
      std::ptr::null_mut(),
      0,
    )
  };
  if bitmap.is_null() {
    return std::ptr::null_mut();
  }
  if target.is_null() {
    unsafe {
      DeleteObject(bitmap);
    }
    return std::ptr::null_mut();
  }
  unsafe {
    std::ptr::copy_nonoverlapping(data.as_ptr(), target.cast(), data.len());
  }
  let mask_bits = [0u8; (EDGE * EDGE / 8) as usize];
  let mask = unsafe { CreateBitmap(EDGE, EDGE, 1, 1, mask_bits.as_ptr().cast()) };
  let icon = if mask.is_null() {
    std::ptr::null_mut()
  } else {
    let icon = unsafe {
      CreateIconIndirect(&ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: bitmap,
      })
    };
    unsafe {
      DeleteObject(mask);
    }
    icon
  };
  unsafe {
    DeleteObject(bitmap);
  }
  icon
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/desktop/tray_menu.rs"
  ));
}
