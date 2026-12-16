//! Run explicitly on macOS. The source volume, its Trash and the store are disposable.
#![cfg(target_os = "macos")]

use std::{fs, os::unix::fs::MetadataExt, path::PathBuf, process::Command};
use wdrop_domain::{ReferenceHealth, StorageMode, Zone};
use wdrop_persistence::{DatabaseReader, DatabaseWriter, FileProgress, PersistenceError};

struct Volume {
    image: PathBuf,
    mount: PathBuf,
    mounted: bool,
}

impl Volume {
    fn attach(&mut self) {
        assert!(!self.mount.exists());
        assert!(
            Command::new("hdiutil")
                .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
                .arg(&self.mount)
                .arg(&self.image)
                .status()
                .unwrap()
                .success()
        );
        self.mounted = true;
        assert_ne!(
            self.mount.metadata().unwrap().dev(),
            self.image.metadata().unwrap().dev()
        );
    }

    fn detach(&mut self) {
        assert!(
            Command::new("hdiutil")
                .args(["detach", "-quiet"])
                .arg(&self.mount)
                .status()
                .unwrap()
                .success()
        );
        self.mounted = false;
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        if self.mounted {
            let _ = Command::new("hdiutil")
                .arg("detach")
                .arg(&self.mount)
                .status();
        }
    }
}

#[test]
#[ignore = "mounts a temporary APFS image and exercises the system Trash"]
fn cross_volume_move_and_bookmark_survive_ejection_and_retry() {
    let root = tempfile::tempdir().unwrap();
    let mut volume = Volume {
        image: root.path().join("probe.sparseimage"),
        mount: PathBuf::from("/Volumes").join(format!("wdrop-{}", uuid::Uuid::new_v4())),
        mounted: false,
    };
    assert!(
        Command::new("hdiutil")
            .args([
                "create",
                "-quiet",
                "-size",
                "64m",
                "-type",
                "SPARSE",
                "-fs",
                "APFS",
                "-volname",
                "wdrop fixture"
            ])
            .arg(&volume.image)
            .status()
            .unwrap()
            .success()
    );
    volume.attach();
    let database = root.path().join("store/wdrop.sqlite");
    let writer = DatabaseWriter::open(&database).unwrap();
    let reader = DatabaseReader::open(&database).unwrap();
    let note = volume.mount.join("note.txt");
    fs::write(&note, "follow me").unwrap();
    let reference = writer
        .import_files(
            std::slice::from_ref(&note),
            Zone::Shelf,
            StorageMode::Reference,
            None,
        )
        .unwrap();
    let id = reader.recent_items("shelf", 1).unwrap()[0].id.unwrap();
    let renamed = volume.mount.join("renamed.txt");
    fs::rename(note, &renamed).unwrap();
    assert_eq!(
        writer.check_reference_health(id).unwrap(),
        ReferenceHealth::Ok
    );
    assert_eq!(reader.file_paths(reference).unwrap(), [renamed.clone()]);

    let source = volume.mount.join("report.txt");
    fs::write(&source, "original").unwrap();
    let files = std::slice::from_ref(&source);
    let cancelled = writer
        .file_lifecycle()
        .with_progress(&|p| !matches!(p, FileProgress::Moved { .. }))
        .import_files(files, Zone::Library, StorageMode::Moved, None);
    assert!(matches!(cancelled, Err(PersistenceError::Cancelled)));
    assert_eq!(fs::read_to_string(&source).unwrap(), "original");
    drop(writer);
    // Leave a committed journal as if the source disk went offline before Trash finished.
    let writer =
        DatabaseWriter::open_with_trash(
            &database,
            |_| Err(std::io::ErrorKind::NotConnected.into()),
        )
        .unwrap();
    let row = writer
        .import_files(files, Zone::Library, StorageMode::Moved, None)
        .unwrap();
    let moved = reader.recent_items("library", 1).unwrap()[0].id.unwrap();
    assert!(!source.exists());
    let pending = root.path().join("store/blobs/.pending-moves");
    assert_eq!(fs::read_dir(&pending).unwrap().count(), 1);
    volume.detach();
    assert_eq!(
        writer.check_reference_health(id).unwrap(),
        ReferenceHealth::Unavailable
    );
    assert!(matches!(
        DatabaseWriter::open(&database),
        Err(PersistenceError::VolumeUnavailable(_))
    ));
    assert_eq!(fs::read_dir(&pending).unwrap().count(), 1);
    assert!(matches!(
        writer.put_back(moved),
        Err(PersistenceError::VolumeUnavailable(_))
    ));
    assert!(!volume.mount.exists());
    assert_eq!(
        fs::read_to_string(&reader.file_paths(row).unwrap()[0]).unwrap(),
        "original"
    );
    drop(writer);
    volume.attach();
    let writer = DatabaseWriter::open(&database).unwrap();
    assert_eq!(fs::read_dir(&pending).unwrap().count(), 0);
    assert_eq!(writer.recover_file_moves().unwrap(), Default::default());
    assert_eq!(
        writer.check_reference_health(id).unwrap(),
        ReferenceHealth::Ok
    );
    assert_eq!(reader.file_paths(reference).unwrap(), [renamed]);
    fs::write(&source, "replacement").unwrap();
    let restored = writer.put_back(moved).unwrap();
    assert_eq!(restored, [volume.mount.join("report 2.txt")]);
    assert_eq!(fs::read_to_string(&restored[0]).unwrap(), "original");
    assert_eq!(fs::read_to_string(&source).unwrap(), "replacement");
    assert!(reader.recent_items("library", 1).unwrap().is_empty());
    volume.detach();
}
