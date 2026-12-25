use image::{DynamicImage, ImageFormat, imageops::FilterType};
use std::{env, fs, io::Cursor, path::PathBuf, process::Command};

const ICON_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
        return;
    }
    let icon_source =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir is set"))
            .join("../../Design/Icons/app-icon-1024-masked.png");
    println!("cargo:rerun-if-changed={}", icon_source.display());
    println!("cargo:rerun-if-env-changed=WINDRES");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let source = fs::read(icon_source).expect("read wdrop app icon");
    let image = image::load_from_memory(&source).expect("decode wdrop app icon");
    let icon = encode_icon(&image);
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    let icon_path = output.join("wdrop.ico");
    fs::write(&icon_path, icon).expect("write Windows app icon");
    let resource_path = output.join("wdrop.rc");
    let icon_path = icon_path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    fs::write(&resource_path, format!("101 ICON \"{icon_path}\"\n"))
        .expect("write Windows resource script");

    let target_environment = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let resource_object = output.join(if target_environment == "msvc" {
        "wdrop.res"
    } else {
        "wdrop.o"
    });
    let status = if target_environment == "msvc" {
        Command::new("rc.exe")
            .arg("/nologo")
            .arg("/fo")
            .arg(&resource_object)
            .arg(&resource_path)
            .status()
    } else {
        Command::new(env::var_os("WINDRES").unwrap_or_else(|| "windres".into()))
            .arg("-i")
            .arg(&resource_path)
            .arg("-o")
            .arg(&resource_object)
            .arg("-O")
            .arg("coff")
            .status()
    }
    .expect("run Windows resource compiler");
    assert!(status.success(), "compile Windows app icon resource");
    println!(
        "cargo:rustc-link-arg-bin=wdrop={}",
        resource_object.display()
    );
}

fn encode_icon(source: &DynamicImage) -> Vec<u8> {
    let mut frames = Vec::with_capacity(ICON_SIZES.len());
    for side in ICON_SIZES {
        let image = source.resize_exact(side, side, FilterType::Lanczos3);
        let mut png = Cursor::new(Vec::new());
        image
            .write_to(&mut png, ImageFormat::Png)
            .expect("encode Windows icon frame");
        frames.push((side, png.into_inner()));
    }

    let directory_size = 6 + frames.len() * 16;
    let mut icon =
        Vec::with_capacity(directory_size + frames.iter().map(|(_, png)| png.len()).sum::<usize>());
    icon.extend_from_slice(&0u16.to_le_bytes());
    icon.extend_from_slice(&1u16.to_le_bytes());
    icon.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    let mut offset = directory_size as u32;
    for (side, png) in &frames {
        let dimension = if *side == 256 { 0 } else { *side as u8 };
        icon.push(dimension);
        icon.push(dimension);
        icon.extend_from_slice(&[0, 0]);
        icon.extend_from_slice(&1u16.to_le_bytes());
        icon.extend_from_slice(&32u16.to_le_bytes());
        icon.extend_from_slice(&(png.len() as u32).to_le_bytes());
        icon.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in frames {
        icon.extend_from_slice(&png);
    }
    icon
}
