use std::{fs, path::Path};
use wdrop_lan::{Command, Event, Problem, Service, Status};
use wdrop_persistence::{DatabaseReader, DatabaseWriter, lan::Store};

// Closing the command channel lets the worker finish the queued commands and
// release its database before the next launch.
fn launch(database: &Path, commands: impl IntoIterator<Item = Command>) -> Vec<Status> {
    let (service, events) = Service::start(database.to_owned()).unwrap();
    for command in commands {
        assert!(service.send(command));
    }
    drop(service);
    let mut statuses = Vec::new();
    while let Ok(event) = events.recv_blocking() {
        match event {
            Event::Status(status) => statuses.push(status),
            Event::Copy(_) => panic!("unexpected copy on an unpaired device"),
        }
    }
    statuses
}

#[test]
fn sync_starts_off_and_both_toggle_states_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("wdrop.sqlite");
    assert!(launch(&database, []).iter().all(|s| !s.enabled));
    assert!(!Store::enabled(&database).unwrap());
    assert!(!dir.path().join("lan.identity").exists());

    let enabled = launch(&database, [Command::Enable(true)]);
    assert!(enabled.last().unwrap().enabled);
    assert!(Store::enabled(&database).unwrap());
    let restarted = launch(&database, [Command::Enable(false)]);
    assert!(restarted.first().unwrap().enabled);
    assert_eq!(restarted.last(), Some(&Status::default()));
    assert!(!Store::enabled(&database).unwrap());
    assert!(launch(&database, []).iter().all(|s| !s.enabled));
    check_local_history(&database);
}

fn check_local_history(database: &Path) {
    let writer = DatabaseWriter::open(database).unwrap();
    writer
        .save_clipboard_text("local sample", None, None)
        .unwrap()
        .unwrap();
    let reader = DatabaseReader::open(database).unwrap();
    let matches = reader.search_items("clipboard", "sample", 10).unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].search_text, "local sample");
    writer.clear_clipboard_history(None).unwrap();
    assert!(reader.recent_items("clipboard", 10).unwrap().is_empty());
}

#[test]
fn read_only_sync_storage_preserves_local_history_and_can_be_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("wdrop.sqlite");
    let sidecar = dir.path().join("lan.sqlite");
    assert!(
        launch(&database, [Command::Enable(true)])
            .last()
            .unwrap()
            .enabled
    );
    let permissions = fs::metadata(&sidecar).unwrap().permissions();
    let mut read_only = permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&sidecar, read_only).unwrap();
    let statuses = launch(&database, []);
    let fault = statuses.last().unwrap();
    assert!(!fault.enabled);
    assert_eq!(fault.problem, Some(Problem::Storage));
    check_local_history(&database);
    fs::set_permissions(&sidecar, permissions).unwrap();
    assert!(
        launch(&database, [Command::Enable(true)])
            .last()
            .unwrap()
            .enabled
    );
}

#[test]
fn corrupt_storage_can_be_repaired_without_restarting_the_service() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("wdrop.sqlite");
    let sidecar = dir.path().join("lan.sqlite");
    fs::write(&sidecar, b"invalid sqlite data").unwrap();
    let (service, events) = Service::start(database.clone()).unwrap();
    let Event::Status(fault) = events.recv_blocking().unwrap() else {
        panic!("expected storage error")
    };
    assert!(!fault.enabled);
    assert_eq!(fault.problem, Some(Problem::Storage));
    check_local_history(&database);
    fs::remove_file(sidecar).unwrap();
    assert!(service.send(Command::Enable(true)));
    drop(service);
    let Event::Status(recovered) = events.recv_blocking().unwrap() else {
        panic!("expected recovery")
    };
    assert!(recovered.enabled);
    assert_ne!(recovered.problem, Some(Problem::Storage));
    assert!(events.recv_blocking().is_err());
}
