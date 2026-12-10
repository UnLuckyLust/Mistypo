use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
  env,
  ffi::{OsStr, c_void},
  fs::{self, File, OpenOptions},
  io::{self, Read, Write},
  os::windows::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt},
  path::{Path, PathBuf},
  process::{Command, Stdio},
  ptr::{null, null_mut},
  thread,
  time::{Duration, Instant},
};
use tempfile::TempDir;
use windows_sys::Win32::{
  Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
  Networking::WinHttp::*,
  Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, ReplaceFileW},
  System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
  },
};

use crate::project::GITHUB_REPO;
const EXE: &str = "Mistypo.exe";
const STAGE_PREFIX: &str = ".mistypo-update-";
const HELPER: &str = "apply-Mistypo.exe";
const STAGED: &str = "verified-Mistypo.exe";
const BACKUP: &str = "previous-Mistypo.exe";
const READY: &str = "ready";
const MAX_RELEASE: usize = 1024 * 1024;
const MAX_EXE: usize = 128 * 1024 * 1024;
const MIN_EXE: usize = 4096;

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u32, u32, u32);

fn version(text: &str) -> Option<Version> {
  let mut it = text.split('.');
  fn part(s: &str) -> Option<u32> {
    if s.is_empty()
      || s.len() > 9
      || (s.starts_with('0') && s.len() > 1)
      || !s.bytes().all(|b| b.is_ascii_digit())
    {
      return None;
    }
    s.parse().ok()
  }
  let v = Version(part(it.next()?)?, part(it.next()?)?, part(it.next()?)?);
  it.next().is_none().then_some(v)
}

fn arch() -> Result<(&'static str, u16)> {
  match env::consts::ARCH {
    "x86_64" => Ok(("x64", 0x8664)),
    "aarch64" => Ok(("arm64", 0xaa64)),
    "x86" => Ok(("x86", 0x014c)),
    _ => Err("This Windows architecture does not support in-app updates.".into()),
  }
}

fn hex(bytes: &[u8]) -> String {
  let mut result = String::with_capacity(bytes.len() * 2);
  for &byte in bytes {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    result.push(char::from(DIGITS[(byte >> 4) as usize]));
    result.push(char::from(DIGITS[(byte & 0x0f) as usize]));
  }
  result
}

