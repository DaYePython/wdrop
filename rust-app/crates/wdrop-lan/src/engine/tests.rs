use super::*;
use std::{
    net::{Ipv4Addr, SocketAddrV4, TcpListener},
    path::PathBuf,
    thread,
};
use tempfile::TempDir;
use wdrop_persistence::{DatabaseReader, DatabaseWriter, ItemSummary};

struct DeviceFixture {
    engine: Engine,
    events: async_channel::Receiver<Event>,
    db: PathBuf,
    _dir: TempDir,
}

fn loopback() -> Network {
    Network {
        name: "loopback-fixture".into(),
        ip: Ipv4Addr::LOCALHOST,
        prefix: 8,
    }
}

fn loopback_alias() -> Network {
    Network {
        name: "loopback-fixture-next".into(),
        ip: Ipv4Addr::LOCALHOST,
        prefix: 8,
    }
}

fn closed_loopback_route(template: &Route) -> Route {
    let port = {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.local_addr().unwrap().port()
    };
    Route {
        network: template.network.clone(),
        address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
        name: template.name.clone(),
        seen: Instant::now(),
    }
}

impl DeviceFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("wdrop.sqlite");
        let (tx, events) = async_channel::bounded(32);
        let mut engine = Engine::open(&db, tx).unwrap();
        engine.next_scan = Instant::now() + Duration::from_secs(120);
        engine.configure(vec![loopback()]).unwrap();
        Self {
            engine,
            events,
            db,
            _dir: dir,
        }
    }

    fn restart(&mut self) {
        let key = self.engine.identity.key;
        self.engine.reset();
        let (tx, events) = async_channel::bounded(32);
        self.events = events;
        self.engine = Engine::open(&self.db, tx).unwrap();
        assert_eq!(key, self.engine.identity.key);
        self.engine.next_scan = Instant::now() + Duration::from_secs(120);
        self.engine.configure(vec![loopback()]).unwrap();
    }

    fn save(&self, value: &str) {
        DatabaseWriter::open(&self.db)
            .unwrap()
            .save_clipboard_text(value, None, None)
            .unwrap();
    }
    fn items(&self) -> Vec<ItemSummary> {
        DatabaseReader::open(&self.db)
            .unwrap()
            .recent_items("clipboard", 20)
            .unwrap()
    }
    fn sees(&self, other: &Self) -> bool {
        self.engine
            .status()
            .devices
            .iter()
            .any(|d| d.key == other.engine.identity.key && d.route.is_some())
    }
    fn connected(&self) -> bool {
        self.engine.status().devices.iter().any(|d| d.connected)
    }
    fn decide(&mut self, allow: bool) {
        let ticket = self.engine.status().confirmations[0].ticket;
        self.engine.command(Command::Decide(ticket, allow));
    }
}

