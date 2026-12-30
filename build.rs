//! Windows builds: embed the brand icon and version info into clipee.exe.
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};
use std::path::Path;

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// Build a multi-size .ico with 32-bit BGRA bitmaps.
fn ico(icon: &Tree) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = SIZES
        .iter()
        .map(|&size| {
            let mut bitmap = Pixmap::new(size, size).unwrap();
            let scale = size as f32 / icon.size().width();
            resvg::render(
                icon,
                Transform::from_scale(scale, scale),
                &mut bitmap.as_mut(),
            );
            let pixels = bitmap.pixels();
            assert!(pixels.iter().any(|pixel| pixel.alpha() == 255));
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
                    let color = pixels[(y * size + x) as usize].demultiply();
                    dib.extend_from_slice(&[
                        color.blue(),
                        color.green(),
                        color.red(),
                        color.alpha(),
                    ]);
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

fn header(icon: &Tree) -> Vec<u8> {
    let wordmark =
        Tree::from_data(include_bytes!("assets/wordmark.svg"), &Options::default()).unwrap();
    let mut bitmap = Pixmap::new(276, 72).unwrap();
    resvg::render(icon, Transform::identity(), &mut bitmap.as_mut());
    resvg::render(
        &wordmark,
        Transform::from_translate(71.0, 4.0),
        &mut bitmap.as_mut(),
    );
    for pixel in bitmap.data_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    bitmap.take()
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.svg");
    println!("cargo:rerun-if-changed=assets/wordmark.svg");
    println!("cargo:rerun-if-changed=build.rs");
    let out_dir = std::env::var("OUT_DIR").unwrap();
    let icon = Tree::from_data(include_bytes!("assets/icon.svg"), &Options::default()).unwrap();
    let mut mark = Pixmap::new(144, 144).unwrap();
    resvg::render(&icon, Transform::from_scale(2.0, 2.0), &mut mark.as_mut());
    let mask: Vec<u8> = mark.pixels().iter().map(|pixel| pixel.alpha()).collect();
    std::fs::write(Path::new(&out_dir).join("indicator.alpha"), mask).unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico_path = Path::new(&out_dir).join("clipee.ico");
    std::fs::write(&ico_path, ico(&icon)).unwrap();
    std::fs::write(Path::new(&out_dir).join("header.bgra"), header(&icon)).unwrap();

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
        .manifest_required()
        .unwrap();
}
