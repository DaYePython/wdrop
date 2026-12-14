use wdrop_persistence::{AppPaths, DatabaseWriter};

fn main() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: directory.path().join("store"),
    };
    let db = DatabaseWriter::open(&paths.database()).unwrap();
    for (name, bundle, text) in [
        (
            "Mail",
            "com.apple.mail",
            "Next week\nFreeze scope on Monday, review design on Wednesday, ship on Friday.",
        ),
        (
            "Terminal",
            "com.apple.Terminal",
            "git log --oneline -5\nbun run build\nopen dist/index.html",
        ),
        (
            "Digital Color Meter",
            "com.apple.DigitalColorMeter",
            "#7C6CFF",
        ),
        (
            "Safari",
            "com.apple.Safari",
            "https://github.com/yepyeel/wdrop",
        ),
        (
            "Notes",
            "com.apple.Notes",
            "Review is Friday at 3 PM.\nBring the second draft and the notes from last time.",
        ),
    ] {
        db.save_clipboard_text(text, Some(bundle), Some(name))
            .unwrap()
            .unwrap();
    }
    db.add_text("Library text", None).unwrap();
    drop(db);
    let argument = std::env::args_os().nth(1);
    if argument.as_deref() == Some(std::ffi::OsStr::new("--clipboard-only")) {
        wdrop_ui::native_smoke::run_clipboard(paths, move || drop(directory));
    } else {
        wdrop_ui::native_smoke::run(paths, argument.map(std::path::PathBuf::from), move || {
            drop(directory)
        });
    }
}
