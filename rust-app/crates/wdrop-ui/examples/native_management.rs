#[cfg(target_os = "macos")]
#[path = "macos/native_management.rs"]
mod native;

fn main() {
    #[cfg(target_os = "macos")]
    native::main();
    #[cfg(not(target_os = "macos"))]
    eprintln!("跳过仅适用于 macOS 的原生检查");
}