#[track_caller]
fn until(
    a: &mut DeviceFixture,
    b: &mut DeviceFixture,
    condition: impl Fn(&DeviceFixture, &DeviceFixture) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        a.engine.tick();
        b.engine.tick();
        if condition(a, b) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out, paired {:?}, connected {:?}, prompts {:?}, problems {:?}",
            [a.engine.pairs.len(), b.engine.pairs.len()],
            [a.connected(), b.connected()],
            [
                a.engine.status().confirmations.len(),
                b.engine.status().confirmations.len()
            ],
            [a.engine.problem, b.engine.problem]
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn cancelling_while_waiting_dismisses_both_prompts_and_invalidates_late_approval() {
    let mut a = DeviceFixture::new();
    let mut b = DeviceFixture::new();
    until(&mut a, &mut b, |a, b| a.sees(b) && b.sees(a));
    let prompts = |a: &DeviceFixture, b: &DeviceFixture| {
        a.engine.status().confirmations.len() == 1 && b.engine.status().confirmations.len() == 1
    };
    a.engine.command(Command::Pair(b.engine.identity.key));
    until(&mut a, &mut b, prompts);
    assert!(a.engine.pending_pairs.is_empty());
    assert!(b.engine.pending_pairs.is_empty());
    let old = b.engine.status().confirmations[0].ticket;
    a.decide(true);
    assert!(a.engine.status().confirmations[0].approved);
    assert!(!a.connected() && !b.connected());
    a.decide(false);
    let cancelled = Instant::now();
    until(&mut a, &mut b, |a, b| {
        if cancelled.elapsed() >= Duration::from_secs(2) {
            panic!(
                "peer prompt survived cancellation: {:?} {:?}",
                a.engine.status().confirmations,
                b.engine.status().confirmations
            );
        }
        a.engine.status().confirmations.is_empty() && b.engine.status().confirmations.is_empty()
    });
    let quiet_until = Instant::now() + Duration::from_millis(700);
    while Instant::now() < quiet_until {
        a.engine.tick();
        b.engine.tick();
        assert!(a.engine.pending_pairs.is_empty());
        assert!(b.engine.pending_pairs.is_empty());
        assert!(a.engine.links.is_empty());
        assert!(b.engine.links.is_empty());
        thread::sleep(Duration::from_millis(10));
    }
    b.engine.command(Command::Pair(a.engine.identity.key));
    until(&mut a, &mut b, prompts);
    let left = &a.engine.status().confirmations[0].code;
    let right = &b.engine.status().confirmations[0].code;
    assert_eq!(left, right);
    assert_eq!(left.bytes().filter(u8::is_ascii_digit).count(), 8);
    assert!(
        left.bytes()
            .all(|digit| digit.is_ascii_digit() || digit == b' ')
    );
    b.engine.command(Command::Decide(old, true));
    assert!(!b.engine.status().confirmations[0].approved);
    a.decide(true);
    b.decide(true);
    until(&mut a, &mut b, |a, b| a.connected() && b.connected());
}

#[test]
fn first_pairing_retries_after_blocked_attempt_until_peer_accepts() {
    let mut a = DeviceFixture::new();
    let mut b = DeviceFixture::new();
    let peer = b.engine.identity.key;
    until(&mut a, &mut b, |a, b| a.sees(b) && b.sees(a));

    let actual = a.engine.directory.route(&peer, 0).unwrap().clone();
    a.engine.discovery = None;
    a.engine.directory = Directory::default();
    a.engine
        .directory
        .record(peer, closed_loopback_route(&actual));

    a.engine.command(Command::Pair(peer));
    let failed = Instant::now() + Duration::from_secs(2);
    loop {
        a.engine.tick();
        b.engine.tick();
        if a.engine.links.is_empty()
            && a.engine
                .pending_pairs
                .get(&peer)
                .is_some_and(|attempt| attempt.attempt > 0)
        {
            break;
        }
        assert!(
            Instant::now() < failed,
            "first pairing attempt did not fail"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(a.engine.problem, None);
    assert!(
        a.engine
            .status()
            .devices
            .iter()
            .any(|device| device.key == peer && device.connecting)
    );

    let mut restored = actual;
    restored.seen = Instant::now();
    a.engine.directory = Directory::default();
    a.engine.directory.record(peer, restored);

    until(&mut a, &mut b, |a, b| {
        !a.engine.status().confirmations.is_empty() && !b.engine.status().confirmations.is_empty()
    });
    assert_eq!(a.engine.problem, None);
    assert_eq!(b.engine.problem, None);
    assert!(a.engine.pending_pairs.is_empty());
    assert!(b.engine.pending_pairs.is_empty());
    assert_eq!(
        a.engine
            .links
            .values()
            .filter(|link| link.peer == Some(peer))
            .count(),
        1
    );

    a.decide(true);
    b.decide(true);
    until(&mut a, &mut b, |a, b| a.connected() && b.connected());
}

#[test]
fn first_pairing_reports_failure_only_after_retry_window_expires() {
    let mut a = DeviceFixture::new();
    let mut b = DeviceFixture::new();
    let peer = b.engine.identity.key;
    until(&mut a, &mut b, |a, b| a.sees(b) && b.sees(a));

    let actual = a.engine.directory.route(&peer, 0).unwrap().clone();
    a.engine.discovery = None;
    a.engine.directory = Directory::default();
    a.engine
        .directory
        .record(peer, closed_loopback_route(&actual));

    a.engine.command(Command::Pair(peer));
    let failed = Instant::now() + Duration::from_secs(2);
    loop {
        a.engine.tick();
        b.engine.tick();
        if a.engine.links.is_empty() && a.engine.pending_pairs.contains_key(&peer) {
            break;
        }
        assert!(
            Instant::now() < failed,
            "first pairing attempt did not fail"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(a.engine.problem, None);
    a.engine.pending_pairs.get_mut(&peer).unwrap().deadline = Instant::now();
    a.engine.tick();
    assert_eq!(a.engine.problem, Some(Problem::Pairing));
    assert!(!a.engine.pending_pairs.contains_key(&peer));
    assert!(a.engine.links.is_empty());
    assert!(
        !a.engine
            .status()
            .devices
            .iter()
            .any(|device| device.key == peer && device.connecting)
    );
}

#[test]
fn multicast_pair_reject_replay_reconnect_copy_and_unpair() {
    let mut a = DeviceFixture::new();
    let mut b = DeviceFixture::new();
    let peer = b.engine.identity.key;
    until(&mut a, &mut b, |a, b| a.sees(b) && b.sees(a));
    a.engine.command(Command::Pair(peer));
    until(&mut a, &mut b, |a, b| {
        !a.engine.status().confirmations.is_empty() && !b.engine.status().confirmations.is_empty()
    });
    a.decide(true);
    b.decide(false);
    until(&mut a, &mut b, |a, b| {
        a.engine.links.is_empty() && b.engine.links.is_empty()
    });
    assert!(a.engine.pairs.is_empty() && b.engine.pairs.is_empty());
    a.save("pre-pair");
    a.engine.command(Command::Pair(peer));
    until(&mut a, &mut b, |a, b| {
        !a.engine.status().confirmations.is_empty() && !b.engine.status().confirmations.is_empty()
    });
    assert_eq!(
        a.engine.status().confirmations[0].code,
        b.engine.status().confirmations[0].code
    );
    a.decide(true);
    b.decide(true);
    until(&mut a, &mut b, |a, b| a.connected() && b.connected());
    a.save("live");
    until(&mut a, &mut b, |_, b| !b.items().is_empty());
    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].search_text, "live");
    a.engine
        .command(Command::Copy(vec![a.items()[0].id.unwrap()]));
    until(&mut a, &mut b, |_, b| !b.events.is_empty());
    let Event::Copy(event) = b.events.try_recv().unwrap() else {
        panic!("copy missing")
    };
    assert_eq!(event.text(), Some("live"));
    // Deliver the same action again in the same authenticated session.
    let items = a
        .engine
        .store
        .copy_refs(peer, &[a.items()[0].id.unwrap()])
        .unwrap()
        .unwrap();
    let id = *b.engine.links.keys().next().unwrap();
    let mut link = b.engine.links.remove(&id).unwrap();
    let replay = Packet {
        changes: Vec::new(),
        copy: Some(Action { sequence: 1, items }),
    };
    let reply = b.engine.exchange(&mut link, replay).unwrap();
    assert!(reply.copy.is_none() && b.events.is_empty());
    b.engine.links.insert(id, link);
    b.engine.reset();
    assert!(event.text().is_none());
    until(&mut a, &mut b, |a, _| !a.connected());
    a.save(&"disconnected".repeat(7000));
    a.engine
        .command(Command::Copy(vec![a.items()[0].id.unwrap()]));
    b.restart();
    a.engine.discovery.as_mut().unwrap().announce(true).unwrap();
    until(&mut a, &mut b, |a, b| {
        a.connected() && b.connected() && b.items().len() == 2
    });
    until(&mut a, &mut b, |a, b| {
        a.engine
            .store
            .pending(b.engine.identity.key)
            .unwrap()
            .is_empty()
    });
    assert!(a.events.is_empty() && b.events.is_empty());
    let formats = DatabaseReader::open(&b.db)
        .unwrap()
        .representations(b.items()[0].row_id)
        .unwrap();
    assert_eq!(formats[0].data, "disconnected".repeat(7000).as_bytes());
    a.engine.command(Command::Unpair(peer));
    a.save("local again");
    until(&mut a, &mut b, |a, b| {
        a.engine.pairs.is_empty() && b.engine.pairs.is_empty()
    });
    assert_eq!(b.items().len(), 2);
    assert!(!a.connected() && !b.connected());
}

#[test]
fn paired_media_sync_survives_reconnect_and_copy_exports_local_files() {
    let mut a = DeviceFixture::new();
    let mut b = DeviceFixture::new();
    let peer = b.engine.identity.key;
    until(&mut a, &mut b, |a, b| a.sees(b) && b.sees(a));
    a.engine.command(Command::Pair(peer));
    until(&mut a, &mut b, |a, b| {
        !a.engine.status().confirmations.is_empty() && !b.engine.status().confirmations.is_empty()
    });
    a.decide(true);
    b.decide(true);
    until(&mut a, &mut b, |a, b| a.connected() && b.connected());

    let formats = [wdrop_persistence::Representation {
        item_index: 0,
        type_id: "public.png".into(),
        data: vec![137, 80, 78, 71, 13, 10, 26, 10, 255, 0, 1],
    }];
    DatabaseWriter::open(&a.db)
        .unwrap()
        .save_clipboard(&formats, None, None)
        .unwrap();
    until(&mut a, &mut b, |a, b| {
        a.engine.store.pending(peer).unwrap().is_empty()
            && b.items().iter().any(|item| item.kind == "image")
    });
    let image = b
        .items()
        .into_iter()
        .find(|item| item.kind == "image")
        .unwrap();
    let image_data = DatabaseReader::open(&b.db)
        .unwrap()
        .representations(image.row_id)
        .unwrap();
    assert_eq!(image_data, formats);
    let image_item = a
        .items()
        .into_iter()
        .find(|item| item.kind == "image")
        .unwrap();
    let image_reader = DatabaseReader::open(&a.db).unwrap();
    let image_export = image_reader
        .clipboard_export(&[image_item.clone()], false, &a._dir.path().join("outbox"))
        .unwrap();
    a.engine
        .command(Command::from_export(&[image_item], &image_export).unwrap());

    let until_copy = |a: &mut DeviceFixture, b: &mut DeviceFixture| {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            a.engine.tick();
            b.engine.tick();
            if let Ok(Event::Copy(copy)) = b.events.try_recv() {
                return copy;
            }
            assert!(Instant::now() < deadline, "media clipboard copy timed out");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let image_copy = until_copy(&mut a, &mut b);
    assert_eq!(image_copy.formats(), Some(formats.as_slice()));

    let source = tempfile::tempdir().unwrap();
    let file = source.path().join("remote export.txt");
    let expected = vec![b'c'; 120_001];
    std::fs::write(&file, &expected).unwrap();
    DatabaseWriter::open(&a.db)
        .unwrap()
        .save_clipboard_files(&[file], None, None)
        .unwrap();
    until(&mut a, &mut b, |a, b| {
        a.engine.store.pending(peer).unwrap().is_empty()
            && b.items().iter().any(|item| item.is_file)
    });
    let received = b.items().into_iter().find(|item| item.is_file).unwrap();
    let reader = DatabaseReader::open(&b.db).unwrap();
    let path = reader.file_paths(received.row_id).unwrap().remove(0);
    assert_eq!(std::fs::read(path).unwrap(), expected);
    let file_item = a.items().into_iter().find(|item| item.is_file).unwrap();
    let file_reader = DatabaseReader::open(&a.db).unwrap();
    let file_export = file_reader
        .clipboard_export(&[file_item.clone()], false, &a._dir.path().join("outbox"))
        .unwrap();
    a.engine
        .command(Command::from_export(&[file_item], &file_export).unwrap());
    let file_copy = until_copy(&mut a, &mut b);
    let [url] = file_copy.formats().unwrap() else {
        panic!("file copy did not produce one URL")
    };
    assert_eq!(url.type_id, "public.file-url");
    assert!(
        std::str::from_utf8(&url.data)
            .unwrap()
            .starts_with("file://")
    );
}

#[test]
fn delayed_copy_cannot_substitute_an_edit_for_the_exported_text() {
    check_delayed_copy(false);
}

#[test]
fn delayed_selection_cannot_substitute_an_edit_for_the_exported_text() {
    check_delayed_copy(true);
}

fn check_delayed_copy(multiple: bool) {
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let db = left.path().join("wdrop.sqlite");
    let (events, _) = async_channel::bounded(8);
    let mut sender = Engine::open(&db, events).unwrap();
    let (events, received) = async_channel::bounded(8);
    let mut receiver = Engine::open(&right.path().join("wdrop.sqlite"), events.clone()).unwrap();
    let session = Uuid::new_v4();
    let a = sender.identity.key;
    let b = receiver.identity.key;
    // Stand in for the authenticated transport and drive each exchange explicitly.
    for (engine, peer) in [(&mut sender, b), (&mut receiver, a)] {
        let pair = Pair {
            peer,
            name: "fixture".into(),
            session,
        };
        engine.store.pair(&pair).unwrap();
        engine.pairs.insert(peer, pair.clone());
        engine.links.insert(
            session,
            Link {
                media: true,
                peer: Some(peer),
                route: Route {
                    network: loopback(),
                    address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4242),
                    name: pair.name.clone(),
                    seen: Instant::now(),
                },
                socket: None,
                pair: Some(pair),
                confirmation: None,
                live: Arc::new(AtomicBool::new(false)),
                last_activity: Instant::now(),
                outgoing: VecDeque::new(),
                incoming: VecDeque::new(),
                sent: 0,
                received: 0,
            },
        );
        engine.process(session, Message::Ready);
    }
    let exchange = |engine: &mut Engine, received, ack| {
        let (reply, packet) = mpsc::channel();
        engine.process(
            session,
            Message::Exchange {
                received,
                ack,
                reply,
            },
        );
        packet.recv().unwrap()
    };
    let writer = DatabaseWriter::open(&db).unwrap();
    writer.save_clipboard_text("copied", None, None).unwrap();
    if multiple {
        writer.save_clipboard_text("second", None, None).unwrap();
    }
    let reader = DatabaseReader::open(&db).unwrap();
    let mut items = reader.recent_items("clipboard", 2).unwrap();
    items.sort_by_key(|item| item.row_id);
    let exported = reader.clipboard_export(&items, false, left.path()).unwrap();
    let expected = if multiple { "copied\nsecond" } else { "copied" };
    assert_eq!(exported.formats[0].data, expected.as_bytes());
    let command = Command::from_export(&items, &exported).unwrap();
    writer
        .manage(
            &[(items[0].row_id, items[0].id.unwrap())],
            wdrop_persistence::ManagementAction::EditText("edited".into()),
        )
        .unwrap();
    sender.command(command);
    let history = exchange(&mut sender, Packet::default(), vec![]);
    let ack = history.changes.clone();
    let reply = exchange(&mut receiver, history, vec![]);
    assert!(received.is_empty());
    let action = exchange(&mut sender, reply, ack.clone());
    let reply = exchange(&mut receiver, action, vec![]);
    assert!(received.is_empty(), "an edit replaced the user's copy");

    let fresh = reader.clipboard_export(&items, false, left.path()).unwrap();
    sender.command(Command::from_export(&items, &fresh).unwrap());
    let action = exchange(
        &mut sender,
        reply,
        if multiple { ack.clone() } else { vec![] },
    );
    let reply = exchange(&mut receiver, action, vec![]);
    let Event::Copy(copy) = received.try_recv().unwrap() else {
        panic!("missing explicit copy")
    };
    let expected = if multiple { "edited\nsecond" } else { "edited" };
    assert_eq!(copy.text(), Some(expected));
    assert!(received.is_empty());

    if multiple {
        let reversed = [items[1].clone(), items[0].clone()];
        let reordered = reader
            .clipboard_export(&reversed, false, left.path())
            .unwrap();
        sender.command(Command::from_export(&reversed, &reordered).unwrap());
        let next = exchange(&mut sender, reply, vec![]);
        assert_eq!(next.copy.as_ref().unwrap().sequence, 2);
        let reply = exchange(&mut receiver, next, vec![]);
        let Event::Copy(copy) = received.try_recv().unwrap() else {
            panic!("missing reordered copy")
        };
        assert_eq!(copy.text(), Some("second\nedited"));

        exchange(
            &mut receiver,
            Packet {
                changes: Vec::new(),
                copy: Some(Action {
                    sequence: 1,
                    items: Vec::new(),
                }),
            },
            vec![],
        );
        assert!(received.is_empty(), "a stale operation was replayed");
        let _ = reply;
    }
}

#[test]
fn remote_copy_retries_when_the_ui_event_queue_is_full() {
    let (events, received) = async_channel::bounded(1);
    let live = Arc::new(AtomicBool::new(true));
    events.try_send(Event::Status(Status::default())).unwrap();
    let now = Instant::now();
    let network = loopback();
    let mut link = Link {
        media: true,
        peer: None,
        route: Route {
            network: network.clone(),
            address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4242),
            name: "peer".into(),
            seen: now,
        },
        socket: None,
        pair: None,
        confirmation: None,
        live: live.clone(),
        last_activity: now,
        outgoing: VecDeque::new(),
        incoming: VecDeque::from([RemoteCopy {
            formats: Arc::from([wdrop_persistence::Representation::plain_text(
                "delivered once",
            )]),
            live,
            expires: now + COPY_LIFETIME,
        }]),
        sent: 0,
        received: 0,
    };

    Engine::deliver_remote_copies(&events, &mut link);
    assert_eq!(link.incoming.len(), 1);
    assert!(matches!(received.try_recv().unwrap(), Event::Status(_)));
    Engine::deliver_remote_copies(&events, &mut link);

    let Event::Copy(copy) = received.try_recv().unwrap() else {
        panic!("pending copy was not retried after queue space became available")
    };
    assert_eq!(copy.text(), Some("delivered once"));
    assert!(link.incoming.is_empty() && received.is_empty());
}

#[test]
fn mixed_selection_does_not_queue_only_the_exported_text_for_a_peer() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    writer
        .save_clipboard_text("shared text", None, None)
        .unwrap();
    let file = dir.path().join("local.txt");
    std::fs::write(&file, "private").unwrap();
    writer.save_clipboard_files(&[file], None, None).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let selected = reader.recent_items("clipboard", 2).unwrap();
    assert_eq!(selected.len(), 2);
    let export = reader
        .clipboard_export(&selected, false, dir.path())
        .unwrap();
    assert_eq!(export.included.len(), 1);
    assert_eq!(export.formats[0].data, b"shared text");
    assert!(Command::from_export(&selected, &export).is_none());
}

#[test]
fn restart_after_lost_reply_replays_only_current_history_without_copying() {
    let mut a = DeviceFixture::new();
    let mut b = DeviceFixture::new();
    let peer = b.engine.identity.key;
    until(&mut a, &mut b, |a, b| a.sees(b) && b.sees(a));
    a.engine.command(Command::Pair(peer));
    until(&mut a, &mut b, |a, b| {
        !a.engine.status().confirmations.is_empty() && !b.engine.status().confirmations.is_empty()
    });
    a.decide(true);
    b.decide(true);
    until(&mut a, &mut b, |a, b| a.connected() && b.connected());

    a.save("delete while offline");
    let deleted = a.items()[0].row_id;
    let body = "across frames ".repeat(5000);
    a.save(&body);
    // B commits on its tick. Stop before A's next tick can consume the reply.
    until(&mut a, &mut b, |_, b| b.items().len() == 2);
    a.engine.reset();
    b.engine.reset();
    assert_eq!(a.engine.store.pending(peer).unwrap().len(), 2);
    let received = b
        .items()
        .into_iter()
        .find(|i| i.search_text.starts_with("across frames"))
        .unwrap();
    a.save("offline draft");
    let draft = &a.items()[0];
    let writer = DatabaseWriter::open(&a.db).unwrap();
    writer
        .manage(
            &[(draft.row_id, draft.id.unwrap())],
            wdrop_persistence::ManagementAction::EditText("final edit".into()),
        )
        .unwrap();
    writer.mark_deleted(&[deleted]).unwrap();
    drop(writer);
    a.engine.command(Command::Copy(vec![draft.id.unwrap()]));

    a.restart();
    b.restart();
    until(&mut a, &mut b, |a, b| {
        a.connected() && b.connected() && a.engine.store.pending(peer).unwrap().is_empty()
    });
    let history = b.items();
    assert_eq!(history.len(), 2);
    assert!(history.iter().any(|i| i.search_text == "final edit"));
    assert!(history.iter().any(|i| i.id == received.id));
    let formats = DatabaseReader::open(&b.db)
        .unwrap()
        .representations(received.row_id)
        .unwrap();
    assert_eq!(formats[0].data, body.as_bytes());
    assert!(a.events.is_empty() && b.events.is_empty());
}

#[test]
fn simultaneous_restart_reauthenticates_on_refreshed_routes_once() {
    let mut a = DeviceFixture::new();
    let mut b = DeviceFixture::new();
    let a_key = a.engine.identity.key;
    let b_key = b.engine.identity.key;
    until(&mut a, &mut b, |a, b| a.sees(b) && b.sees(a));

    a.engine.command(Command::Pair(b_key));
    until(&mut a, &mut b, |a, b| {
        !a.engine.status().confirmations.is_empty() && !b.engine.status().confirmations.is_empty()
    });
    assert_eq!(
        a.engine.status().confirmations[0].code,
        b.engine.status().confirmations[0].code
    );
    a.decide(true);
    b.decide(true);
    until(&mut a, &mut b, |a, b| a.connected() && b.connected());
    let a_session = a.engine.pairs[&b_key].session;
    let b_session = b.engine.pairs[&a_key].session;

    a.engine.configure(vec![loopback_alias()]).unwrap();
    b.engine.configure(vec![loopback_alias()]).unwrap();
    until(&mut a, &mut b, |a, b| {
        a.connected()
            && b.connected()
            && a.engine
                .directory
                .route(&b_key, 0)
                .is_some_and(|route| route.network.name == "loopback-fixture-next")
            && b.engine
                .directory
                .route(&a_key, 0)
                .is_some_and(|route| route.network.name == "loopback-fixture-next")
    });

    a.restart();
    b.restart();
    until(&mut a, &mut b, |a, b| a.connected() && b.connected());

    assert_eq!(a.engine.pairs[&b_key].session, a_session);
    assert_eq!(b.engine.pairs[&a_key].session, b_session);
    assert_eq!(
        a.engine
            .links
            .values()
            .filter(|link| link.peer == Some(b_key) && link.connected())
            .count(),
        1
    );
    assert_eq!(
        b.engine
            .links
            .values()
            .filter(|link| link.peer == Some(a_key) && link.connected())
            .count(),
        1
    );
    assert_eq!(
        a.engine.directory.route(&b_key, 0).unwrap().address.port(),
        b.engine
            .listener
            .as_ref()
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    );
}

#[test]
fn selecting_a_missing_interface_does_not_fall_back_to_other_networks() {
    let mut fixture = DeviceFixture::new();
    let engine = &mut fixture.engine;
    engine.command(Command::Select(Some("unavailable".into())));
    assert!(engine.configure(vec![loopback()]).is_err());
    assert!(engine.discovery.is_none() && engine.listener.is_none());
    engine.command(Command::Select(Some(loopback().name)));
    engine.configure(vec![loopback()]).unwrap();
    assert!(engine.discovery.is_some());
    assert!(engine.configure(Vec::new()).is_err());
    assert!(engine.listener.is_none());
    engine.command(Command::Select(None));
    engine.configure(vec![loopback()]).unwrap();
    assert!(engine.discovery.is_some());
}

#[test]
fn accepts_a_discovered_peer_over_its_selected_tailscale_host_route() {
    let mut fixture = DeviceFixture::new();
    let network = Network {
        name: "utun3".into(),
        ip: Ipv4Addr::new(100, 102, 108, 43),
        prefix: 32,
    };
    let peer_ip = Ipv4Addr::new(100, 97, 208, 15);
    fixture.engine.networks = vec![network.clone()];
    fixture.engine.selected = Some(network.name.clone());
    fixture.engine.directory.record(
        [7; 32],
        Route {
            network: network.clone(),
            address: SocketAddrV4::new(peer_ip, 4242),
            name: "paired device".into(),
            seen: Instant::now(),
        },
    );

    assert!(!network.contains(peer_ip));
    assert_eq!(
        fixture.engine.incoming_network(network.ip, peer_ip),
        Some(&network)
    );
    assert!(
        fixture
            .engine
            .incoming_network(network.ip, Ipv4Addr::new(100, 97, 208, 16))
            .is_none()
    );
    fixture.engine.selected = Some("en1".into());
    assert!(
        fixture
            .engine
            .incoming_network(network.ip, peer_ip)
            .is_none()
    );
}

#[test]
fn refresh_discovers_only_valid_peers_until_their_beacons_expire() {
    // The sender's startup announcement precedes the receiver joining the group.
    let mut sender = DeviceFixture::new();
    let mut receiver = DeviceFixture::new();
    let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket2::SockRef::from(&socket)
        .set_multicast_if_v4(&Ipv4Addr::LOCALHOST)
        .unwrap();
    let invalid_key = [42u8; 32];
    let mut malformed = serde_json::to_vec(&serde_json::json!({
        "service": "wdrop-lan/1", "key": invalid_key, "name": "invalid",
        "port": 12345, "probe": false
    }))
    .unwrap();
    // Truncating the datagram at 1024 bytes would leave valid JSON.
    malformed.resize(1024, b' ');
    malformed.push(b'!');
    socket.send_to(&malformed, "239.255.87.68:48761").unwrap();

    sender.engine.command(Command::Refresh);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !receiver.sees(&sender) {
        receiver.engine.tick();
        assert!(
            Instant::now() < deadline,
            "refresh did not announce immediately"
        );
        thread::sleep(Duration::from_millis(10));
    }
    for device in receiver.engine.status().devices {
        assert_ne!(device.key, invalid_key, "accepted malformed beacon");
        assert_ne!(device.key, receiver.engine.identity.key);
        assert!(!device.paired);
    }
    thread::sleep(Duration::from_secs(10));
    receiver.engine.tick();
    assert!(!receiver.sees(&sender));
    assert!(receiver.items().is_empty());
}
