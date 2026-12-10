#![allow(unsafe_op_in_unsafe_fn)]
use mistypo::{
  KeyTable, TypedBuffer,
  hotkey::{ALT, Action, Binding, CTRL, SHIFT, WIN, modifier_for},
  mirror,
};
use std::{
  cell::RefCell,
  collections::{HashMap, HashSet},
  io,
  mem::{size_of, zeroed},
  ptr::null_mut,
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    mpsc,
  },
  thread,
  time::{Duration, Instant},
};
use windows_sys::Win32::{
  Foundation::*,
  System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Threading::*},
  UI::{
    Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::*,
  },
};

const MARKER: usize = 0x4d495354;
const ACTION: u32 = WM_APP + 10;
const CLIP_LIMIT: usize = 16 * 1024 * 1024;
const UNICODE_TEXT: u32 = 13;
const APP_SETTINGS: &str = r"Software\Mistypo";
const DISABLED_LAYOUTS: &str = "DisabledKeyboardLayouts";
const LAYOUT_OVERRIDES: &str = "KeyboardLayoutOverrides";
const REMOVED: &str = "removed:";
const WINDOWS_LAYOUTS: &str = r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts";

#[derive(Clone, Debug)]
pub struct LanguageLayout {
  pub id: String,
  pub name: String,
  pub enabled: bool,
}

struct RegisteredLayout {
  klid: String,
  name: String,
  variant: Option<u32>,
}

fn parse_klid(key: &str) -> Option<u32> {
  if key.len() != 8 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
    return None;
  }
  u32::from_str_radix(key, 16).ok().filter(|v| *v != 0)
}

fn registered_matches_hkl(klid: &str, variant: Option<u32>, hkl: usize) -> bool {
  let Some(key) = parse_klid(klid) else {
    return false;
  };
  let device = (hkl as u32 >> 16) & 0xffff;
  if device & 0xf000 == 0xf000 {
    key & 0xffff == hkl as u32 & 0xffff && variant == Some(device & 0x0fff)
  } else {
    let layout = if device == 0 {
      hkl as u32 & 0xffff
    } else {
      device
    };
    key == layout
  }
}

fn registered_layouts() -> io::Result<Vec<RegisteredLayout>> {
  use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
  let table = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(WINDOWS_LAYOUTS)?;
  let system = std::path::PathBuf::from(
    std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()),
  )
  .join("System32");
  let mut layouts = Vec::new();
  for klid in table.enum_keys().filter_map(Result::ok) {
    if parse_klid(&klid).is_none() {
      continue;
    }
    let Ok(entry) = table.open_subkey(&klid) else {
      continue;
    };
    let Ok(dll) = entry.get_value::<String, _>("Layout File") else {
      continue;
    };
    if dll.contains(['\\', '/', ':'])
      || !dll.to_ascii_lowercase().ends_with(".dll")
      || !system.join(dll).is_file()
    {
      continue;
    }
    let variant = entry
      .get_value::<String, _>("Layout Id")
      .ok()
      .and_then(|id| u32::from_str_radix(id.trim(), 16).ok());
    let name = entry
      .get_value::<String, _>("Layout Text")
      .ok()
      .filter(|name| !name.trim().is_empty())
      .unwrap_or_else(|| klid.clone());
    layouts.push(RegisteredLayout {
      klid: klid.to_ascii_uppercase(),
      name,
      variant,
    });
  }
  Ok(layouts)
}

fn layout_name(known: &[RegisteredLayout], hkl: usize) -> String {
  known
    .iter()
    .find(|item| registered_matches_hkl(&item.klid, item.variant, hkl))
    .map(|item| item.name.clone())
    .unwrap_or_else(|| locale_name(hkl))
}

fn locale_name(hkl: usize) -> String {
  use windows_sys::Win32::Globalization::{GetLocaleInfoW, LOCALE_SLANGUAGE};
  unsafe {
    let id = hkl as u32 & 0xffff;
    let mut out = [0; 128];
    let n = GetLocaleInfoW(id, LOCALE_SLANGUAGE, out.as_mut_ptr(), out.len() as i32);
    if n > 1 {
      String::from_utf16_lossy(&out[..n as usize - 1])
    } else {
      format!("0x{id:04X}")
    }
  }
}

fn disabled_settings() -> HashSet<String> {
  use winreg::{RegKey, enums::HKEY_CURRENT_USER};
  RegKey::predef(HKEY_CURRENT_USER)
    .open_subkey(APP_SETTINGS)
    .ok()
    .and_then(|key| {
      key
        .get_value::<Vec<String>, _>(LAYOUT_OVERRIDES)
        .ok()
        .or_else(|| key.get_value::<Vec<String>, _>(DISABLED_LAYOUTS).ok())
    })
    .unwrap_or_default()
    .into_iter()
    .map(normalize_layout_override)
    .collect()
}

fn write_disabled(values: &HashSet<String>) -> io::Result<()> {
  use winreg::{RegKey, enums::HKEY_CURRENT_USER};
  let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(APP_SETTINGS)?;
  let mut sorted: Vec<_> = values.iter().cloned().collect();
  sorted.sort_unstable();
  key.set_value(LAYOUT_OVERRIDES, &sorted)
}

fn normalize_layout_override(id: String) -> String {
  id.strip_prefix(REMOVED).map(str::to_owned).unwrap_or(id)
}

fn layout_enabled(total: usize, disabled: &HashSet<String>, id: &str) -> bool {
  total <= 2 || !disabled.contains(id)
}
fn disabling_keeps_minimum(enabled: usize, current: bool, next: bool) -> bool {
  !current || next || enabled > 2
}

pub struct Controls {
  pub enabled: AtomicBool,
  pub switch: AtomicBool,
  bindings: [AtomicU32; 2],
  capturing: AtomicBool,
  capture_sink: Mutex<Option<(usize, async_channel::Sender<Binding>)>>,
  disabled_layouts: Mutex<HashSet<String>>,
  layout_policy_revision: AtomicU64,
}

impl Controls {
  pub fn new(switch: bool, bindings: [Binding; 2]) -> Self {
    Self {
      enabled: true.into(),
      switch: switch.into(),
      bindings: bindings.map(|binding| binding.value().into()),
      capturing: false.into(),
      capture_sink: Mutex::new(None),
      disabled_layouts: Mutex::new(disabled_settings()),
      layout_policy_revision: AtomicU64::new(0),
    }
  }

  pub fn languages(&self) -> Vec<LanguageLayout> {
    let raw = unsafe { Layouts::raw() };
    let detected = unsafe { scan_layouts(&raw) };
    let total = detected.len();
    let known = registered_layouts().unwrap_or_default();
    let disabled = self.disabled_layouts.lock().ok();
    detected
      .into_iter()
      .map(|layout| {
        let name = layout_name(&known, layout.representative);
        let enabled = disabled
          .as_ref()
          .is_none_or(|ids| layout_enabled(total, ids, &layout.id));
        LanguageLayout {
          id: layout.id,
          name,
          enabled,
        }
      })
      .collect()
  }

