fn main() {
  println!("cargo:rustc-check-cfg=cfg(mistypo_local_tests)");
  println!("cargo:rerun-if-env-changed=MISTYPO_SKIP_LOCAL_TESTS");
  println!("cargo:rerun-if-changed=tests-local");
  if std::env::var_os("MISTYPO_SKIP_LOCAL_TESTS").is_none()
    && std::path::Path::new("tests-local").is_dir()
  {
    println!("cargo:rustc-cfg=mistypo_local_tests");
  }

  if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
    return;
  }
  let version = env!("CARGO_PKG_VERSION");
  let major = env!("CARGO_PKG_VERSION_MAJOR");
  let minor = env!("CARGO_PKG_VERSION_MINOR");
  let patch = env!("CARGO_PKG_VERSION_PATCH");
  let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("mistypo.rc");
  let icon = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
    .join("assets/windows/mistypo.ico");
  let icon = icon.to_string_lossy().replace('\\', "\\\\");
  let resource = format!(
    r#"
101 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "Mistypo"
      VALUE "FileVersion", "{version}"
      VALUE "OriginalFilename", "Mistypo.exe"
      VALUE "ProductName", "Mistypo"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
  );
  std::fs::write(&path, resource).expect("write Mistypo version resource");
  embed_resource::compile_for(path, ["Mistypo"], embed_resource::NONE)
    .manifest_required()
    .expect("compile Mistypo version resource");
  println!("cargo:rerun-if-changed=assets/windows/mistypo.ico");
  println!("cargo:rerun-if-changed=build.rs");
  println!("cargo:rerun-if-changed=Cargo.toml");
}
