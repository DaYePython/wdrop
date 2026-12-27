use serde_json::Value;
use std::{env, fmt::Write, fs, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_image_canvas();
    }
    for name in [
        "WDROP_UPDATE_PUBLISHER",
        "WDROP_UPDATE_REPOSITORY",
        "WDROP_UPDATE_VERSION",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
        if let Ok(value) = std::env::var(name) {
            println!("cargo:rustc-env={name}={value}");
        }
    }
    // Use the same source catalog as the Swift target, including explicit English defaults.
    let catalog = "../../../wdrop/Localizable.xcstrings";
    println!("cargo:rerun-if-changed={catalog}");
    let data: Value = serde_json::from_slice(&fs::read(catalog).expect("read Swift strings"))
        .expect("parse Swift strings");
    let mut code = String::from(
        "fn localized(key: &str, chinese: bool, singular: bool) -> &str { match key {\n",
    );
    for (key, entry) in data["strings"].as_object().expect("strings dictionary") {
        let languages = &entry["localizations"];
        let forms = |language: &str| {
            let value = &languages[language];
            let plural = &value["variations"]["plural"];
            let other = value["stringUnit"]["value"]
                .as_str()
                .or_else(|| plural["other"]["stringUnit"]["value"].as_str());
            let one = plural["one"]["stringUnit"]["value"].as_str();
            (one, other)
        };
        let (one, en) = forms("en");
        let (_, zh) = forms("zh-Hans");
        let en = en.unwrap_or(key);
        let zh = zh.unwrap_or(en);
        if let Some(one) = one {
            writeln!(code, "{key:?} => if chinese {{ {zh:?} }} else if singular {{ {one:?} }} else {{ {en:?} }},").unwrap();
        } else if en != key || zh != key {
            writeln!(
                code,
                "{key:?} => if chinese {{ {zh:?} }} else {{ {en:?} }},"
            )
            .unwrap();
        }
    }
    code.push_str("_ => key, } }\n");
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("strings.rs");
    fs::write(path, code).expect("write Rust strings");
}

fn build_image_canvas() {
    let sources = [
        "../../native/preview/ImageCanvas.swift",
        "../../../wdrop/Sheet/ImageTextSelection.swift",
        "../../../wdrop/Sheet/ZoomableImageView.swift",
        "../../../wdrop/Sheet/QuickLookGlassSurface.swift",
        "../../../wdrop/Shared/LegacyUI.swift",
        "../../../wdrop/Shared/SharedSymbolImage.swift",
    ];
    for file in sources {
        println!("cargo:rerun-if-changed={file}");
    }
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("unsupported macOS target"),
    };
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let mut compiler = Command::new("xcrun");
    compiler.args(["swiftc", "-target", &format!("{arch}-apple-macosx14.0")]);
    let info = compiler
        .arg("-print-target-info")
        .output()
        .expect("locate Swift runtime");
    assert!(info.status.success(), "Swift runtime lookup failed");
    let info: Value = serde_json::from_slice(&info.stdout).expect("read Swift target information");
    for path in info["paths"]["runtimeLibraryPaths"]
        .as_array()
        .expect("Swift runtime paths")
    {
        println!(
            "cargo:rustc-link-search=native={}",
            path.as_str().expect("Swift library path")
        );
    }
    let status = Command::new("xcrun")
        .args(["swiftc", "-target", &format!("{arch}-apple-macosx14.0")])
        .args([
            "-swift-version",
            "6",
            "-default-isolation",
            "MainActor",
            "-parse-as-library",
        ])
        .args(["-D", "WDROP_GPUI", "-module-name", "WdropImageCanvas"])
        .args(["-enable-upcoming-feature", "NonisolatedNonsendingByDefault"])
        .args(["-enable-upcoming-feature", "InferIsolatedConformances"])
        .args(["-enable-upcoming-feature", "MemberImportVisibility"])
        .args([
            "-O",
            "-whole-module-optimization",
            "-emit-library",
            "-static",
        ])
        .args(sources)
        .arg("-o")
        .arg(output.join("libWdropImageCanvas.a"))
        .status()
        .expect("run swiftc for VisionKit");
    assert!(status.success(), "compile the macOS image canvas");
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-lib=static=WdropImageCanvas");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