  pub fn set_language_enabled(&self, id: &str, enabled: bool) -> io::Result<()> {
    let raw = unsafe { Layouts::raw() };
    let detected = unsafe { scan_layouts(&raw) };
    if !detected.iter().any(|layout| layout.id == id) {
      return Err(io::Error::new(
        io::ErrorKind::NotFound,
        "That keyboard layout is no longer available in Windows.",
      ));
    }
    let mut overrides = self
      .disabled_layouts
      .lock()
      .map_err(|_| io::Error::other("Could not load Mistypo's keyboard settings."))?;
    let total = detected.len();
    let count = detected
      .iter()
      .filter(|layout| layout_enabled(total, &overrides, &layout.id))
      .count();
    if !disabling_keeps_minimum(count, layout_enabled(total, &overrides, id), enabled) {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Keep at least two different keyboard layouts enabled.",
      ));
    }
    let mut updated = overrides.clone();
    if enabled {
      updated.remove(id);
    } else {
      updated.insert(id.to_owned());
    }
    if *overrides != updated {
      write_disabled(&updated)?;
      *overrides = updated;
      self
        .layout_policy_revision
        .fetch_add(1, std::sync::atomic::Ordering::Release);
    }
    Ok(())
  }
  pub fn binding(&self, action: Action) -> Binding {
    Binding::from_value(self.bindings[action as usize].load(Relaxed))
      .unwrap_or_else(|| action.default_binding())
  }

  pub fn set_binding(&self, action: Action, binding: Binding) {
    self.bindings[action as usize].store(binding.value(), Relaxed);
  }

  pub fn set_capturing(&self, capturing: bool) {
    self.capturing.store(capturing, Relaxed);
  }

  pub fn set_capture_sink(&self, sink: Option<async_channel::Sender<Binding>>) {
    if let Ok(mut slot) = self.capture_sink.lock() {
      let top = unsafe { GetForegroundWindow() } as usize;
      *slot = sink.map(|sender| (top, sender));
    }
  }

  fn capture_target(&self, focus: Focus) -> bool {
    self
      .capture_sink
      .try_lock()
      .ok()
      .and_then(|slot| slot.as_ref().map(|(top, _)| *top == focus.top && *top != 0))
      .unwrap_or(false)
  }

  fn capture_binding(&self, focus: Focus, binding: Binding) -> bool {
    let Ok(mut slot) = self.capture_sink.try_lock() else {
      return false;
    };
    if let Some((top, sender)) = slot.as_ref() {
      if *top == focus.top && *top != 0 && sender.try_send(binding).is_ok() {
        *slot = None;
        return true;
      }
    }
    false
  }

  fn active(&self) -> bool {
    self.enabled.load(Relaxed) && !self.capturing.load(Relaxed)
  }

  fn action(&self, vk: u32, modifiers: u32) -> Option<Action> {
    let candidate = Binding::new(vk, modifiers)?;
    Action::ALL
      .into_iter()
      .find(|&action| self.binding(action) == candidate)
  }
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Focus {
  top: usize,
  edit: usize,
  thread: u32,
}
impl Focus {
  unsafe fn current() -> Self {
    let top = GetForegroundWindow();
    let thread = GetWindowThreadProcessId(top, null_mut());
    let mut gui: GUITHREADINFO = zeroed();
    gui.cbSize = size_of::<GUITHREADINFO>() as u32;
    let edit = if thread != 0 && GetGUIThreadInfo(thread, &mut gui) != 0 && !gui.hwndFocus.is_null()
    {
      gui.hwndFocus
    } else {
      top
    };
    Self {
      top: top as usize,
      edit: edit as usize,
      thread,
    }
  }
  unsafe fn layout(self) -> usize {
    GetKeyboardLayout(self.thread) as usize
  }
  unsafe fn protected(self) -> bool {
    self.top == 0
      || (self.known_text_input()
        && (GetWindowLongW(self.edit as HWND, GWL_STYLE) as u32 & ES_PASSWORD as u32) != 0)
  }

  unsafe fn in_menu(self) -> bool {
    let mut info: GUITHREADINFO = zeroed();
    info.cbSize = size_of::<GUITHREADINFO>() as u32;
    GetGUIThreadInfo(self.thread, &mut info) != 0
      && info.flags & (GUI_INMENUMODE | GUI_SYSTEMMENUMODE | GUI_POPUPMENUMODE) != 0
  }

  unsafe fn known_text_input(self) -> bool {
    is_native_editor(&class(self.edit))
  }
}

fn is_native_editor(name: &str) -> bool {
  let name = name.to_ascii_lowercase();
  name == "edit"
    || name.starts_with("richedit")
    || name == "scintilla"
    || name.starts_with("windowsforms10.edit.")
}
unsafe fn class(hwnd: usize) -> String {
  let mut out = [0; 128];
  let n = GetClassNameW(hwnd as HWND, out.as_mut_ptr(), out.len() as i32);
  String::from_utf16_lossy(&out[..n.max(0) as usize])
}

struct Layouts {
  raw: Vec<usize>,
  handles: Vec<usize>,
  indices: HashMap<usize, usize>,
  table: KeyTable,
  scan_rows: HashMap<(u32, bool), Vec<Option<char>>>,
  disabled_handles: HashSet<usize>,
  policy_revision: u64,
}

fn physical_scans() -> impl Iterator<Item = u32> {
  (0x02..=0x0d)
    .chain(0x10..=0x1b)
    .chain(0x1e..=0x29)
    .chain(0x2b..=0x35)
    .chain([0x39, 0x56])
}

struct DetectedLayout {
  id: String,
  representative: usize,
  aliases: Vec<usize>,
}

fn signature_id(signature: &[Option<char>]) -> String {
  // Content ID stays stable if Windows reassigns handles. Deduplication compares
  // the full signature independently rather than trusting the digest.
  let digest = signature.iter().fold(0xcbf29ce484222325_u64, |hash, &ch| {
    (hash ^ ch.map_or(0, |ch| u64::from(ch as u32) + 1)).wrapping_mul(0x100000001b3)
  });
  format!("{digest:016x}")
}

unsafe fn scan_layouts(raw: &[usize]) -> Vec<DetectedLayout> {
  let mut result: Vec<DetectedLayout> = Vec::new();
  let mut seen: HashMap<Vec<Option<char>>, usize> = HashMap::new();
  for &hkl in raw {
    let mut signature = Vec::new();
    let mut letters = 0;
    for shift in [false, true] {
      for scan in physical_scans() {
        let vk = MapVirtualKeyExW(scan, 1, hkl as HKL);
        let ch = (vk != 0)
          .then(|| translate(vk, scan, shift, false, hkl))
          .flatten();
        letters += usize::from(!shift && ch.is_some_and(char::is_alphabetic));
        signature.push(ch);
      }
    }
    if letters < 20 {
      continue;
    }
    if let Some(&i) = seen.get(&signature) {
      result[i].aliases.push(hkl);
    } else {
      let id = signature_id(&signature);
      seen.insert(signature, result.len());
      result.push(DetectedLayout {
        id,
        representative: hkl,
        aliases: vec![hkl],
      });
    }
  }
  result
}
unsafe fn translate(vk: u32, scan: u32, shift: bool, caps: bool, hkl: usize) -> Option<char> {
  let mut state = [0; 256];
  state[0x10] = if shift { 0x80 } else { 0 };
  state[0x14] = u8::from(caps);
  state[0x90] = 1;
  let mut out = [0; 8];
  // Flag 4 prevents ToUnicodeEx from changing the keyboard's dead-key state.
  let n = ToUnicodeEx(
    vk,
    scan,
    state.as_ptr(),
    out.as_mut_ptr(),
    out.len() as i32,
    4,
    hkl as HKL,
  );
  (n == 1)
    .then(|| char::from_u32(out[0] as u32))
    .flatten()
    .filter(|c| !c.is_control())
}

fn same_layout_handles(a: &[usize], b: &[usize]) -> bool {
  a.len() == b.len() && a.iter().all(|hkl| b.contains(hkl))
}

impl Layouts {
  unsafe fn raw() -> Vec<usize> {
    let n = GetKeyboardLayoutList(0, null_mut()).max(0);
    let mut list = vec![null_mut(); n as usize];
    let read = GetKeyboardLayoutList(n, list.as_mut_ptr()).max(0);
    list.truncate(read as usize);
    list.into_iter().map(|h| h as usize).collect()
  }
  unsafe fn load(raw: Vec<usize>, disabled: &HashSet<String>, policy_revision: u64) -> Self {
    let mut indices = HashMap::new();
    let mut handles = Vec::new();
    let mut disabled_handles = HashSet::new();
    let detected = scan_layouts(&raw);
    let total = detected.len();
    for layout in detected {
      if !layout_enabled(total, disabled, &layout.id) {
        disabled_handles.extend(layout.aliases);
        continue;
      }
      let index = handles.len();
      handles.push(layout.representative);
      indices.extend(layout.aliases.into_iter().map(|hkl| (hkl, index)));
    }
    let mut out = Self {
      raw,
      table: KeyTable::new(handles.len()),
      scan_rows: HashMap::new(),
      handles,
      indices,
      disabled_handles,
      policy_revision,
    };
    if let Some(&first) = out.handles.first() {
      for shift in [false, true] {
        for scan in physical_scans() {
          let vk = MapVirtualKeyExW(scan, 1, first as HKL);
          let row = out.row(scan, vk, shift);
          if row.iter().any(Option::is_some) {
            out.table.add_row(row.clone());
            out.scan_rows.insert((scan, shift), row);
          }
        }
      }
    }
    out
  }
  unsafe fn row(&self, scan: u32, hint: u32, shift: bool) -> Vec<Option<char>> {
    self
      .handles
      .iter()
      .map(|&hkl| {
        let vk = if (0x60..=0x6f).contains(&hint) {
          hint
        } else {
          MapVirtualKeyExW(scan, 1, hkl as HKL)
        };
        let mut value = translate(vk, scan, shift, false, hkl);
        if shift && value.is_some_and(|c| c.is_ascii_alphabetic()) {
          if let Some(plain) =
            translate(vk, scan, false, false, hkl).filter(|c| !c.is_ascii_alphabetic())
          {
            value = Some(plain);
          }
        }
        value
      })
      .collect()
  }
}

