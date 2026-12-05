//! Windows builds: embed the brand icon and version info into clipee.exe.
//! The icon is rendered from the same geometry as the tray icon (src/core/icon.rs).

#[path = "src/core/icon.rs"]
#[allow(dead_code)]
mod icon;

use std::path::Path;

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// Build a multi-size .ico with 32-bit BGRA bitmaps.
fn ico() -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = SIZES
        .iter()
        .map(|&size| {
            let pixels = icon::render(size);
            let mask_row = size.div_ceil(32) * 4;
            let mut dib = Vec::new();
            dib.extend_from_slice(&40u32.to_le_bytes());
            dib.extend_from_slice(&(size as i32).to_le_bytes());
            dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // colour + mask
            dib.extend_from_slice(&1u16.to_le_bytes());
            dib.extend_from_slice(&32u16.to_le_bytes());
            dib.extend_from_slice(&0u32.to_le_bytes());
            dib.extend_from_slice(&(size * size * 4 + mask_row * size).to_le_bytes());
            dib.extend_from_slice(&[0; 16]);
            for y in (0..size).rev() {
                for x in 0..size {
                    dib.extend_from_slice(&pixels[(y * size + x) as usize].to_le_bytes());
                }
            }
            dib.extend(std::iter::repeat_n(0u8, (mask_row * size) as usize));
            (size, dib)
        })
        .collect();

    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, dib) in &images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += dib.len() as u32;
    }
    for (_, dib) in images {
        out.extend_from_slice(&dib);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=src/core/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = std::env::var("OUT_DIR").unwrap();
    let ico_path = Path::new(&out_dir).join("clipee.ico");
    std::fs::write(&ico_path, ico()).unwrap();

    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let nums: Vec<&str> = version.split(['.', '-']).take(3).collect();
    let comma = format!("{},0", nums.join(","));
    let rc = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {comma}
PRODUCTVERSION {comma}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Clipee"
      VALUE "FileDescription", "Clipee"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "clipee"
      VALUE "OriginalFilename", "clipee.exe"
      VALUE "ProductName", "Clipee"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico_path.display().to_string().replace('\\', "/"),
    );
    let rc_path = Path::new(&out_dir).join("clipee.rc");
    std::fs::write(&rc_path, rc).unwrap();
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
