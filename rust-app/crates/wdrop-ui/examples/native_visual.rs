//! Capture one app-local appearance and locale with the same data as the Swift debug commands.
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let directory = PathBuf::from(args.next().expect("output directory"));
    let dark = match args.next().and_then(|s| s.into_string().ok()).as_deref() {
        Some("Dark") => true,
        Some("Light") => false,
        _ => panic!("expected Light or Dark"),
    };
    let temp = tempfile::tempdir().unwrap();
    let paths = wdrop_persistence::AppPaths {
        root: temp.path().join("store"),
    };
    if let Some(language) = args.next().and_then(|value| value.into_string().ok())
        && language != "-AppleLanguages"
    {
        assert!(matches!(language.as_str(), "en" | "zh-Hans"));
        wdrop_platform_macos::PlatformCapabilities::isolate_smoke_preferences();
        wdrop_platform_macos::PlatformCapabilities::set_preference_strings(
            "AppleLanguages",
            &[language],
        );
    }
    wdrop_persistence::DatabaseWriter::open(&paths.database()).unwrap();
    wdrop_ui::native_smoke::run_visual(paths, directory, dark, move || drop(temp));
}