pub struct SingleInstance(HANDLE);
impl SingleInstance {
  pub fn acquire() -> io::Result<Option<Self>> {
    unsafe {
      let name = wide("Local\\Mistypo.SingleInstance");
      let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
      if mutex.is_null() {
        return Err(io::Error::last_os_error());
      }
      if GetLastError() == ERROR_ALREADY_EXISTS {
        CloseHandle(mutex);
        return Ok(None);
      }
      Ok(Some(Self(mutex)))
    }
  }
}
impl Drop for SingleInstance {
  fn drop(&mut self) {
    unsafe {
      CloseHandle(self.0);
    }
  }
}

struct Job {
  focus: Focus,
  generation: u64,
  action: Action,
  use_recent: bool,
  layouts: Arc<Layouts>,
}
struct State {
  controls: Arc<Controls>,
  layouts: Arc<Layouts>,
  published_layouts: Arc<Mutex<Arc<Layouts>>>,
  reload: mpsc::SyncSender<()>,
  next_refresh: Instant,
  requested_policy: u64,
  clear_pending: bool,
  buffer: Arc<Mutex<TypedBuffer>>,
  generation: Arc<AtomicU64>,
  jobs: mpsc::SyncSender<Job>,
  job_ready: usize,
  focus: Focus,
  swallowed: [bool; 256],
  pass_through: [bool; 256],
  pending: Option<(Focus, u64, Action)>,
  modifier_tap: Option<(u32, Action, u64, Instant)>,
  capture_tap: Option<(u32, Focus, u64, Instant)>,
}
thread_local! { static HOOK_STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

pub struct Engine {
  thread: Option<thread::JoinHandle<()>>,
  id: u32,
}
impl Engine {
  pub fn start(controls: Arc<Controls>) -> io::Result<Self> {
    let (ready_tx, ready_rx) = mpsc::sync_channel(0);
    let thread = thread::spawn(move || unsafe {
      let buffer = Arc::new(Mutex::new(TypedBuffer::default()));
      let generation = Arc::new(AtomicU64::new(0));
      let (jobs, queue) = mpsc::sync_channel(1);
      let job_ready = CreateEventW(null_mut(), 0, 0, std::ptr::null()) as usize;
      if job_ready == 0 {
        let _ = ready_tx.send(Err(io::Error::last_os_error()));
        return;
      }
      let worker = {
        let controls = controls.clone();
        let buffer = buffer.clone();
        let generation = generation.clone();
        thread::spawn(move || action_loop(queue, job_ready, controls, buffer, generation))
      };
      let revision = controls
        .layout_policy_revision
        .load(std::sync::atomic::Ordering::Acquire);
      let disabled = controls
        .disabled_layouts
        .lock()
        .map(|ids| ids.clone())
        .unwrap_or_default();
      let initial = Arc::new(Layouts::load(Layouts::raw(), &disabled, revision));
      let published_layouts = Arc::new(Mutex::new(initial.clone()));
      let (reload, reload_requests) = mpsc::sync_channel(1);
      let layout_worker = {
        let controls = controls.clone();
        let published = published_layouts.clone();
        thread::spawn(move || reload_layouts(reload_requests, controls, published))
      };
      let mut message: MSG = zeroed();
      PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
      let module = GetModuleHandleW(std::ptr::null());
      let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0);
      let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0);
      let foreground_event = SetWinEventHook(3, 3, null_mut(), Some(focus_event), 0, 0, 0);
      if keyboard.is_null() || mouse.is_null() || foreground_event.is_null() {
        let _ = ready_tx.send(Err(io::Error::last_os_error()));
        drop(jobs);
        drop(reload);
      } else {
        HOOK_STATE.with(|s| {
          *s.borrow_mut() = Some(State {
            controls,
            layouts: initial,
            published_layouts,
            reload,
            next_refresh: Instant::now(),
            requested_policy: revision,
            clear_pending: false,
            buffer,
            generation,
            jobs,
            job_ready,
            focus: Focus::default(),
            swallowed: [false; 256],
            pass_through: [false; 256],
            pending: None,
            modifier_tap: None,
            capture_tap: None,
          })
        });
        let _ = ready_tx.send(Ok(GetCurrentThreadId()));
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
          if message.message == ACTION {
            HOOK_STATE.with(|s| {
              if let Some(state) = s.borrow_mut().as_mut() {
                state.queue();
              }
            });
          } else {
            TranslateMessage(&message);
            DispatchMessageW(&message);
          }
        }
        HOOK_STATE.with(|s| {
          s.take();
        });
      }
      if !keyboard.is_null() {
        UnhookWindowsHookEx(keyboard);
      }
      if !mouse.is_null() {
        UnhookWindowsHookEx(mouse);
      }
      if !foreground_event.is_null() {
        UnhookWinEvent(foreground_event);
      }
      // Dropping the hook state closes the job queue; wake the worker to see it.
      SetEvent(job_ready as HANDLE);
      let _ = worker.join();
      CloseHandle(job_ready as HANDLE);
      let _ = layout_worker.join();
    });
    let id = ready_rx.recv().map_err(io::Error::other)??;
    Ok(Self {
      thread: Some(thread),
      id,
    })
  }
}
impl Drop for Engine {
  fn drop(&mut self) {
    unsafe {
      PostThreadMessageW(self.id, WM_QUIT, 0, 0);
    }
    if let Some(thread) = self.thread.take() {
      let _ = thread.join();
    }
  }
}

unsafe fn reload_layouts(
  requests: mpsc::Receiver<()>,
  controls: Arc<Controls>,
  published: Arc<Mutex<Arc<Layouts>>>,
) {
  while requests.recv().is_ok() {
    let raw = Layouts::raw();
    let revision = controls
      .layout_policy_revision
      .load(std::sync::atomic::Ordering::Acquire);
    let changed = published.lock().is_ok_and(|current| {
      !same_layout_handles(&raw, &current.raw) || revision != current.policy_revision
    });
    if !changed {
      continue;
    }
    let Ok(ids) = controls.disabled_layouts.lock().map(|ids| ids.clone()) else {
      continue;
    };
    let next = Arc::new(Layouts::load(raw, &ids, revision));
    if let Ok(mut current) = published.lock() {
      *current = next;
    }
  }
}

unsafe extern "system" fn focus_event(
  _: HWINEVENTHOOK,
  _: u32,
  _: HWND,
  _: i32,
  _: i32,
  _: u32,
  _: u32,
) {
  forget();
}
fn forget() {
  HOOK_STATE.with(|s| {
    if let Ok(mut inner) = s.try_borrow_mut() {
      if let Some(state) = inner.as_mut() {
        state.forget();
      }
    }
  });
}
unsafe extern "system" fn mouse(code: i32, msg: WPARAM, lparam: LPARAM) -> LRESULT {
  if code >= 0
    && matches!(
      msg as u32,
      WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
    )
  {
    forget();
  }
  CallNextHookEx(null_mut(), code, msg, lparam)
}
unsafe extern "system" fn keyboard(code: i32, msg: WPARAM, lparam: LPARAM) -> LRESULT {
  if code >= 0 && lparam != 0 {
    let key = &*(lparam as *const KBDLLHOOKSTRUCT);
    if key.dwExtraInfo != MARKER && key.flags & 0x10 == 0 {
      let handled = HOOK_STATE.with(|s| {
        s.try_borrow_mut()
          .ok()
          .and_then(|mut s| {
            s.as_mut()
              .map(|s| s.key(key, matches!(msg as u32, WM_KEYDOWN | WM_SYSKEYDOWN)))
          })
          .unwrap_or(false)
      });
      if handled {
        return 1;
      }
    }
  }
  CallNextHookEx(null_mut(), code, msg, lparam)
}
unsafe fn down(vk: i32) -> bool {
  GetAsyncKeyState(vk) < 0
}
unsafe fn modifiers() -> u32 {
  let mut flags = 0;
  if down(0x11) {
    flags |= CTRL;
  }
  if down(0x12) {
    flags |= ALT;
  }
  if down(0x10) {
    flags |= SHIFT;
  }
  if down(0x5b) || down(0x5c) {
    flags |= WIN;
  }
  flags
}

