//! Links the frameworks' stub libraries from the driver kit that
//! `scripts/fetch-wdk.py` unpacks into `target/wdk`, or `PARSEC_IDD_WDK` names.
//!
//! The user-mode framework's stub carries the entry point the driver host
//! calls, which binds to the framework, then calls the driver's own
//! `DriverEntry`, and exports it itself; nothing in the driver refers to it,
//! so the stub is linked whole. The indirect display class's carries that
//! class's function table. Without the kit the crate still checks.

use std::path::PathBuf;

const KIT: &str = "10.0.26100.6584";

fn main() {
    println!("cargo:rerun-if-env-changed=PARSEC_IDD_WDK");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    version_info();
    let kit = std::env::var_os("PARSEC_IDD_WDK").map_or_else(
        || {
            PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
                .join("../../target/wdk")
                .join(KIT)
        },
        PathBuf::from,
    );
    let lib = kit.join("c").join("Lib");
    let umdf = lib.join("wdf/umdf/x64/2.25");
    let idd = lib.join("10.0.26100.0/um/x64/iddcx/1.10");
    println!("cargo:rerun-if-changed={}", umdf.display());
    if !umdf.join("WdfDriverStubUm.lib").is_file() || !idd.join("iddcxstub.lib").is_file() {
        println!(
            "cargo:warning=no driver kit at {}: run scripts/fetch-wdk.py, or the driver won't link",
            kit.display()
        );
        return;
    }
    println!("cargo:rustc-link-search=native={}", umdf.display());
    println!("cargo:rustc-link-search=native={}", idd.display());
    println!("cargo:rustc-link-lib=static:+whole-archive=WdfDriverStubUm");
    println!("cargo:rustc-link-lib=static=iddcxstub");
}

/// The version and names Windows shows for the file.
fn version_info() {
    println!("cargo:rerun-if-changed=build.rs");
    let version = env!("CARGO_PKG_VERSION");
    let parts: Vec<u16> = version
        .split(['.', '-'])
        .map_while(|part| part.parse().ok())
        .chain([0; 4])
        .take(4)
        .collect();
    let numbers = format!("{},{},{},{}", parts[0], parts[1], parts[2], parts[3]);
    let script = format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILETYPE 0x3
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Open Parsec"
      VALUE "FileDescription", "Open Parsec Display, indirect display driver"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "parsec-idd"
      VALUE "OriginalFilename", "parsec_idd.dll"
      VALUE "ProductName", "ParsecDisplay"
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
    let path = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("version.rc");
    std::fs::write(&path, script).unwrap();
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
