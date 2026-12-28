use wdrop_persistence::{AppPaths, DatabaseWriter};

pub(super) fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--clipboard-restart")
    {
        return clipboard_restart();
    }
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
    if argument.as_deref() == Some(std::ffi::OsStr::new("--motion-frames")) {
        let frames = std::env::args_os().nth(2).expect("motion frame directory");
        wdrop_ui::native_smoke::run_motion(paths, frames.into(), move || drop(directory));
    } else if argument.as_deref() == Some(std::ffi::OsStr::new("--image-preview")) {
        wdrop_ui::native_smoke::run_image_preview(paths, move || drop(directory));
    } else if argument.as_deref() == Some(std::ffi::OsStr::new("--image-preview-library")) {
        wdrop_ui::native_smoke::run_image_preview_library(paths, move || drop(directory));
    } else if argument.as_deref() == Some(std::ffi::OsStr::new("--clipboard-only")) {
        wdrop_ui::native_smoke::run_clipboard(paths, move || drop(directory));
    } else {
        wdrop_ui::native_smoke::run(paths, argument.map(std::path::PathBuf::from), move || {
            drop(directory)
        });
    }
}

fn clipboard_restart() {
    const FIXTURE: &str = "WDROP_NATIVE_RESTART_FIXTURE";
    if let Some(root) = std::env::var_os(FIXTURE) {
        let paths = AppPaths { root: root.into() };
        let fail_write = std::env::args().nth(2).unwrap() == "capture";
        return wdrop_ui::native_smoke::run_clipboard_restart(paths, fail_write);
    }
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: directory.path().join("store"),
    };
    DatabaseWriter::open(&paths.database()).unwrap();
    let db = rusqlite::Connection::open(paths.database()).unwrap();
    db.execute_batch("CREATE TRIGGER reject_insert BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT,'fixture save failure'); END").unwrap();
    for phase in ["capture", "recover"] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--clipboard-restart")
            .arg(phase)
            .env(FIXTURE, &paths.root)
            .status()
            .unwrap();
        assert!(status.success(), "native Clipboard {phase} failed");
        if phase == "capture" {
            db.execute_batch("DROP TRIGGER reject_insert").unwrap();
        }
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM clipboardSaveReceipt", [], |row| row
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
}
