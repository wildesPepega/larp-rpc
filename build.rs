//! Windows: puts the program icon (drawn by src/icon.rs) and version information into the .exe.

#[allow(dead_code)]
#[path = "src/icon.rs"]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

#[cfg(windows)]
fn windows_resources() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let ico = out.join("larp-rpc.ico");
    std::fs::write(
        &ico,
        icon::ico(&[16, 20, 24, 32, 40, 48, 64, 128], icon::Level::None),
    )
    .unwrap();

    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numbers: Vec<u32> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let [major, minor, patch] = [numbers[0], numbers[1], numbers[2]];
    let ico_path = ico.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        r#"1 ICON "{ico_path}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "larp-rpc"
      VALUE "FileDescription", "larp-rpc: Discord Rich Presence for GTA VI under larp"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "larp-rpc"
      VALUE "LegalCopyright", "MIT License"
      VALUE "OriginalFilename", "larp-rpc.exe"
      VALUE "ProductName", "larp-rpc"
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
    let rc_path = out.join("larp-rpc.rc");
    std::fs::write(&rc_path, rc).unwrap();
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
