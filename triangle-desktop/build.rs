use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use image::ExtendedColorType;
use image::ImageEncoder;
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;

fn main() {
    println!("cargo:rerun-if-changed=../Assets/Triangle-icon.png");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_png = manifest_dir.join("..").join("Assets").join("Triangle-icon.png");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let src = image::open(&icon_png)
        .unwrap_or_else(|e| panic!("failed to open {}: {e}", icon_png.display()));

    let mut frames = Vec::new();
    for size in [16u32, 32, 48, 256] {
        let resized = src.resize_exact(size, size, FilterType::Lanczos3).to_rgba8();
        let mut png_bytes = Vec::new();
        PngEncoder::new(&mut png_bytes)
            .write_image(resized.as_raw(), size, size, ExtendedColorType::Rgba8)
            .expect("encode ICO PNG frame");
        let frame = IcoFrame::with_encoded(png_bytes, size, size, ExtendedColorType::Rgba8)
            .expect("create IcoFrame");
        frames.push(frame);
    }

    let ico_path = out_dir.join("triangle-icon.ico");
    let ico_file = fs::File::create(&ico_path)
        .unwrap_or_else(|e| panic!("failed to create {}: {e}", ico_path.display()));
    IcoEncoder::new(ico_file)
        .encode_images(&frames)
        .expect("write triangle-icon.ico");

    let rc_path = out_dir.join("triangle-icon.rc");
    let escaped_ico = ico_path.to_string_lossy().replace('\\', "/");
    fs::write(&rc_path, format!("1 ICON \"{escaped_ico}\"\n"))
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", rc_path.display()));

    let res_obj = out_dir.join("triangle-icon.res.o");
    let status = Command::new("x86_64-w64-mingw32-windres.exe")
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&res_obj)
        .arg("-O")
        .arg("coff")
        .status()
        .or_else(|_| {
            Command::new("windres.exe")
                .arg("-i")
                .arg(&rc_path)
                .arg("-o")
                .arg(&res_obj)
                .arg("-O")
                .arg("coff")
                .status()
        })
        .expect("failed to invoke windres");
    assert!(status.success(), "windres failed with status {status}");

    println!("cargo:rustc-link-arg-bin=triangle-desktop={}", res_obj.display());
}