fn digest_string(value: &str) -> bool {
  value.len() == 64
    && value
      .bytes()
      .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

struct Release {
  version: String,
  size: usize,
  digest: String,
  url: String,
}

fn latest_release_api() -> String {
  format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest")
}

fn official_asset_url(url: &str, suffix: &str) -> bool {
  let Some(path) = url.strip_prefix("https://github.com/") else {
    return false;
  };
  let mut segments = path.splitn(3, '/');
  let (Some(owner), Some(repo), Some(rest)) = (segments.next(), segments.next(), segments.next())
  else {
    return false;
  };
  let Some((expected_owner, expected_repo)) = GITHUB_REPO.split_once('/') else {
    return false;
  };
  owner.eq_ignore_ascii_case(expected_owner)
    && repo.eq_ignore_ascii_case(expected_repo)
    && rest == suffix
}

fn parse_release(body: &[u8], current: Version, arch: &str) -> Result<Option<Release>> {
  let json: Value = serde_json::from_slice(body).map_err(|_| "Invalid GitHub release metadata.")?;
  if json.get("draft").and_then(Value::as_bool) != Some(false)
    || json.get("prerelease").and_then(Value::as_bool) != Some(false)
  {
    return Ok(None);
  }
  let Some(tag) = json.get("tag_name").and_then(Value::as_str) else {
    return Err("GitHub did not provide a release version.".into());
  };
  let Some(ver) = tag
    .strip_prefix('v')
    .filter(|ver| version(ver).is_some_and(|v| v.0 == current.0 && v > current))
  else {
    return Ok(None);
  };
  let versioned = format!("Mistypo-{tag}-windows-{arch}.exe");
  let mut assets = json
    .get("assets")
    .and_then(Value::as_array)
    .into_iter()
    .flatten()
    .filter_map(|asset| {
      let name = asset.get("name")?.as_str()?;
      (name == versioned || (arch == "x64" && name == EXE)).then_some((asset, name))
    });
  let Some((asset, name)) = assets.next() else {
    return Ok(None);
  };
  let suffix = format!("releases/download/{tag}/{name}");
  let url = format!("https://github.com/{GITHUB_REPO}/{suffix}");
  if assets.next().is_some()
    || asset.get("state").and_then(Value::as_str) != Some("uploaded")
    || !asset
      .get("browser_download_url")
      .and_then(Value::as_str)
      .is_some_and(|url| official_asset_url(url, &suffix))
  {
    return Err(
      "The GitHub release does not identify a unique, official installer-free executable.".into(),
    );
  }
  let size = asset
    .get("size")
    .and_then(Value::as_u64)
    .and_then(|x| usize::try_from(x).ok())
    .filter(|x| (MIN_EXE..=MAX_EXE).contains(x))
    .ok_or("The executable size in GitHub release metadata is invalid.")?;
  let digest = asset
    .get("digest")
    .and_then(Value::as_str)
    .and_then(|s| s.strip_prefix("sha256:"))
    .filter(|value| digest_string(value))
    .ok_or("GitHub did not publish a valid SHA-256 for the update.")?;
  Ok(Some(Release {
    version: ver.into(),
    size,
    digest: digest.into(),
    url,
  }))
}

fn verify_pe(data: &[u8], machine: u16) -> bool {
  fn word(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
      data.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
    ))
  }
  fn dword(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
      data.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
  }
  let Some(pe) = dword(data, 0x3c)
    .map(|x| x as usize)
    .filter(|x| (64..=4096).contains(x))
  else {
    return false;
  };
  if !data.starts_with(b"MZ") || data.get(pe..pe + 4) != Some(b"PE\0\0") {
    return false;
  }
  let flags = word(data, pe + 22).unwrap_or(0);
  let optional_size = word(data, pe + 20).unwrap_or(0) as usize;
  let optional_magic = if machine == 0x014c { 0x10b } else { 0x20b };
  word(data, pe + 4) == Some(machine)
    && (1..=96).contains(&word(data, pe + 6).unwrap_or(0))
    && flags & 2 != 0
    && flags & 0x2000 == 0
    && optional_size >= 96
    && pe + 24 + optional_size <= data.len()
    && word(data, pe + 24) == Some(optional_magic)
}

fn wide(text: &OsStr) -> Vec<u16> {
  text.encode_wide().chain([0]).collect()
}

fn os(error: &str) -> String {
  format!("{error}: {}", io::Error::last_os_error())
}

struct Internet(*mut c_void);
impl Internet {
  fn new(handle: *mut c_void) -> Result<Self> {
    if handle.is_null() {
      Err(os("Could not connect to GitHub"))
    } else {
      Ok(Self(handle))
    }
  }
}
impl Drop for Internet {
  fn drop(&mut self) {
    unsafe {
      WinHttpCloseHandle(self.0);
    }
  }
}

fn address(url: &str, allowed: &[&str]) -> Option<(&'static str, String)> {
  let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
  let clean_host = match host {
    "api.github.com" => "api.github.com",
    "github.com" => "github.com",
    "release-assets.githubusercontent.com" => "release-assets.githubusercontent.com",
    "objects.githubusercontent.com" => "objects.githubusercontent.com",
    _ => return None,
  };
  (allowed.contains(&clean_host)
    && path.len() < 12000
    && path
      .bytes()
      .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'#')))
  .then(|| (clean_host, format!("/{path}")))
}

fn missing_latest_release(url: &str, metadata: bool, status: u32) -> bool {
  metadata && status == 404 && url == latest_release_api()
}