unsafe fn wait_for_modifiers(valid: &impl Fn() -> bool) -> bool {
  let until = Instant::now() + Duration::from_millis(1200);
  while valid() {
    if modifiers() == 0 {
      return true;
    }
    if Instant::now() >= until {
      break;
    }
    thread::sleep(Duration::from_millis(10));
  }
  false
}

impl State {
  fn forget(&mut self) {
    self.generation.fetch_add(1, Relaxed);
    self.clear_pending = true;
    self.update_recent(|_| {});
  }
  fn update_recent(&mut self, update: impl FnOnce(&mut TypedBuffer)) {
    if let Ok(mut recent) = self.buffer.try_lock() {
      if self.clear_pending {
        recent.clear();
        self.clear_pending = false;
      }
      update(&mut recent);
    } else {
      // A worker is finishing a correction; don't block the global hook or
      // append to an incomplete history after a skipped real key.
      self.clear_pending = true;
    }
  }
  fn cached_layouts(&mut self) {
    let next = self
      .published_layouts
      .try_lock()
      .ok()
      .and_then(|published| (!Arc::ptr_eq(&published, &self.layouts)).then(|| published.clone()));
    if let Some(next) = next {
      self.forget();
      self.layouts = next;
    }
    if self.layouts.policy_revision
      != self
        .controls
        .layout_policy_revision
        .load(std::sync::atomic::Ordering::Acquire)
    {
      self.request_layout_refresh();
    }
  }
  fn request_layout_refresh(&mut self) {
    let now = Instant::now();
    let revision = self
      .controls
      .layout_policy_revision
      .load(std::sync::atomic::Ordering::Acquire);
    if revision != self.requested_policy || now >= self.next_refresh {
      // A policy change bypasses the normal discovery throttle. A full queue
      // already has a refresh pending, and the worker reads the latest policy.
      let _ = self.reload.try_send(());
      self.requested_policy = revision;
      self.next_refresh = now + Duration::from_millis(250);
    }
  }
  unsafe fn set_focus(&mut self) -> bool {
    let focus = Focus::current();
    if focus != self.focus {
      self.forget();
      self.focus = focus;
    }
    if focus.protected() {
      self.forget();
      return false;
    }
    true
  }
  unsafe fn capture(&mut self, vk: u32, pressed: bool) -> bool {
    self.modifier_tap = None;
    if !self.set_focus() || !self.controls.capture_target(self.focus) {
      self.capture_tap = None;
      self.forget();
      return false;
    }
    let flags = modifiers();
    let flag = modifier_for(vk);
    if flag != 0 {
      if pressed && flags == 0 {
        self.capture_tap = Some((
          vk,
          self.focus,
          self.generation.load(Relaxed),
          Instant::now(),
        ));
      } else if !pressed {
        if let Some((key, focus, generation, when)) = self.capture_tap.take() {
          if key == vk
            && focus == self.focus
            && generation == self.generation.load(Relaxed)
            && flags & !flag == 0
            && when.elapsed() <= Duration::from_secs(2)
          {
            if let Some(binding) = Binding::new(vk, 0) {
              self.controls.capture_binding(focus, binding);
            }
          }
        }
      } else {
        self.capture_tap = None;
      }
      return false;
    }
    if !pressed {
      return false;
    }
    self.capture_tap = None;
    self.forget();
    if let Some(binding) = Binding::new(vk, flags) {
      if self.controls.capture_binding(self.focus, binding) {
        self.swallowed[vk as usize] = true;
        return true;
      }
    }
    false
  }

  unsafe fn can_correct_bare_key(&self) -> bool {
    let recent = !self.clear_pending
      && self
        .buffer
        .try_lock()
        .is_ok_and(|buffer| !buffer.is_empty());
    recent
  }
  unsafe fn request(&mut self, action: Action) -> bool {
    self.cached_layouts();
    self.request_layout_refresh();
    if self.layouts.handles.len() < 2
      || self.pending.is_some()
      || self.layouts.disabled_handles.contains(&self.focus.layout())
      || self.layouts.policy_revision
        != self
          .controls
          .layout_policy_revision
          .load(std::sync::atomic::Ordering::Acquire)
    {
      return false;
    }
    if PostThreadMessageW(GetCurrentThreadId(), ACTION, 0, 0) == 0 {
      return false;
    }
    self.pending = Some((self.focus, self.generation.load(Relaxed), action));
    true
  }

  unsafe fn key(&mut self, k: &KBDLLHOOKSTRUCT, pressed: bool) -> bool {
    let vk = k.vkCode;
    let Some(swallowed) = self.swallowed.get_mut(vk as usize) else {
      return false;
    };
    if *swallowed {
      if !pressed {
        *swallowed = false;
      }
      return true;
    }
    if !pressed {
      self.pass_through[vk as usize] = false;
      if modifier_for(vk) == 0 {
        return false;
      }
    }
    self.cached_layouts();
    if self.controls.capturing.load(Relaxed) {
      return self.capture(vk, pressed);
    }
    self.capture_tap = None;
    if !self.controls.active() || !self.set_focus() {
      self.modifier_tap = None;
      self.forget();
      return false;
    }
    let flags = modifiers();
    let flag = modifier_for(vk);
    if flag != 0 {
      if pressed && flags == 0 {
        if let Some(action) = self.controls.action(vk, 0) {
          self.modifier_tap = Some((vk, action, self.generation.load(Relaxed), Instant::now()));
        }
      } else if !pressed {
        if let Some((key, action, generation, when)) = self.modifier_tap.take() {
          if key == vk
            && generation == self.generation.load(Relaxed)
            && flags & !flag == 0
            && when.elapsed() <= Duration::from_millis(500)
          {
            self.request(action);
          }
        }
      } else {
        self.modifier_tap = None;
      }
      return false; // Preserve OS behavior and allow the modifier to participate in normal chords.
    }
    if !pressed {
      return false;
    }
    self.modifier_tap = None;
    if let Some(action) = self.controls.action(vk, flags) {
      let binding = self.controls.binding(action);
      let can_swallow = !self.pass_through[vk as usize]
        && (!binding.is_bare_typing_key() || self.can_correct_bare_key());
      if can_swallow && self.request(action) {
        self.swallowed[vk as usize] = true;
        return true;
      }
      if binding.is_bare_typing_key() {
        // If this press was delivered, all of its repeats must be delivered
        // too; the first repeated letter mustn't correct the first keydown.
        self.pass_through[vk as usize] = true;
      }
    }
    let ctrl = flags & CTRL != 0;
    let alt = flags & ALT != 0;
    let shift = flags & SHIFT != 0;
    let win = flags & WIN != 0;
    if matches!(vk, 0x10..=0x12 | 0xa0..=0xa5 | 0x5b | 0x5c | 0x14 | 0x90 | 0x91 | 0xad..=0xb3 | 0x2c)
      || (win && vk == 0x20)
    {
      return false;
    }
    self.generation.fetch_add(1, Relaxed);
    if ctrl
      || alt
      || win
      || matches!(vk, 0x09 | 0x0d | 0x1b | 0x21..=0x28 | 0x2d | 0x2e | 0x5d | 0x70..=0x87 | 0xe7)
    {
      self.forget();
      return false;
    }
    if vk == 0x08 {
      self.update_recent(TypedBuffer::backspace);
      return false;
    }
    let hkl = self.focus.layout();
    if !self.layouts.indices.contains_key(&hkl) && !self.layouts.disabled_handles.contains(&hkl) {
      self.cached_layouts();
      self.request_layout_refresh();
    }
    let Some(&language) = self.layouts.indices.get(&hkl) else {
      self.forget();
      return false;
    };
    let Some(ch) = translate(vk, k.scanCode, shift, GetKeyState(0x14) & 1 != 0, hkl) else {
      self.forget();
      return false;
    };
    let mut row = self
      .layouts
      .scan_rows
      .get(&(k.scanCode, shift))
      .filter(|_| !(0x60..=0x6f).contains(&vk))
      .cloned()
      .unwrap_or_else(|| self.layouts.row(k.scanCode, vk, shift));
    row[language] = Some(ch);
    self.update_recent(|b| b.push(row, language));
    false
  }
  unsafe fn queue(&mut self) {
    let Some((focus, generation, action)) = self.pending.take() else {
      return;
    };
    if !self.controls.active() || !self.set_focus() {
      return;
    }
    self.cached_layouts();
    self.request_layout_refresh();
    if self.layouts.handles.len() < 2
      || self.focus != focus
      || self.generation.load(Relaxed) != generation
    {
      return;
    }

    if self
      .jobs
      .try_send(Job {
        focus: self.focus,
        generation: self.generation.load(Relaxed),
        action,
        use_recent: !self.clear_pending,
        layouts: self.layouts.clone(),
      })
      .is_err()
    {
      self.forget();
    } else {
      SetEvent(self.job_ready as HANDLE);
    }
  }
}

