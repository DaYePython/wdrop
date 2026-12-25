use std::env;

fn main() {
    for name in ["WDROP_BUILD_NUMBER", "WDROP_UPDATE_VERSION"] {
        println!("cargo:rerun-if-env-changed={name}");
        if let Ok(value) = env::var(name) {
            let rust_name = match name {
                "WDROP_BUILD_NUMBER" => "WDROP_BUILD",
                _ => name,
            };
            println!("cargo:rustc-env={rust_name}={value}");
        }
    }
}