fn fetch(url: &str, limit: usize, metadata: bool) -> Result<Option<Vec<u8>>> {
  let agent = wide(OsStr::new("Mistypo-Windows-Update"));
  let method = wide(OsStr::new("GET"));
  let session = unsafe {
    Internet::new(WinHttpOpen(
      agent.as_ptr(),
      WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
      null(),
      null(),
      0,
    ))?
  };
  if unsafe { WinHttpSetTimeouts(session.0, 5_000, 10_000, 10_000, 15_000) } == 0 {
    return Err(os("Could not configure the update connection"));
  }
  let mut url = url.to_owned();
  let deadline = Instant::now() + Duration::from_secs(120);
  for attempt in 0..=3 {
    let allowed: &[&str] = if metadata {
      &["api.github.com"]
    } else if attempt == 0 {
      &["github.com"]
    } else {
      &[
        "release-assets.githubusercontent.com",
        "objects.githubusercontent.com",
      ]
    };
    let (host, path) =
      address(&url, allowed).ok_or("GitHub redirected the update to an untrusted destination.")?;
    let host = wide(OsStr::new(host));
    let path = wide(OsStr::new(&path));
    let connection = unsafe { Internet::new(WinHttpConnect(session.0, host.as_ptr(), 443, 0))? };
    let request = unsafe {
      Internet::new(WinHttpOpenRequest(
        connection.0,
        method.as_ptr(),
        path.as_ptr(),
        null(),
        null(),
        null(),
        WINHTTP_FLAG_SECURE,
      ))?
    };
    let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    if unsafe {
      WinHttpSetOption(
        request.0,
        WINHTTP_OPTION_REDIRECT_POLICY,
        (&policy as *const u32).cast(),
        4,
      )
    } == 0
    {
      return Err(os("Could not enforce HTTPS update redirects"));
    }
    let headers = if metadata {
      wide(OsStr::new(
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n",
      ))
    } else {
      vec![0]
    };
    if unsafe {
      WinHttpSendRequest(
        request.0,
        headers.as_ptr(),
        (headers.len() - 1) as u32,
        null(),
        0,
        0,
        0,
      )
    } == 0
      || unsafe { WinHttpReceiveResponse(request.0, null_mut()) } == 0
    {
      return Err(os("GitHub update request failed"));
    }
    let mut status = 0u32;
    let mut bytes = 4u32;
    if unsafe {
      WinHttpQueryHeaders(
        request.0,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        null(),
        (&mut status as *mut u32).cast(),
        &mut bytes,
        null_mut(),
      )
    } == 0
    {
      return Err(os("Could not read GitHub response status"));
    }
    if !metadata && matches!(status, 301 | 302 | 303 | 307 | 308) && attempt < 3 {
      let mut response = [0u16; 12000];
      let mut size = (response.len() * 2) as u32;
      if unsafe {
        WinHttpQueryHeaders(
          request.0,
          WINHTTP_QUERY_LOCATION,
          null(),
          response.as_mut_ptr().cast(),
          &mut size,
          null_mut(),
        )
      } == 0
      {
        return Err(os("Could not read GitHub download redirect"));
      }
      let units = &response[..((size / 2) as usize).min(response.len())];
      let end = units.iter().position(|x| *x == 0).unwrap_or(units.len());
      url = String::from_utf16(&units[..end]).map_err(|_| "Invalid GitHub download redirect.")?;
      continue;
    }
    if missing_latest_release(&url, metadata, status) {
      return Ok(None);
    }
    if status != 200 {
      return Err(format!("GitHub update request returned HTTP {status}."));
    }
    let mut data = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
      if Instant::now() > deadline {
        return Err("GitHub update download timed out.".into());
      }
      let mut got = 0;
      if unsafe {
        WinHttpReadData(
          request.0,
          buf.as_mut_ptr().cast(),
          buf.len() as u32,
          &mut got,
        )
      } == 0
      {
        return Err(os("Could not read the GitHub update download"));
      }
      if got == 0 {
        return Ok(Some(data));
      }
      if data.len() + got as usize > limit {
        return Err("GitHub update data exceeded its expected size.".into());
      }
      data.extend_from_slice(&buf[..got as usize]);
    }
  }
  Err("Too many GitHub download redirects.".into())
}

pub(crate) struct Prepared {
  root: TempDir,
  original: PathBuf,
  version: String,
  digest: String,
  size: usize,
}

