use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/lumen.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let mut parts = [0u16; 4];
    for (index, part) in version.split('.').take(4).enumerate() {
        let digits: String = part.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        parts[index] = digits.parse().unwrap_or(0);
    }
    let [major, minor, patch, build] = parts;

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("missing CARGO_MANIFEST_DIR");
    let icon = Path::new(&manifest_dir)
        .join("assets")
        .join("lumen.ico")
        .to_string_lossy()
        .replace('\\', "/");

    let rc = format!(
        r#"1 ICON "{icon}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},{build}
PRODUCTVERSION {major},{minor},{patch},{build}
FILEOS 0x00040004
FILETYPE 0x00000001
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "Lumen image viewer"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "lumen"
      VALUE "OriginalFilename", "lumen.exe"
      VALUE "ProductName", "Lumen"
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
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("missing OUT_DIR"));
    let rc_path = out_dir.join("lumen.rc");
    std::fs::write(&rc_path, rc).expect("failed to write generated Windows resource");

    #[cfg(windows)]
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_required()
        .expect("failed to compile Windows resources");
}
