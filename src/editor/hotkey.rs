pub const CTRL: u32 = 1;
pub const ALT: u32 = 2;
pub const SHIFT: u32 = 4;
pub const WIN: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Action {
  Line,
  Mirror,
}

impl Action {
  pub const ALL: [Self; 2] = [Self::Line, Self::Mirror];

  pub const fn default_binding(self) -> Binding {
    match self {
      Self::Line => Binding(0x79),
      Self::Mirror => Binding(0x78),
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding(u32);

impl Binding {
  pub fn new(vk: u32, modifiers: u32) -> Option<Self> {
    if !(0x08..0xff).contains(&vk)
      || modifiers & !(CTRL | ALT | SHIFT | WIN) != 0
      || matches!(vk, 0xe5 | 0xe7)
      || (modifier_for(vk) != 0 && modifiers != 0)
    {
      return None;
    }
    Some(Self(normalize_modifier(vk) | (modifiers << 8)))
  }

  pub fn from_value(value: u32) -> Option<Self> {
    Self::new(value & 0xff, value >> 8)
  }

  pub const fn value(self) -> u32 {
    self.0
  }
  pub const fn vk(self) -> u32 {
    self.0 & 0xff
  }
  pub const fn modifiers(self) -> u32 {
    self.0 >> 8
  }

  pub const fn is_bare_typing_key(self) -> bool {
    self.modifiers() == 0
      && matches!(self.vk(), 0x20 | 0x30..=0x39 | 0x41..=0x5a | 0x60..=0x6f | 0xba..=0xc0 | 0xdb..=0xde | 0xe2)
  }

  pub fn label(self) -> String {
    let mut parts = Vec::new();
    for (flag, name) in [(CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift"), (WIN, "Win")] {
      if self.modifiers() & flag != 0 {
        parts.push(name.to_string());
      }
    }
    let vk = self.vk();
    parts.push(match vk {
      0x30..=0x39 | 0x41..=0x5a => char::from(vk as u8).to_string(),
      0x60..=0x69 => format!("Numpad {}", vk - 0x60),
      0x70..=0x87 => format!("F{}", vk - 0x6f),
      _ => match vk {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0d => "Enter",
        0x10 => "Shift",
        0x11 => "Ctrl",
        0x12 => "Alt",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x1b => "Esc",
        0x20 => "Space",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2c => "Print Screen",
        0x2d => "Insert",
        0x2e => "Delete",
        0x5b => "Win",
        0x5d => "Menu",
        0x6a => "Numpad *",
        0x6b => "Numpad +",
        0x6d => "Numpad -",
        0x6e => "Numpad .",
        0x6f => "Numpad /",
        0x90 => "Num Lock",
        0x91 => "Scroll Lock",
        0xba => ";",
        0xbb => "=",
        0xbc => ",",
        0xbd => "-",
        0xbe => ".",
        0xbf => "/",
        0xc0 => "\x60",
        0xdb => "[",
        0xdc => "\\",
        0xdd => "]",
        0xde => "'",
        0xe2 => "OEM 102",
        _ => {
          return format!(
            "{}0x{vk:02X}",
            if parts.is_empty() {
              String::new()
            } else {
              format!("{}+", parts.join("+"))
            }
          );
        }
      }
      .to_string(),
    });
    parts.join("+")
  }
}

pub const fn normalize_modifier(vk: u32) -> u32 {
  match vk {
    0xa0 | 0xa1 => 0x10,
    0xa2 | 0xa3 => 0x11,
    0xa4 | 0xa5 => 0x12,
    0x5c => 0x5b,
    other => other,
  }
}

pub const fn modifier_for(vk: u32) -> u32 {
  match normalize_modifier(vk) {
    0x10 => SHIFT,
    0x11 => CTRL,
    0x12 => ALT,
    0x5b => WIN,
    _ => 0,
  }
}

pub fn named_vk(key: &str) -> Option<u32> {
  let key = key.to_ascii_lowercase();
  if let Some(num) = key
    .strip_prefix('f')
    .and_then(|n| n.parse::<u32>().ok())
    .filter(|n| (1..=24).contains(n))
  {
    return Some(0x6f + num);
  }
  if let [b] = key.as_bytes() {
    if b.is_ascii_alphanumeric() {
      return Some(u32::from(b.to_ascii_uppercase()));
    }
  }
  Some(match key.as_str() {
    "backspace" => 8,
    "tab" => 9,
    "enter" | "return" => 13,
    "shift" => 0x10,
    "ctrl" | "control" => 0x11,
    "alt" | "option" => 0x12,
    "pause" => 0x13,
    "capslock" | "caps_lock" => 0x14,
    "escape" | "esc" => 0x1b,
    "space" | " " => 0x20,
    "pageup" | "page_up" => 0x21,
    "pagedown" | "page_down" => 0x22,
    "end" => 0x23,
    "home" => 0x24,
    "left" | "arrowleft" => 0x25,
    "up" | "arrowup" => 0x26,
    "right" | "arrowright" => 0x27,
    "down" | "arrowdown" => 0x28,
    "printscreen" | "print_screen" => 0x2c,
    "insert" => 0x2d,
    "delete" => 0x2e,
    "win" | "windows" | "platform" | "meta" | "super" => 0x5b,
    "menu" => 0x5d,
    "numlock" | "num_lock" => 0x90,
    "scrolllock" | "scroll_lock" => 0x91,
    ";" | ":" => 0xba,
    "=" | "+" => 0xbb,
    "," | "<" => 0xbc,
    "-" | "_" => 0xbd,
    "." | ">" => 0xbe,
    "/" | "?" => 0xbf,
    "\x60" | "~" => 0xc0,
    "[" | "{" => 0xdb,
    "\\" | "|" => 0xdc,
    "]" | "}" => 0xdd,
    "'" | "\"" => 0xde,
    "!" => 0x31,
    "@" => 0x32,
    "#" => 0x33,
    "$" => 0x34,
    "%" => 0x35,
    "^" => 0x36,
    "&" => 0x37,
    "*" => 0x38,
    "(" => 0x39,
    ")" => 0x30,
    _ => return None,
  })
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/editor/hotkey.rs"
  ));
}
