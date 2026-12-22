#![allow(
    clippy::print_stdout,
    reason = "cargo reads build script directives from stdout"
)]

use std::path::PathBuf;
use std::{env, fs};

const NAME: &str = "Rewind";

/// Embeds the Rewind icon and version info into a Windows executable. Call from build.rs.
pub fn windows_resources(file_name: &str) {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let icon = manifest.join("../../assets/brand/app/app-icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let number = |part: &str| env::var(format!("CARGO_PKG_VERSION_{part}")).unwrap_or_default();
    let numbers = format!(
        "{},{},{},0",
        number("MAJOR"),
        number("MINOR"),
        number("PATCH")
    );
    let icon = icon.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "{NAME}"
      VALUE "ProductName", "{NAME}"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "{file_name}"
      VALUE "LegalCopyright", "GPL-3.0-only"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = PathBuf::from(env::var("OUT_DIR").unwrap_or_default()).join("rewind.rc");
    if let Err(error) = fs::write(&out, script) {
        panic!("cannot write {}: {error}", out.display());
    }
    if let Err(error) = embed_resource::compile(&out, embed_resource::NONE).manifest_required() {
        panic!("cannot embed the version info and icon: {error}");
    }
}
