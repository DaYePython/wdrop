use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=WDROP_UPDATE_REPOSITORY");
    if let Ok(repository) = env::var("WDROP_UPDATE_REPOSITORY") {
        println!("cargo:rustc-env=WDROP_UPDATE_REPOSITORY={repository}");
    }
}
