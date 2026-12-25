use serde_json::Value;
use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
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
