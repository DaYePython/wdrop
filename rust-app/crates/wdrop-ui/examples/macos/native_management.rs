use std::path::PathBuf;
use wdrop_persistence::{AppPaths, DatabaseWriter, ManagementAction};

pub(super) fn main() {
    let dest = std::env::args_os().nth(1).map(PathBuf::from);
    let chinese = std::env::args().nth(2).as_deref() != Some("en");
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().join("store"),
    };
    let db = DatabaseWriter::open(&paths.database()).unwrap();
    let work = db
        .create_collection(if chinese { "工作" } else { "Work" })
        .unwrap();
    let ideas = db
        .create_collection(if chinese { "灵感" } else { "Ideas" })
        .unwrap();
    db.update_collection(ideas, if chinese { "灵感" } else { "Ideas" }, "purple")
        .unwrap();
    let notes = [
        (
            "Review the brief\nCheck the layout and the release notes before Friday.",
            "meeting_notes",
            Some(work),
        ),
        ("https://github.com/yepyeel/wdrop", "software", None),
        (
            "let theme = Theme::system();\nwindow.apply(theme);",
            "source_code",
            None,
        ),
        ("#5B54CA", "design_asset", Some(ideas)),
        (
            "报销清单\n交通费、住宿费和会议资料。",
            "invoice_receipt",
            Some(work),
        ),
        (
            "发布前检查\n核对版本号与更新说明\n检查代码签名\n完成界面验收",
            "report_doc",
            None,
        ),
        ("#E98D5E", "design_asset", Some(ideas)),
        (
            "Meeting notes\nTuesday 10 AM · Design review",
            "meeting_notes",
            Some(work),
        ),
    ];
    for (text, category, collection) in notes {
        let row = db.add_text(text, collection).unwrap();
        let item = wdrop_persistence::DatabaseReader::open(&paths.database())
            .unwrap()
            .recent_items("library", 32)
            .unwrap()
            .into_iter()
            .find(|item| item.row_id == row)
            .unwrap();
        db.manage(
            &[(row, item.id.unwrap())],
            ManagementAction::SetCategory(Some(category.into())),
        )
        .unwrap();
    }
    let data = include_bytes!("../../../../../Design/Icons/app-icon-1024-masked.png");
    let icon = dir.path().join("应用图标.png");
    std::fs::write(&icon, data).unwrap();
    db.import_files(
        &[icon],
        wdrop_domain::Zone::Library,
        wdrop_domain::StorageMode::Copy,
        Some(ideas),
    )
    .unwrap();
    let deleted = db.add_text("Archived note", None).unwrap();
    db.mark_deleted(&[deleted]).unwrap();
    for (name, bundle, text) in [
        ("Safari", "com.apple.Safari", "https://example.com"),
        ("Notes", "com.apple.Notes", "Workshop notes"),
        ("Mail", "com.apple.mail", "Schedule a meeting on Friday."),
    ] {
        db.save_clipboard_text(text, Some(bundle), Some(name))
            .unwrap();
    }
    drop(db);
    wdrop_ui::native_smoke::run_management(paths, dest, chinese, move || drop(dir));
}