fn regular(path: &Path) -> Result<()> {
  let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
  if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
    Err("The updater only accepts ordinary files, not links or reparse points.".into())
  } else {
    Ok(())
  }
}

fn exe_name(path: &Path, expected: &str) -> bool {
  path
    .file_name()
    .and_then(OsStr::to_str)
    .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

fn permitted() -> bool {
  !cfg!(debug_assertions)
    && !env::args_os().any(|arg| {
      matches!(
        arg.to_str(),
        Some("--dev" | "--preview" | "--preview-settings" | "--smoke-test")
      )
    })
}

fn installed_executable() -> Result<PathBuf> {
  if !permitted() {
    return Err("Updates are disabled in development and preview builds.".into());
  }
  let original = env::current_exe().map_err(|e| e.to_string())?;
  if !exe_name(&original, EXE) {
    return Err("The installed application must be named Mistypo.exe.".into());
  }
  regular(&original)?;
  fs::canonicalize(original).map_err(|e| e.to_string())
}

fn available_release() -> Result<Option<(Release, u16)>> {
  let current = version(env!("CARGO_PKG_VERSION")).ok_or("The installed version is invalid.")?;
  let (arch, machine) = arch()?;
  let Some(metadata) = fetch(&latest_release_api(), MAX_RELEASE, true)? else {
    return Ok(None);
  };
  Ok(parse_release(&metadata, current, arch)?.map(|release| (release, machine)))
}

pub(crate) fn available_version() -> Result<Option<String>> {
  installed_executable()?;
  Ok(available_release()?.map(|(release, _)| release.version))
}

pub(crate) fn prepare() -> Result<Option<Prepared>> {
  let original = installed_executable()?;
  let Some((release, machine)) = available_release()? else {
    return Ok(None);
  };
  let root = tempfile::Builder::new()
    .prefix(STAGE_PREFIX)
    .tempdir_in(
      original
        .parent()
        .ok_or("Mistypo has no installation directory.")?,
    )
    .map_err(|e| e.to_string())?;
  let bytes = fetch(&release.url, release.size, false)?
    .ok_or("The official update executable was unavailable.")?;
  if bytes.len() != release.size
    || !verify_pe(&bytes, machine)
    || hex(&Sha256::digest(&bytes)) != release.digest
  {
    return Err(
      "The downloaded executable did not match the release’s size, architecture, or SHA-256."
        .into(),
    );
  }
  let mut stage = OpenOptions::new()
    .write(true)
    .create_new(true)
    .open(root.path().join(STAGED))
    .map_err(|e| e.to_string())?;
  stage
    .write_all(&bytes)
    .and_then(|_| stage.sync_all())
    .map_err(|e| e.to_string())?;
  Ok(Some(Prepared {
    root,
    original,
    version: release.version,
    digest: release.digest,
    size: release.size,
  }))
}

fn hash(path: &Path, limit: usize) -> Result<(String, usize)> {
  regular(path)?;
  let mut file = File::open(path).map_err(|e| e.to_string())?;
  let mut digest = Sha256::new();
  let mut size = 0;
  let mut buf = [0; 65536];
  loop {
    let got = file.read(&mut buf).map_err(|e| e.to_string())?;
    if got == 0 {
      return Ok((hex(&digest.finalize()), size));
    }
    size += got;
    if size > limit {
      return Err("An update file exceeded its expected size.".into());
    }
    digest.update(&buf[..got]);
  }
}

impl Prepared {
  pub(crate) fn version(&self) -> &str {
    &self.version
  }

  pub(crate) fn launch(self) -> Result<()> {
    if !permitted() {
      return Err("Updates are disabled in development and preview builds.".into());
    }
    let helper = self.root.path().join(HELPER);
    let staged = self.root.path().join(STAGED);
    if hash(&staged, self.size)? != (self.digest.clone(), self.size) {
      return Err("The staged update no longer matches its verified SHA-256.".into());
    }
    let mut input = File::open(&self.original).map_err(|e| e.to_string())?;
    let mut output = OpenOptions::new()
      .write(true)
      .create_new(true)
      .open(&helper)
      .map_err(|e| e.to_string())?;
    io::copy(&mut input, &mut output)
      .and_then(|_| output.sync_all())
      .map_err(|e| e.to_string())?;
    drop(output);
    let mut child = Command::new(&helper)
      .args([
        "--apply-mistypo-update",
        &std::process::id().to_string(),
        &self.version,
        &self.size.to_string(),
        &self.digest,
      ])
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .creation_flags(CREATE_NO_WINDOW)
      .spawn()
      .map_err(|e| e.to_string())?;
    let ready = self.root.path().join(READY);
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
      if ready.is_file() {
        let _ = self.root.keep();
        return Ok(());
      }
      if child.try_wait().map_err(|e| e.to_string())?.is_some() || Instant::now() >= deadline {
        let _ = child.kill();
        let _ = child.wait();
        return Err(
          "The update helper could not verify or lock onto the running application.".into(),
        );
      }
      thread::sleep(Duration::from_millis(20));
    }
  }
}

