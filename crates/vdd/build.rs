//! Embeds the version into vdd.exe. Windows shows its description where it
//! names the program: Task Manager, the services list, and the prompt when the
//! app runs `vdd` as administrator.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut numbers = version
        .split(['.', '-', '+'])
        .map(|part| part.parse::<u16>().unwrap_or(0));
    let mut next = || numbers.next().unwrap_or(0);
    let (major, minor, patch) = (next(), next(), next());
    let rc = format!(
        r#"#include <winver.h>
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS VOS_NT_WINDOWS32
FILETYPE VFT_APP
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "ParsecDisplay command line and service"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "vdd"
      VALUE "OriginalFilename", "vdd.exe"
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
    let file = PathBuf::from(env::var("OUT_DIR").unwrap()).join("vdd.rc");
    std::fs::write(&file, rc).unwrap();
    embed_resource::compile(&file, embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