fn wide(text: &str) -> Vec<u16> {
  text.encode_utf16().chain([0]).collect()
}

unsafe fn input(vk: u16, scan: u16, flags: u32) -> INPUT {
  INPUT {
    r#type: INPUT_KEYBOARD,
    Anonymous: INPUT_0 {
      ki: KEYBDINPUT {
        wVk: vk,
        wScan: scan,
        dwFlags: flags,
        time: 0,
        dwExtraInfo: MARKER,
      },
    },
  }
}
unsafe fn send(keys: &[INPUT]) -> bool {
  keys.is_empty()
    || SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) == keys.len() as u32
}
unsafe fn chord_inputs(vk: u16) -> [INPUT; 4] {
  [
    input(0x11, 0x1d, 0),
    input(vk, 0, 0),
    input(vk, 0, KEYEVENTF_KEYUP),
    input(0x11, 0x1d, KEYEVENTF_KEYUP),
  ]
}
unsafe fn replace(backspaces: usize, text: &str) -> bool {
  let mut keys = Vec::with_capacity(2 * (backspaces + text.len()));
  for _ in 0..backspaces {
    keys.extend([input(8, 0, 0), input(8, 0, KEYEVENTF_KEYUP)]);
  }
  for unit in text.encode_utf16() {
    keys.extend([
      input(0, unit, KEYEVENTF_UNICODE),
      input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
    ]);
  }
  send(&keys)
}
unsafe fn line_inputs() -> [INPUT; 6] {
  [
    input(0x24, 0x47, KEYEVENTF_EXTENDEDKEY),
    input(0x24, 0x47, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
    input(0x10, 0x2a, 0),
    input(0x23, 0x4f, KEYEVENTF_EXTENDEDKEY),
    input(0x23, 0x4f, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
    input(0x10, 0x2a, KEYEVENTF_KEYUP),
  ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopySource {
  Existing,
  VerifiedSelection,
  Line,
}

// Windows can send synchronous clipboard-owner messages while another app
// takes ownership. The correction worker must service them while waiting.
unsafe fn pump_messages() -> bool {
  let mut msg: MSG = zeroed();
  for _ in 0..32 {
    if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
      break;
    }
    if msg.message == WM_QUIT {
      PostQuitMessage(msg.wParam as i32);
      return false;
    }
    TranslateMessage(&msg);
    DispatchMessageW(&msg);
  }
  true
}

unsafe fn pump_clipboard_wait(duration: Duration) {
  let until = Instant::now() + duration;
  while pump_messages() {
    let remaining = until.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
      return;
    }
    MsgWaitForMultipleObjectsEx(
      0,
      std::ptr::null(),
      remaining.as_millis().clamp(1, u32::MAX as u128) as u32,
      QS_ALLINPUT,
      MWMO_INPUTAVAILABLE,
    );
  }
}

unsafe fn wait_for_job<T>(queue: &mpsc::Receiver<T>, ready: HANDLE) -> Option<T> {
  while pump_messages() {
    match queue.try_recv() {
      Ok(job) => return Some(job),
      Err(mpsc::TryRecvError::Disconnected) => break,
      Err(mpsc::TryRecvError::Empty) => {}
    }
    // Idle clipboard owners still have to answer synchronously when another
    // application copies text. Wait for either a job or a window message.
    if MsgWaitForMultipleObjectsEx(1, &ready, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
      == WAIT_FAILED
    {
      break;
    }
  }
  None
}

fn clipboard_is_ours(current: u32, ours: Option<u32>) -> bool {
  ours == Some(current)
}

fn published_sequence(owns_clipboard: bool, sequence: u32, rechecked: u32) -> Option<u32> {
  (owns_clipboard && sequence != 0 && sequence == rechecked).then_some(sequence)
}

fn should_paste(text: &str) -> bool {
  // Keep short single-line corrections on SendInput without writes to the clipboard.
  // For long selected text, paste is one edit rather than hundreds of key events.
  const LIMIT: usize = 256;
  text.contains(['\r', '\n', '\t'])
    || (text.len() >= LIMIT && text.encode_utf16().nth(LIMIT - 1).is_some())
}

fn supports_sync_paste(class_name: &str) -> bool {
  let name = class_name.to_ascii_lowercase();
  name == "edit" || name.starts_with("richedit") || name.starts_with("windowsforms10.edit.")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionState {
  Empty,
  Existing,
  Unknown,
}

fn packed_selection(range: u32) -> SelectionState {
  if range == u32::MAX {
    SelectionState::Unknown
  } else if range & 0xffff == range >> 16 {
    SelectionState::Empty
  } else {
    SelectionState::Existing
  }
}

unsafe fn native_selection(focus: Focus, valid: &impl Fn() -> bool) -> SelectionState {
  if !supports_sync_paste(&class(focus.edit)) || !valid() {
    return SelectionState::Unknown;
  }
  // EM_GETSEL with no pointer args reports endpoints below 64 KiB. Unknown
  // positions never count as proof that a selection is empty.
  let mut range = 0;
  if SendMessageTimeoutW(
    focus.edit as HWND,
    0x00b0,
    0,
    0,
    SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
    75,
    &mut range,
  ) != 0
  {
    packed_selection(range as u32)
  } else {
    SelectionState::Unknown
  }
}

fn scoped_edit_role(native_edit: bool, role: &str) -> bool {
  native_edit || matches!(role.trim(), "textbox" | "searchbox")
}
struct Clipboard;
impl Clipboard {
  unsafe fn open(owner: HWND) -> Option<Self> {
    (OpenClipboard(owner) != 0).then_some(Self)
  }
  unsafe fn data(format: u32, cap: usize) -> Option<Vec<u8>> {
    let handle = GetClipboardData(format);
    if handle.is_null() {
      return None;
    }
    let len = GlobalSize(handle);
    if len == 0 || len > cap {
      return None;
    }
    let ptr = GlobalLock(handle);
    if ptr.is_null() {
      return None;
    }
    let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len).to_vec();
    GlobalUnlock(handle);
    Some(bytes)
  }
  unsafe fn put(format: u32, data: &[u8]) -> bool {
    let handle = GlobalAlloc(GMEM_MOVEABLE, data.len());
    if handle.is_null() {
      return false;
    }
    let ptr = GlobalLock(handle);
    if !ptr.is_null() {
      std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
      GlobalUnlock(handle);
      if !SetClipboardData(format, handle).is_null() {
        return true;
      }
    }
    GlobalFree(handle);
    false
  }
}
impl Drop for Clipboard {
  fn drop(&mut self) {
    unsafe {
      CloseClipboard();
    }
  }
}

struct ClipBackup {
  owner: HWND,
  formats: Vec<(u32, Vec<u8>)>,
  original: u32,
  ours: Option<u32>,
}
impl ClipBackup {
  unsafe fn capture(owner: HWND) -> Option<Self> {
    let _clip = Clipboard::open(owner)?;
    let mut formats = Vec::new();
    let mut budget = CLIP_LIMIT;
    let mut format = 0;
    loop {
      SetLastError(0);
      format = EnumClipboardFormats(format);
      if format == 0 {
        if GetLastError() != 0 {
          return None;
        }
        break;
      }
      // Formats with non-memory handles cannot be safely replayed. Abort before copying.
      if matches!(format, 2 | 3 | 9 | 14 | 0x80..=0x8e | 0x200..=0x3ff) {
        return None;
      }
      let bytes = Clipboard::data(format, budget)?;
      budget -= bytes.len();
      formats.push((format, bytes));
    }
    Some(Self {
      owner,
      formats,
      original: GetClipboardSequenceNumber(),
      ours: None,
    })
  }
  unsafe fn copy(
    &mut self,
    focus: Focus,
    source: CopySource,
    valid: &impl Fn() -> bool,
  ) -> Option<String> {
    let before = self.ours.unwrap_or(self.original);
    if !valid() || GetClipboardSequenceNumber() != before {
      return None;
    }
    if source == CopySource::Line {
      if !send(&line_inputs()) {
        return None;
      }
      // Custom editors can apply Home/Shift+End asynchronously.
      pump_clipboard_wait(Duration::from_millis(35));
    }
    if !valid() || GetClipboardSequenceNumber() != before || !send(&chord_inputs(b'C' as u16)) {
      return None;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(400) {
      if !valid() {
        return None;
      }
      let seq = GetClipboardSequenceNumber();
      if seq != before {
        let Some(_clip) = Clipboard::open(self.owner) else {
          pump_clipboard_wait(Duration::from_millis(10));
          continue;
        };
        if GetClipboardSequenceNumber() != seq {
          return None;
        }
        let mut clip_pid = 0;
        let mut app_pid = 0;
        GetWindowThreadProcessId(GetClipboardOwner(), &mut clip_pid);
        GetWindowThreadProcessId(focus.top as HWND, &mut app_pid);
        if clip_pid == 0 || clip_pid != app_pid {
          return None;
        }
        self.ours = Some(seq);
        let custom =
          RegisterClipboardFormatW(wide("Chromium Web Custom MIME Data Format").as_ptr());
        let decode = |bytes: Vec<u8>| {
          String::from_utf16_lossy(
            &bytes
              .chunks_exact(2)
              .map(|b| u16::from_le_bytes([b[0], b[1]]))
              .collect::<Vec<_>>(),
          )
        };
        if custom != 0
          && Clipboard::data(custom, CLIP_LIMIT)
            .is_some_and(|bytes| decode(bytes).contains("\"isFromEmptySelection\":true"))
        {
          return None;
        }
        let mut text = decode(Clipboard::data(UNICODE_TEXT, CLIP_LIMIT)?);
        if let Some(end) = text.find('\0') {
          text.truncate(end);
        }
        let stripped = text.trim_end_matches(['\r', '\n']);
        // Some editors copy the current line (including its newline) when no
        // selection exists. Reject that ambiguous copy only on the blind probe.
        let implicit_line = source == CopySource::Existing
          && !stripped.is_empty()
          && stripped.len() != text.len()
          && !stripped.contains(['\r', '\n']);
        return (!text.is_empty() && !implicit_line).then_some(text);
      }
      pump_clipboard_wait(Duration::from_millis(10));
    }
    None
  }
  unsafe fn paste(&mut self, text: &str, target: Focus, valid: &impl Fn() -> bool) -> bool {
    if !valid() {
      return false;
    }
    let written = {
      let Some(_clip) = Clipboard::open(self.owner) else {
        return false;
      };
      if !clipboard_is_ours(GetClipboardSequenceNumber(), self.ours) || EmptyClipboard() == 0 {
        return false;
      }
      let units = wide(text);
      let bytes =
        std::slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * size_of::<u16>());
      let written = Clipboard::put(UNICODE_TEXT, bytes);
      self.ours = Some(GetClipboardSequenceNumber());
      written
    };
    // CloseClipboard can synthesize additional text formats and advance the
    // sequence. Use the published value, but only if our window still owns
    // that exact clipboard generation. A concurrent copy stays untouched.
    let sequence = GetClipboardSequenceNumber();
    let Some(sequence) = published_sequence(
      GetClipboardOwner() == self.owner,
      sequence,
      GetClipboardSequenceNumber(),
    ) else {
      return false;
    };
    self.ours = Some(sequence);
    if !written || !valid() || !clipboard_is_ours(GetClipboardSequenceNumber(), self.ours) {
      return false;
    }
    let synchronous = supports_sync_paste(&class(target.edit));
    if !valid() || !clipboard_is_ours(GetClipboardSequenceNumber(), self.ours) {
      return false;
    }
    if synchronous {
      // Stock edit controls read the clipboard before WM_PASTE returns.
      let mut result = 0;
      return SendMessageTimeoutW(
        target.edit as HWND,
        WM_PASTE,
        0,
        0,
        SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
        500,
        &mut result,
      ) != 0;
    }
    if !send(&chord_inputs(b'V' as u16)) {
      return false;
    }
    // Browser and custom editors consume Ctrl+V asynchronously.
    pump_clipboard_wait(Duration::from_millis(500));
    true
  }
}
impl Drop for ClipBackup {
  fn drop(&mut self) {
    unsafe {
      if self.ours.is_none() {
        return;
      }
      for _ in 0..5 {
        if let Some(_clip) = Clipboard::open(self.owner) {
          if clipboard_is_ours(GetClipboardSequenceNumber(), self.ours) && EmptyClipboard() != 0 {
            for (format, bytes) in &self.formats {
              Clipboard::put(*format, bytes);
            }
          }
          return;
        }
        pump_clipboard_wait(Duration::from_millis(30));
      }
    }
  }
}

// UI Automation is used only on the action worker, never on the keyboard hook.
struct Automation(windows::Win32::UI::Accessibility::IUIAutomation2);

#[derive(Default)]
struct ComApartment(bool);
impl ComApartment {
  unsafe fn initialize() -> Self {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    Self(CoInitializeEx(None, COINIT_MULTITHREADED).is_ok())
  }
}
impl Drop for ComApartment {
  fn drop(&mut self) {
    if self.0 {
      unsafe {
        windows::Win32::System::Com::CoUninitialize();
      }
    }
  }
}

enum AccessibleEdit {
  None,
  Protected,
  Writable(windows::Win32::UI::Accessibility::IUIAutomationElement),
}

impl Automation {
  unsafe fn new() -> Option<Self> {
    use windows::Win32::{
      System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
      UI::Accessibility::{CUIAutomation8, IUIAutomation2},
    };
    let client: IUIAutomation2 =
      CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
    client.SetConnectionTimeout(250).ok()?;
    client.SetTransactionTimeout(350).ok()?;
    Some(Self(client))
  }

  unsafe fn edit(&self, target: Focus) -> AccessibleEdit {
    use windows::Win32::{
      System::Variant::{VT_BOOL, VariantClear, VariantToBoolean},
      UI::Accessibility::{
        IUIAutomationTextPattern, IUIAutomationValuePattern, UIA_DocumentControlTypeId,
        UIA_EditControlTypeId, UIA_IsReadOnlyAttributeId, UIA_TextPatternId, UIA_ValuePatternId,
      },
    };
    let Ok(element) = self.0.GetFocusedElement() else {
      return AccessibleEdit::None;
    };
    let mut target_pid = 0;
    GetWindowThreadProcessId(target.top as HWND, &mut target_pid);
    if target_pid == 0
      || element.CurrentProcessId().ok() != Some(target_pid as i32)
      || !element.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool())
    {
      return AccessibleEdit::None;
    }
    if !element.CurrentIsPassword().is_ok_and(|v| !v.as_bool()) {
      return AccessibleEdit::Protected;
    }
    let role = element
      .CurrentAriaRole()
      .map(|role| String::from_utf16_lossy(&role))
      .unwrap_or_default();
    let Ok(control_type) = element.CurrentControlType() else {
      return AccessibleEdit::None;
    };
    if control_type == UIA_DocumentControlTypeId
      || !scoped_edit_role(control_type == UIA_EditControlTypeId, &role)
    {
      return AccessibleEdit::None; // Never expand a selection over a document/page root.
    }
    if !element.CurrentIsEnabled().is_ok_and(|v| v.as_bool()) {
      return AccessibleEdit::Protected;
    }
    if let Ok(value) = element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
    {
      if value.CurrentIsReadOnly().is_ok_and(|v| !v.as_bool()) {
        return AccessibleEdit::Writable(element);
      }
      return AccessibleEdit::Protected;
    }
    // Modern contenteditable controls can expose a TextPattern without a
    // ValuePattern. Require an explicitly writable range, not an absent attribute.
    let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
    else {
      return AccessibleEdit::Protected;
    };
    let Ok(range) = pattern.DocumentRange() else {
      return AccessibleEdit::Protected;
    };
    let Ok(mut attribute) = range.GetAttributeValue(UIA_IsReadOnlyAttributeId) else {
      return AccessibleEdit::Protected;
    };
    let writable = attribute.Anonymous.Anonymous.vt == VT_BOOL
      && VariantToBoolean(&attribute).is_ok_and(|v| !v.as_bool());
    let _ = VariantClear(&mut attribute);
    if writable {
      AccessibleEdit::Writable(element)
    } else {
      AccessibleEdit::Protected
    }
  }

  unsafe fn selection(
    &self,
    element: &windows::Win32::UI::Accessibility::IUIAutomationElement,
  ) -> SelectionState {
    use windows::Win32::UI::Accessibility::{
      IUIAutomationTextPattern, SupportedTextSelection_None, TextPatternRangeEndpoint_End,
      TextPatternRangeEndpoint_Start, UIA_TextPatternId,
    };
    let query = || -> windows::core::Result<SelectionState> {
      let pattern: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId)?;
      if pattern.SupportedTextSelection()? == SupportedTextSelection_None {
        return Ok(SelectionState::Unknown);
      }
      let ranges = pattern.GetSelection()?;
      let count = ranges.Length()?;
      if !(0..=16).contains(&count) {
        return Ok(SelectionState::Unknown);
      }
      for i in 0..count {
        let range = ranges.GetElement(i)?;
        if range.CompareEndpoints(
          TextPatternRangeEndpoint_Start,
          &range,
          TextPatternRangeEndpoint_End,
        )? != 0
        {
          return Ok(SelectionState::Existing);
        }
      }
      Ok(SelectionState::Empty)
    };
    query().unwrap_or(SelectionState::Unknown)
  }

  unsafe fn same_focus(
    &self,
    element: &windows::Win32::UI::Accessibility::IUIAutomationElement,
    target: Focus,
  ) -> bool {
    let AccessibleEdit::Writable(current) = self.edit(target) else {
      return false;
    };
    self
      .0
      .CompareElements(element, &current)
      .is_ok_and(|v| v.as_bool())
  }
}

fn windows_search_image(path: &str, system_root: &str) -> bool {
  let path = path.to_ascii_lowercase();
  let root = system_root
    .trim_end_matches(['\\', '/'])
    .to_ascii_lowercase();
  let program = path.rsplit('\\').next().unwrap_or("");
  path.starts_with(&format!(r"{root}\systemapps\"))
    && matches!(
      program,
      "searchhost.exe" | "searchapp.exe" | "searchui.exe" | "startmenuexperiencehost.exe"
    )
}

unsafe fn system_search_target(target: Focus) -> bool {
  if !matches!(
    class(target.top).as_str(),
    "Windows.UI.Core.CoreWindow" | "ApplicationFrameWindow" | "XamlExplorerHostIslandWindow"
  ) {
    return false;
  }
  let Some(root) = std::env::var_os("SystemRoot") else {
    return false;
  };
  for handle in [target.edit, target.top] {
    let mut pid = 0;
    GetWindowThreadProcessId(handle as HWND, &mut pid);
    if pid == 0 {
      continue;
    }
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process.is_null() {
      continue;
    }
    let mut path = [0; 1024];
    let mut size = path.len() as u32;
    let found = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0;
    CloseHandle(process);
    if found
      && windows_search_image(
        &String::from_utf16_lossy(&path[..size as usize]),
        &root.to_string_lossy(),
      )
    {
      return true;
    }
  }
  false
}

fn single_search_query(value: &str) -> bool {
  !value.is_empty() && value.len() <= 8192 && !value.contains(['\r', '\n', '\0'])
}

unsafe fn correct_scoped_value(
  client: &Automation,
  element: &windows::Win32::UI::Accessibility::IUIAutomationElement,
  job: &Job,
  preferred: usize,
  previous: Option<&(Focus, String, usize)>,
  valid: &impl Fn() -> bool,
) -> Option<(String, usize)> {
  use windows::Win32::UI::Accessibility::{IUIAutomationValuePattern, UIA_ValuePatternId};
  if !valid() {
    return None;
  }
  let selection = client.selection(element);
  if selection != SelectionState::Empty {
    return None;
  }
  let pattern: IUIAutomationValuePattern = element.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
  let original = String::from_utf16_lossy(&*pattern.CurrentValue().ok()?);
  if !single_search_query(&original) {
    return None;
  }
  let source = previous
    .filter(|(focus, text, _)| *focus == job.focus && *text == original)
    .map(|(_, _, language)| *language)
    .unwrap_or_else(|| job.layouts.table.detect(&original, preferred));
  let next = (source + 1) % job.layouts.handles.len();
  let result = job.layouts.table.convert(&original, source, next);
  if !valid()
    || !client.same_focus(element, job.focus)
    || client.selection(element) != SelectionState::Empty
    || String::from_utf16_lossy(&*pattern.CurrentValue().ok()?) != original
    || !valid()
  {
    return None;
  }
  if result != original {
    pattern
      .SetValue(&windows::core::BSTR::from(result.as_str()))
      .ok()?;
  }
  Some((result, next))
}
const NATIVE_EDIT_LIMIT: usize = 32 * 1024;
const EM_GETSEL_NATIVE: u32 = 0x00b0;
const EM_SETSEL_NATIVE: u32 = 0x00b1;
const EM_REPLACESEL_NATIVE: u32 = 0x00c2;

unsafe fn edit_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<usize> {
  let mut answer = 0;
  (SendMessageTimeoutW(
    hwnd,
    msg,
    wp,
    lp,
    SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
    65,
    &mut answer,
  ) != 0)
    .then_some(answer)
}

unsafe fn direct_native_editor(hwnd: HWND) -> bool {
  if hwnd.is_null()
    || IsWindowUnicode(hwnd) == 0
    || IsWindowEnabled(hwnd) == 0
    || !supports_sync_paste(&class(hwnd as usize))
  {
    return false;
  }
  let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
  if style & (ES_PASSWORD as u32 | ES_READONLY as u32) != 0 {
    return false;
  }
  let mut target_pid = 0;
  let target_thread = GetWindowThreadProcessId(hwnd, &mut target_pid);
  // System messages below WM_USER are marshalled across processes. Reject a
  // different thread in our own process, where a timed-out HWND could otherwise
  // still hold pointers to our temporary WM_GETTEXT / EM_REPLACESEL buffers.
  target_thread != 0
    && (target_pid != GetCurrentProcessId() || target_thread == GetCurrentThreadId())
}

unsafe fn native_edit_text(hwnd: HWND) -> Option<Vec<u16>> {
  let length = edit_message(hwnd, WM_GETTEXTLENGTH, 0, 0)?;
  if length == 0 {
    return Some(Vec::new());
  }
  if length > NATIVE_EDIT_LIMIT {
    return None;
  }
  let mut text = vec![0u16; length * 2 + 1];
  let copied = edit_message(hwnd, WM_GETTEXT, text.len(), text.as_mut_ptr() as isize)?;
  // RichEdit may expand paragraph breaks while copying text. Recheck the
  // resulting snapshot before editing rather than treating the estimate as exact.
  if copied == 0 || copied > NATIVE_EDIT_LIMIT || text.get(copied) != Some(&0) {
    return None;
  }
  text.truncate(copied);
  Some(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NativeSpan {
  start: usize,
  end: usize,
  raw_start: usize,
  raw_end: usize,
}

// RichEdit counts CRLF as one paragraph break in selection positions,
// even when WM_GETTEXT exposes it as two UTF-16 code units.
fn native_correction_span(packed: u32, text: &[u16], rich: bool) -> Option<NativeSpan> {
  if packed == u32::MAX {
    return None;
  }
  let mut offsets = Vec::with_capacity(text.len() + 1);
  let mut i = 0;
  while i < text.len() {
    offsets.push(i);
    i += if rich && text.get(i..i + 2) == Some(&[13, 10]) {
      2
    } else {
      1
    };
  }
  offsets.push(text.len());
  let mut start = (packed & 0xffff) as usize;
  let mut end = (packed >> 16) as usize;
  if start > end || end >= offsets.len() {
    return None;
  }
  if start == end {
    let is_break = |n: usize| matches!(text[offsets[n]], 10 | 13);
    while start > 0 && !is_break(start - 1) {
      start -= 1;
    }
    while end < offsets.len() - 1 && !is_break(end) {
      end += 1;
    }
  }
  Some(NativeSpan {
    start,
    end,
    raw_start: offsets[start],
    raw_end: offsets[end],
  })
}

unsafe fn correct_native_line_or_selection(
  hwnd: HWND,
  valid: &impl Fn() -> bool,
  convert: impl FnOnce(&str) -> (String, usize),
) -> Option<(String, usize)> {
  if !valid() || !direct_native_editor(hwnd) {
    return None;
  }
  let packed = edit_message(hwnd, EM_GETSEL_NATIVE, 0, 0)? as u32;
  let raw = native_edit_text(hwnd)?;
  let rich = class(hwnd as usize)
    .to_ascii_lowercase()
    .starts_with("richedit");
  let span = native_correction_span(packed, &raw, rich)?;
  let original = String::from_utf16(&raw[span.raw_start..span.raw_end]).ok()?;
  if original.is_empty() {
    return Some((original, 0)); // Empty line: do not fall through into an unrelated edit.
  }
  let (result, next) = convert(&original);
  if result == original {
    return Some((result, next));
  }
  let encoded = wide(&result);
  if encoded.len() > NATIVE_EDIT_LIMIT + 1
    || !valid()
    || !direct_native_editor(hwnd)
    || native_edit_text(hwnd)? != raw
    || edit_message(hwnd, EM_GETSEL_NATIVE, 0, 0)? as u32 != packed
    || !valid()
  {
    return None;
  }
  if packed_selection(packed) == SelectionState::Empty {
    edit_message(hwnd, EM_SETSEL_NATIVE, span.start, span.end as isize)?;
    let selected = edit_message(hwnd, EM_GETSEL_NATIVE, 0, 0)? as u32;
    if selected != ((span.end as u32) << 16) | span.start as u32 || !valid() {
      return None;
    }
  }
  // wParam TRUE keeps the edit undoable. A selected range needs no synthetic keys.
  edit_message(hwnd, EM_REPLACESEL_NATIVE, 1, encoded.as_ptr() as isize)?;
  if packed_selection(packed) == SelectionState::Existing && valid() {
    // Keep an intentional block highlighted so another press cycles that block.
    let replaced_len = encoded.len() - 1;
    let paragraph_breaks = if rich {
      encoded.windows(2).filter(|pair| *pair == [13, 10]).count()
    } else {
      0
    };
    let _ = edit_message(
      hwnd,
      EM_SETSEL_NATIVE,
      span.start,
      (span.start + replaced_len - paragraph_breaks) as isize,
    );
  }
  Some((result, next))
}

unsafe fn action_loop(
  queue: mpsc::Receiver<Job>,
  job_ready: usize,
  controls: Arc<Controls>,
  buffer: Arc<Mutex<TypedBuffer>>,
  generation: Arc<AtomicU64>,
) {
  let owner = CreateWindowExW(
    0,
    wide("STATIC").as_ptr(),
    std::ptr::null(),
    0,
    0,
    0,
    0,
    0,
    HWND_MESSAGE,
    null_mut(),
    GetModuleHandleW(std::ptr::null()),
    std::ptr::null(),
  );
  let apartment = ComApartment::initialize();
  let mut automation = None;
  let mut last_language: Option<(Focus, String, usize)> = None;
  while let Some(job) = wait_for_job(&queue, job_ready as HANDLE) {
    let valid_focus = || {
      controls.active()
        && controls
          .layout_policy_revision
          .load(std::sync::atomic::Ordering::Acquire)
          == job.layouts.policy_revision
        && generation.load(Relaxed) == job.generation
        && Focus::current() == job.focus
        && !job.focus.protected()
    };
    let valid = || valid_focus() && !job.focus.in_menu();
    if !same_layout_handles(&job.layouts.raw, &Layouts::raw()) || !wait_for_modifiers(&valid_focus)
    {
      if let Ok(mut b) = buffer.lock() {
        b.clear();
      }
      continue;
    }
    let preferred = *job.layouts.indices.get(&job.focus.layout()).unwrap_or(&0);
    // Start / Windows Search sometimes changes HWND during the first typed
    // character, so the tracked suffix can omit it. Correct the actual query
    // through a verified system Search textbox rather than guessed backspaces.
    if job.action == Action::Line && apartment.0 && valid_focus() && system_search_target(job.focus)
    {
      if automation.is_none() {
        automation = Automation::new();
      }
      if let Some((result, next)) = automation.as_ref().and_then(|client| {
        let AccessibleEdit::Writable(element) = client.edit(job.focus) else {
          return None;
        };
        correct_scoped_value(
          client,
          &element,
          &job,
          preferred,
          last_language.as_ref(),
          &valid_focus,
        )
      }) {
        if let Ok(mut recent) = buffer.try_lock() {
          recent.clear();
        }
        last_language = Some((job.focus, result, next));
        if controls.switch.load(Relaxed) && valid_focus() {
          PostMessageW(
            job.focus.edit as HWND,
            WM_INPUTLANGCHANGEREQUEST,
            0,
            job.layouts.handles[next] as isize,
          );
        }
        continue;
      }
    }
    if !valid() {
      continue;
    }
    let layout = &job.layouts;
    let convert = |text: &str| {
      if job.action == Action::Mirror {
        let result = mirror(text);
        let language = layout.table.detect(&result, preferred);
        (result, language)
      } else {
        let from = last_language
          .as_ref()
          .filter(|(focus, previous, _)| *focus == job.focus && previous == text)
          .map(|(_, _, lang)| *lang)
          .unwrap_or_else(|| layout.table.detect(text, preferred));
        let target = (from + 1) % layout.handles.len();
        (layout.table.convert(text, from, target), target)
      }
    };
    if supports_sync_paste(&class(job.focus.edit)) {
      if !direct_native_editor(job.focus.edit as HWND) {
        continue; // Do not inject into a known protected, disabled, or read-only edit.
      }
      if let Some((result, next)) =
        correct_native_line_or_selection(job.focus.edit as HWND, &valid, &convert)
      {
        if let Ok(mut recent) = buffer.try_lock() {
          recent.clear();
        }
        if !result.is_empty() {
          last_language = (job.action == Action::Line).then_some((job.focus, result, next));
          if job.action == Action::Line && controls.switch.load(Relaxed) && valid() {
            PostMessageW(
              job.focus.edit as HWND,
              WM_INPUTLANGCHANGEREQUEST,
              0,
              layout.handles[next] as isize,
            );
          }
        }
        continue;
      }
    }
    // Navigation and selection clear this buffer, so selected text uses the copy path.
    let edit = buffer.try_lock().ok().and_then(|mut recent| {
      if !job.use_recent {
        recent.clear();
        return None;
      }
      if !valid() {
        return None;
      }
      match job.action {
        Action::Line => recent.cycle(),
        Action::Mirror => recent.mirror(&layout.table),
      }
    });
    let changed = if let Some(edit) = edit {
      last_language = None;
      (valid() && replace(edit.backspaces, &edit.text)).then_some(edit.language)
    } else {
      let window_class = class(job.focus.top);
      if owner.is_null()
        || matches!(
          window_class.as_str(),
          "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" | "mintty"
        )
      {
        continue;
      }
      let Some(mut clip) = ClipBackup::capture(owner) else {
        continue;
      };
      let text = match native_selection(job.focus, &valid) {
        SelectionState::Empty => clip.copy(job.focus, CopySource::Line, &valid),
        SelectionState::Existing => clip.copy(job.focus, CopySource::VerifiedSelection, &valid),
        SelectionState::Unknown => clip
          .copy(job.focus, CopySource::Existing, &valid)
          .or_else(|| clip.copy(job.focus, CopySource::Line, &valid)),
      };
      let Some(text) = text else {
        continue;
      };
      if !valid() {
        continue;
      }
      let (result, language) = convert(&text);
      if result == text || !valid() {
        continue;
      }
      let success = if should_paste(&result) {
        clip.paste(&result, job.focus, &valid)
      } else if valid() && replace(0, &result) {
        if let Ok(mut b) = buffer.lock() {
          if valid() {
            b.load(&result, &layout.table, language);
          }
        }
        true
      } else {
        false
      };
      last_language =
        (success && job.action != Action::Mirror).then_some((job.focus, result, language));
      success.then_some(language)
    };
    if let Some(index) = changed {
      if job.action != Action::Mirror && controls.switch.load(Relaxed) && valid() {
        PostMessageW(
          job.focus.edit as HWND,
          WM_INPUTLANGCHANGEREQUEST,
          0,
          layout.handles[index] as isize,
        );
      }
    } else if let Ok(mut b) = buffer.lock() {
      b.clear();
    }
  }
  if !owner.is_null() {
    DestroyWindow(owner);
  }
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/platform/windows/input.rs"
  ));
}