struct Process(HANDLE);
impl Drop for Process {
  fn drop(&mut self) {
    unsafe {
      CloseHandle(self.0);
    }
  }
}

fn process_path(handle: HANDLE) -> Result<PathBuf> {
  let mut path = vec![0u16; 32768];
  let mut len = path.len() as u32;
  if unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) } == 0 {
    return Err(os("Could not identify the running Mistypo executable"));
  }
  use std::os::windows::ffi::OsStringExt;
  fs::canonicalize(std::ffi::OsString::from_wide(&path[..len as usize])).map_err(|e| e.to_string())
}

fn replace(original: &Path, staged: &Path, backup: Option<&Path>) -> Result<()> {
  let orig = wide(original.as_os_str());
  let staged = wide(staged.as_os_str());
  let backup = backup.map(|p| wide(p.as_os_str()));
  if unsafe {
    ReplaceFileW(
      orig.as_ptr(),
      staged.as_ptr(),
      backup.as_ref().map_or(null(), |p| p.as_ptr()),
      0,
      null(),
      null(),
    )
  } == 0
  {
    Err(os("Windows could not replace Mistypo"))
  } else {
    Ok(())
  }
}

fn executable_arch(path: &Path, machine: u16) -> Result<()> {
  let file = File::open(path).map_err(|e| e.to_string())?;
  let mut header = Vec::new();
  file
    .take(8192)
    .read_to_end(&mut header)
    .map_err(|e| e.to_string())?;
  if !verify_pe(&header, machine) {
    return Err("The staged executable is not compatible with this Windows architecture.".into());
  }
  Ok(())
}

