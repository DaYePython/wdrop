use crate::{
    Command, Confirmation, Device, DeviceId, Event, Network, Problem, RemoteCopy, Status,
    connection::{self, Action, Endpoint, Grant, Message, Packet, Request},
    discovery::{self, Directory, Discovery, Route},
    transport::Identity,
};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
use wdrop_persistence::{
    PersistenceError,
    lan::{CopyRef, Pair, Store},
};

const COPY_LIFETIME: Duration = Duration::from_secs(5);
const MAX_LINKS: usize = 16;

#[cfg(test)]
mod tests;

struct Pending {
    view: Confirmation,
    answer: mpsc::Sender<Grant>,
}

struct Link {
    peer: Option<DeviceId>,
    route: Route,
    socket: Option<TcpStream>,
    pair: Option<Pair>,
    confirmation: Option<Pending>,
    live: Arc<AtomicBool>,
    last_activity: Instant,
    outgoing: VecDeque<(Instant, Vec<CopyRef>)>,
    incoming: VecDeque<RemoteCopy>,
    sent: u64,
    received: u64,
}

impl Link {
    fn connected(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
        if let Some(socket) = &self.socket {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

pub(crate) struct Engine {
    identity: Arc<Identity>,
    name: String,
    store: Store,
    pairs: BTreeMap<DeviceId, Pair>,
    networks: Vec<Network>,
    selected: Option<String>,
    next_scan: Instant,
    listener: Option<TcpListener>,
    discovery: Option<Discovery>,
    directory: Directory,
    retry: BTreeMap<DeviceId, (Instant, usize)>,
    links: BTreeMap<Uuid, Link>,
    sender: connection::Sender,
    messages: mpsc::Receiver<(Uuid, Message)>,
    events: async_channel::Sender<Event>,
    problem: Option<Problem>,
}

impl Engine {
    pub fn open(
        database: &Path,
        events: async_channel::Sender<Event>,
    ) -> Result<Self, PersistenceError> {
        let identity = Arc::new(Identity::load(database)?);
        let store = Store::open(database, identity.key)?;
        let pairs = store.pairs()?.into_iter().map(|p| (p.peer, p)).collect();
        let name = discovery::device_name(&hostname::get().unwrap_or_default().to_string_lossy());
        let (sender, messages) = mpsc::channel();
        Ok(Self {
            identity,
            name,
            store,
            pairs,
            networks: Vec::new(),
            selected: None,
            next_scan: Instant::now(),
            listener: None,
            discovery: None,
            directory: Directory::default(),
            retry: BTreeMap::new(),
            links: BTreeMap::new(),
            sender,
            messages,
            events,
            problem: None,
        })
    }

    pub fn disable(self) -> Result<(), PersistenceError> {
        self.store.disable()
    }

    pub fn status(&self) -> Status {
        let mut devices = BTreeMap::new();
        for pair in self.pairs.values() {
            devices.insert(
                pair.peer,
                Device {
                    key: pair.peer,
                    name: pair.name.clone(),
                    route: None,
                    paired: true,
                    connected: false,
                    connecting: false,
                },
            );
        }
        for (&key, route) in self.directory.devices() {
            let device = devices.entry(key).or_insert_with(|| Device {
                key,
                name: route.name.clone(),
                route: None,
                paired: false,
                connected: false,
                connecting: false,
            });
            device.route = Some((route.network.clone(), *route.address.ip()));
        }
        let mut confirmations = Vec::new();
        for link in self.links.values() {
            if let Some(pending) = &link.confirmation {
                confirmations.push(pending.view.clone());
            }
            if let Some(peer) = &link.peer
                && let Some(device) = devices.get_mut(peer)
            {
                device.connected = link.connected();
                device.connecting = !link.connected();
                device.route = Some((link.route.network.clone(), *link.route.address.ip()));
                if let Some(pair) = &link.pair {
                    device.name = pair.name.clone();
                }
            }
        }
        Status {
            enabled: true,
            name: self.name.clone(),
            networks: self.networks.clone(),
            selected: self.selected.clone(),
            devices: devices.into_values().collect(),
            confirmations,
            problem: self.problem,
        }
    }

    pub fn command(&mut self, command: Command) {
        match command {
            Command::Enable(_) => {}
            Command::Select(name) => {
                self.selected = name;
                self.reset();
                self.next_scan = Instant::now();
            }
            Command::Refresh => {
                self.problem = None;
                self.next_scan = Instant::now();
                self.retry.clear();
                if let Some(discovery) = &mut self.discovery
                    && discovery.announce(true).is_err()
                {
                    self.discovery = None;
                }
            }
            Command::Pair(key) => {
                self.problem = None;
                if !self.pairs.contains_key(&key) {
                    self.connect(key, 0);
                }
            }
            Command::Decide(ticket, accept) => {
                if !accept {
                    for link in self.links.values() {
                        if let Some(pending) = &link.confirmation
                            && pending.view.ticket == ticket
                        {
                            if pending.answer.send(Grant::Reject).is_err()
                                && let Some(socket) = &link.socket
                            {
                                let _ = socket.shutdown(Shutdown::Both);
                            }
                            break;
                        }
                    }
                    self.links.retain(|_, link| {
                        link.confirmation
                            .as_ref()
                            .is_none_or(|p| p.view.ticket != ticket)
                    });
                    return;
                }
                for link in self.links.values_mut() {
                    if let Some(approval) = &mut link.confirmation
                        && approval.view.ticket == ticket
                        && !approval.view.approved
                    {
                        approval.view.approved = true;
                        let _ = approval.answer.send(Grant::Allow);
                        break;
                    }
                }
            }
            Command::Unpair(peer) => self.unpair(peer),
            Command::Copy(ids) => self.queue_copy(&ids, None),
            Command::CopyText { id, text } => self.queue_copy(&[id], Some(&text)),
            Command::CopySelection { ids, text } => self.queue_copy(&ids, Some(&text)),
        }
    }

    fn queue_copy(&mut self, ids: &[Uuid], exported: Option<&str>) {
        for link in self.links.values_mut().filter(|l| l.connected()) {
            let Some(pair) = &link.pair else { continue };
            match self.store.copy_refs(pair.peer, ids) {
                Ok(Some(items)) if link.outgoing.len() < 64 => {
                    if let Some(expected) = exported {
                        match self.store.copy_text(pair.peer, &items) {
                            Ok(Some(text)) if text == expected => {}
                            Ok(_) => continue,
                            Err(_) => {
                                self.problem = Some(Problem::Storage);
                                continue;
                            }
                        }
                    }
                    link.outgoing
                        .push_back((Instant::now() + COPY_LIFETIME, items));
                }
                Err(_) => self.problem = Some(Problem::Storage),
                _ => {}
            }
        }
    }

    fn unpair(&mut self, key: DeviceId) {
        self.links.retain(|_, l| l.peer != Some(key));
        self.retry.remove(&key);
        match self.store.unpair(key) {
            Ok(()) => {
                self.pairs.remove(&key);
            }
            Err(_) => self.problem = Some(Problem::Storage),
        }
    }

    fn reset(&mut self) {
        self.directory = Directory::default();
        self.links.clear();
        self.retry.clear();
        self.discovery = None;
        self.listener = None;
    }

    fn allowed(&self, network: &Network) -> bool {
        self.selected
            .as_ref()
            .is_none_or(|name| name == &network.name)
    }

    fn incoming_network(&self, local: Ipv4Addr, remote: Ipv4Addr) -> Option<&Network> {
        self.networks.iter().find(|network| {
            self.allowed(network)
                && network.ip == local
                && (network.contains(remote) || self.directory.has_route_on(network, remote))
        })
    }

    pub(crate) fn configure(&mut self, networks: Vec<Network>) -> io::Result<()> {
        if networks != self.networks {
            self.reset();
            self.networks = networks;
        }
        let active: Vec<_> = self
            .networks
            .iter()
            .filter(|n| self.allowed(n))
            .cloned()
            .collect();
        if active.is_empty() {
            return Err(io::ErrorKind::NetworkUnreachable.into());
        }
        if self.listener.is_none() {
            let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?;
            listener.set_nonblocking(true)?;
            self.listener = Some(listener);
        }
        if self.discovery.is_none() {
            let port = self.listener.as_ref().unwrap().local_addr()?.port();
            let mut discovery =
                Discovery::bind(&active, self.identity.key, self.name.clone(), port)?;
            discovery.announce(true)?;
            self.discovery = Some(discovery);
        }
        Ok(())
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        if now >= self.next_scan {
            self.next_scan = now + Duration::from_secs(3);
            let networks = discovery::interfaces().unwrap_or_default();
            if self.configure(networks).is_err() {
                self.problem = Some(Problem::Network)
            } else if self.problem == Some(Problem::Network) {
                self.problem = None;
            }
        }
        if let Some(discovery) = &mut self.discovery
            && discovery.poll(&mut self.directory, now).is_err()
        {
            self.problem = Some(Problem::Network);
            self.discovery = None;
        }
        self.directory.expire(now);
        self.accept();
        while let Ok((id, message)) = self.messages.try_recv() {
            self.process(id, message);
        }
        let events = &self.events;
        for link in self.links.values_mut() {
            Self::deliver_remote_copies(events, link);
        }
        self.links.retain(|_, link| {
            let timeout = if link.confirmation.is_some() {
                connection::CONFIRM_TIMEOUT + Duration::from_secs(6)
            } else {
                Duration::from_secs(12)
            };
            now.saturating_duration_since(link.last_activity) < timeout
        });
        self.reconnect(now);
    }

    fn reconnect(&mut self, now: Instant) {
        for key in self.pairs.keys().copied().collect::<Vec<_>>() {
            if self.links.values().any(|l| l.peer == Some(key))
                || self.directory.route(&key, 0).is_none()
            {
                continue;
            }
            // Only one side normally dials. The other can recover a one-sided
            // discovery or learn that its old pair has been revoked.
            let delay = if self.identity.key < key { 0 } else { 4 };
            let (due, attempt) = self
                .retry
                .entry(key)
                .or_insert((now + Duration::from_secs(delay), 0));
            if now >= *due {
                let index = *attempt;
                *attempt = attempt.wrapping_add(1);
                *due = now + Duration::from_secs(3 + delay);
                self.connect(key, index);
            }
        }
    }

    fn connect(&mut self, peer: DeviceId, attempt: usize) {
        if self.links.values().any(|link| link.peer == Some(peer)) {
            return;
        }
        let Some(route) = self.directory.route(&peer, attempt).cloned() else {
            return;
        };
        let session = self.pairs.get(&peer).map(|pair| pair.session);
        self.launch(
            Endpoint::Outgoing {
                route: route.clone(),
                peer,
                session,
            },
            Some(peer),
            route,
        );
    }

    fn accept(&mut self) {
        for _ in 0..8 {
            let Some(listener) = &self.listener else {
                break;
            };
            let Ok((socket, SocketAddr::V4(address))) = listener.accept() else {
                break;
            };
            let Ok(SocketAddr::V4(local)) = socket.local_addr() else {
                continue;
            };
            let Some(network) = self.incoming_network(*local.ip(), *address.ip()) else {
                continue;
            };
            let route = Route {
                network: network.clone(),
                address,
                name: String::new(),
                seen: Instant::now(),
            };
            self.launch(Endpoint::Incoming(socket), None, route);
        }
    }

    fn launch(&mut self, endpoint: Endpoint, peer: Option<DeviceId>, route: Route) {
        if self.links.len() >= MAX_LINKS {
            return;
        }
        let id = Uuid::new_v4();
        if connection::launch(
            id,
            endpoint,
            self.identity.clone(),
            self.name.clone(),
            self.sender.clone(),
        )
        .is_err()
        {
            self.problem = Some(Problem::Network);
            return;
        }
        self.links.insert(
            id,
            Link {
                peer,
                route,
                socket: None,
                pair: None,
                confirmation: None,
                live: Arc::new(AtomicBool::new(false)),
                last_activity: Instant::now(),
                outgoing: VecDeque::new(),
                incoming: VecDeque::new(),
                sent: 0,
                received: 0,
            },
        );
    }

    fn authorize(&self, link: &mut Link, request: Request) {
        let key = request.peer;
        if self.links.values().any(|other| other.peer == Some(key)) {
            let _ = request.answer.send(Grant::Reject);
            return;
        }
        link.peer = Some(key);
        link.socket = Some(request.socket);
        let name = discovery::device_name(&request.name);
        if let Some(session) = request.session {
            if self.pairs.get(&key).is_none_or(|p| p.session != session) {
                let _ = request.answer.send(Grant::UnknownPair);
                return;
            }
            let _ = request.answer.send(Grant::Allow);
        } else {
            let view = Confirmation {
                ticket: request.ticket,
                name: name.clone(),
                code: request.code,
                approved: false,
            };
            link.confirmation = Some(Pending {
                view,
                answer: request.answer,
            });
        }
        link.pair = Some(Pair {
            peer: key,
            name,
            session: request.session.unwrap_or(request.ticket),
        });
    }

    fn process(&mut self, id: Uuid, message: Message) {
        let Some(mut link) = self.links.remove(&id) else {
            return;
        };
        link.last_activity = Instant::now();
        match message {
            Message::Open(request) => self.authorize(&mut link, request),
            Message::Ready => {
                let Some(pair) = link.pair.clone() else {
                    return;
                };
                if let Some(confirmation) = link.confirmation.take() {
                    if !confirmation.view.approved {
                        return;
                    }
                    if self.store.pair(&pair).is_err() {
                        self.problem = Some(Problem::Storage);
                        return;
                    }
                    self.pairs.insert(pair.peer, pair.clone());
                }
                if self
                    .pairs
                    .get(&pair.peer)
                    .is_none_or(|p| p.session != pair.session)
                {
                    return;
                }
                self.retry.remove(&pair.peer);
                link.live.store(true, Ordering::Release);
                self.problem = None;
            }
            Message::Revoked => {
                if let Some(pair) = &link.pair
                    && self
                        .pairs
                        .get(&pair.peer)
                        .is_some_and(|p| p.session == pair.session)
                {
                    self.unpair(pair.peer);
                }
                return;
            }
            Message::Closed => {
                if !link.connected() && link.peer.is_some_and(|p| !self.pairs.contains_key(&p)) {
                    self.problem = Some(Problem::Pairing);
                }
                return;
            }
            Message::Exchange {
                received,
                ack,
                reply,
            } => {
                if !link.connected() {
                    return;
                }
                let Some(pair) = &link.pair else { return };
                if self.store.acknowledge(pair, &ack).is_err() {
                    self.problem = Some(Problem::Storage);
                    return;
                }
                match self.exchange(&mut link, received) {
                    Ok(packet) => {
                        let _ = reply.send(packet);
                    }
                    Err(_) => {
                        self.problem = Some(Problem::Storage);
                        return;
                    }
                }
            }
        }
        self.links.insert(id, link);
    }

    fn exchange(&self, link: &mut Link, packet: Packet) -> Result<Packet, PersistenceError> {
        let pair = link
            .pair
            .as_ref()
            .ok_or(PersistenceError::ItemUnavailable)?;
        self.store.receive(pair, &packet.changes)?;
        if let Some(action) = packet.copy
            && action.sequence > link.received
        {
            link.received = action.sequence;
            if let Some(text) = self.store.copy_text(pair.peer, &action.items)? {
                let copy = RemoteCopy {
                    text,
                    live: link.live.clone(),
                    expires: Instant::now() + COPY_LIFETIME,
                };
                link.incoming.push_back(copy);
            }
        }
        Self::deliver_remote_copies(&self.events, link);
        let pair = link
            .pair
            .as_ref()
            .ok_or(PersistenceError::ItemUnavailable)?;
        let changes = self.store.pending(pair.peer)?;
        let mut copy = None;
        // First deliver the data, then send a reference to the exact version.
        if changes.is_empty() {
            while let Some((expires, items)) = link.outgoing.pop_front() {
                if expires > Instant::now() && self.store.copy_text(pair.peer, &items)?.is_some() {
                    link.sent += 1;
                    copy = Some(Action {
                        sequence: link.sent,
                        items,
                    });
                    break;
                }
            }
        }
        Ok(Packet { changes, copy })
    }

    fn deliver_remote_copies(events: &async_channel::Sender<Event>, link: &mut Link) {
        while let Some(copy) = link.incoming.front() {
            if copy.text().is_none() {
                link.incoming.pop_front();
                continue;
            }
            if events.try_send(Event::Copy(copy.clone())).is_err() {
                break;
            }
            link.incoming.pop_front();
        }
    }
}
