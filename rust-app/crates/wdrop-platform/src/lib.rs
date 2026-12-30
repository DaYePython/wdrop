pub use wdrop_platform_api::*;
mod ocr;
pub use ocr::{
    SelectedTextRecognizer, install_pp_ocr_v6, parse_pp_ocr_checksum, pp_ocr_v6_installed,
    pp_ocr_v6_supported, pp_ocr_v6_version, uninstall_pp_ocr_v6,
};

#[cfg(target_os = "linux")]
use wdrop_platform_linux as backend;
#[cfg(target_os = "macos")]
pub use wdrop_platform_macos::{PlatformCapabilities as Platform, *};
#[cfg(windows)]
use wdrop_platform_windows as backend;

#[cfg(any(windows, target_os = "linux"))]
mod desktop;
#[cfg(any(windows, target_os = "linux"))]
pub use backend::CAPABILITIES;
#[cfg(windows)]
pub use backend::image_thumbnail;
#[cfg(any(windows, target_os = "linux"))]
pub use backend::{TextRecognizer, agent_authorizer};
#[cfg(windows)]
pub use backend::{acquire_instance, forward_send_to, present_startup_notice};
#[cfg(any(windows, target_os = "linux"))]
pub use desktop::*;

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
compile_error!("wdrop 当前仅支持 macOS、Windows 和 Linux");