fn stage_name(path: &Path) -> bool {
  path
    .file_name()
    .and_then(OsStr::to_str)
    .and_then(|s| s.strip_prefix(STAGE_PREFIX))
    .is_some_and(|suffix| {
      !suffix.is_empty() && suffix.len() <= 32 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

fn restore(original: &Path, backup: &Path) {
  if regular(backup).is_err() {
    return;
  }
  if original.exists() {
    let _ = replace(original, backup, None);
  } else {
    let _ = fs::rename(backup, original);
  }
}

fn install(pid: u32, release_version: &str, size: usize, digest: &str) -> Result<()> {
  if !permitted() || !(MIN_EXE..=MAX_EXE).contains(&size) || !digest_string(digest) {
    return Err("Invalid update helper parameters.".into());
  }
  let helper = env::current_exe().map_err(|e| e.to_string())?;
  if !exe_name(&helper, HELPER) {
    return Err("The update helper did not start from its staging directory.".into());
  }
  regular(&helper)?;
  let stage = helper
    .parent()
    .filter(|path| stage_name(path))
    .ok_or("Invalid update staging directory.")?;
  if fs::symlink_metadata(stage)
    .map_err(|e| e.to_string())?
    .file_attributes()
    & FILE_ATTRIBUTE_REPARSE_POINT
    != 0
  {
    return Err("The update staging directory cannot be a reparse point.".into());
  }
  let original = stage
    .parent()
    .ok_or("The original Mistypo directory is missing.")?
    .join(EXE);
  regular(&original)?;
  let original = fs::canonicalize(original).map_err(|e| e.to_string())?;
  let backup = stage.join(BACKUP);
  let verified = stage.join(STAGED);
  if backup.exists() || hash(&verified, size)? != (digest.into(), size) {
    return Err("The staged update failed verification.".into());
  }
  let (arch, machine) = arch()?;
  executable_arch(&verified, machine)?;
  let current = version(env!("CARGO_PKG_VERSION")).ok_or("The installed version is invalid.")?;
  // Do not treat data received from the command line as update authority. Fetch
  // the release metadata again in the helper, immediately before the handoff.
  let official_metadata = fetch(&latest_release_api(), MAX_RELEASE, true)?
    .ok_or("GitHub no longer publishes a compatible update.")?;
  let release = parse_release(&official_metadata, current, arch)?
    .ok_or("GitHub no longer publishes a compatible update.")?;
  if (
    release.version.as_str(),
    release.size,
    release.digest.as_str(),
  ) != (release_version, size, digest)
  {
    return Err("The prepared update no longer matches the official GitHub release.".into());
  }
  let handle = unsafe {
    OpenProcess(
      PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
      0,
      pid,
    )
  };
  if handle.is_null() {
    return Err(os("Mistypo was no longer running before update handoff"));
  }
  let process = Process(handle);
  if process_path(process.0)? != original || hash(&helper, MAX_EXE)? != hash(&original, MAX_EXE)? {
    return Err(
      "The update helper could not identify the same installed Mistypo executable.".into(),
    );
  }
  OpenOptions::new()
    .write(true)
    .create_new(true)
    .open(stage.join(READY))
    .map_err(|e| e.to_string())?;
  if unsafe { WaitForSingleObject(process.0, 25_000) } != WAIT_OBJECT_0 {
    return Err("Mistypo did not close in time. The installed executable was unchanged.".into());
  }
  if hash(&verified, size)? != (digest.into(), size)
    || hash(&helper, MAX_EXE)? != hash(&original, MAX_EXE)?
  {
    return Err("An executable changed during the update handoff.".into());
  }
  if let Err(err) = replace(&original, &verified, Some(&backup)) {
    restore(&original, &backup);
    return Err(err);
  }
  if let Err(err) = Command::new(&original)
    .creation_flags(CREATE_NO_WINDOW)
    .spawn()
  {
    restore(&original, &backup);
    let _ = Command::new(&original)
      .creation_flags(CREATE_NO_WINDOW)
      .spawn();
    return Err(format!(
      "Could not restart the updated Mistypo executable: {err}"
    ));
  }
  // Retain the bounded, transaction-specific backup for recovery.
  Ok(())
}

/// Handle the private handoff before acquiring Mistypo's ordinary single-instance lock.
pub(crate) fn handle_args() -> bool {
  let mut args = env::args_os().skip(1);
  if args.next().as_deref() != Some(OsStr::new("--apply-mistypo-update")) {
    return false;
  }
  let pid = args.next().and_then(|v| v.to_str()?.parse::<u32>().ok());
  let release_version = args.next().and_then(|v| v.into_string().ok());
  let size = args.next().and_then(|v| v.to_str()?.parse::<usize>().ok());
  let digest = args.next().and_then(|v| v.into_string().ok());
  if let (Some(pid), Some(release_version), Some(size), Some(digest), None) =
    (pid, release_version, size, digest, args.next())
  {
    if let Err(error) = install(pid, &release_version, size, &digest) {
      // If a preflight failure occurs, the parent reports it itself; after the handoff,
      // use a Windows dialog instead of disappearing silently behind the tray.
      if env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(READY)))
        .is_some_and(|p| p.is_file())
      {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let title = wide(OsStr::new("Mistypo update"));
        let error = wide(OsStr::new(&error));
        unsafe {
          MessageBoxW(
            null_mut(),
            error.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
          );
        }
      }
    }
  }
  true
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/platform/windows/update.rs"
  ));
}
