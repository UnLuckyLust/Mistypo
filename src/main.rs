#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod project;
#[cfg(windows)]
fn main() {
  if platform::windows::update::handle_args() {
    return;
  }
  desktop::run();
}

#[cfg(not(windows))]
fn main() {
  eprintln!("Mistypo's desktop integration requires Windows.");
}
