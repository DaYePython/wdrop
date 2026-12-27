use crate::{
    DeviceId,
    discovery::Route,
    transport::{Channel, Identity, TIMEOUT},
};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Socket, Type};
use std::{
    io,
    net::{SocketAddrV4, TcpStream},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use uuid::Uuid;
use wdrop_persistence::lan::{Change, CopyRef, Part};

pub(crate) const CONFIRM_TIMEOUT: Duration = Duration::from_secs(90);

pub(crate) enum Endpoint {
    Outgoing {
        route: Route,
        peer: DeviceId,
        session: Option<Uuid>,
    },
    Incoming(TcpStream),
}

#[derive(Serialize, Deserialize)]
struct Hello {
    name: String,
    session: Option<Uuid>,
    #[serde(default)]
    media: bool,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) enum Grant {
    Allow,
    Reject,
    UnknownPair,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Action {
    pub sequence: u64,
    pub items: Vec<CopyRef>,
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Packet {
    pub changes: Vec<Change>,
    pub copy: Option<Action>,
}

impl Packet {
    pub fn parts_mut(&mut self) -> impl Iterator<Item = &mut Part> {
        self.changes
            .iter_mut()
            .filter_map(|change| change.value.as_mut())
            .flat_map(|value| value.body.parts_mut())
    }
}

pub(crate) struct Request {
    pub peer: DeviceId,
    pub media: bool,
    pub name: String,
    pub session: Option<Uuid>,
    pub ticket: Uuid,
    pub code: String,
    pub socket: TcpStream,
    pub answer: mpsc::Sender<Grant>,
}

pub(crate) enum Message {
    Open(Request),
    Ready,
    Revoked,
    Exchange {
        received: Packet,
        ack: Vec<Change>,
        reply: mpsc::Sender<Packet>,
    },
    Closed,
}

pub(crate) type Sender = mpsc::Sender<(Uuid, Message)>;

pub(crate) fn launch(
    id: Uuid,
    endpoint: Endpoint,
    local: Arc<Identity>,
    name: String,
    events: Sender,
) -> io::Result<()> {
    thread::Builder::new()
        .name("wdrop-lan-peer".into())
        .spawn(move || {
            let _ = run(endpoint, &local, name, |message| {
                events
                    .send((id, message))
                    .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
            });
            let _ = events.send((id, Message::Closed));
        })?;
    Ok(())
}

fn run(
    endpoint: Endpoint,
    local: &Identity,
    name: String,
    notify: impl Fn(Message) -> io::Result<()>,
) -> io::Result<()> {
    let (mut channel, hello, initiator) = match endpoint {
        Endpoint::Outgoing {
            route,
            peer,
            session,
        } => {
            let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
            socket.bind(&SocketAddrV4::new(route.network.ip, 0).into())?;
            socket.connect_timeout(&route.address.into(), Duration::from_secs(2))?;
            let mut channel = Channel::handshake(socket.into(), local, Some(peer))?;
            channel.send(&Hello {
                name,
                session,
                media: true,
            })?;
            let hello: Hello = channel.receive(1024)?;
            if hello.session != session {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            (channel, hello, true)
        }
        Endpoint::Incoming(stream) => {
            let mut channel = Channel::handshake(stream, local, None)?;
            let hello: Hello = channel.receive(1024)?;
            channel.send(&Hello {
                name,
                session: hello.session,
                media: true,
            })?;
            (channel, hello, false)
        }
    };
    let (answer, decision) = mpsc::channel();
    let socket = channel.socket()?;
    if hello.session.is_none() {
        socket.set_read_timeout(Some(CONFIRM_TIMEOUT + TIMEOUT))?;
    }
    notify(Message::Open(Request {
        peer: channel.peer,
        media: hello.media,
        name: hello.name,
        session: hello.session,
        ticket: channel.ticket,
        code: channel.code.clone(),
        socket: socket.try_clone()?,
        answer,
    }))?;
    let mut peer_grant = None;
    let grant = loop {
        match decision.recv_timeout(Duration::from_millis(25)) {
            Ok(grant) => break grant,
            Err(mpsc::RecvTimeoutError::Disconnected) => break Grant::Reject,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        socket.set_read_timeout(Some(Duration::from_millis(25)))?;
        let mut byte = [0; 1];
        match socket.peek(&mut byte) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                socket.set_read_timeout(Some(TIMEOUT))?;
                let received: Grant = channel.receive(128)?;
                if received != Grant::Allow {
                    return Ok(());
                }
                peer_grant = Some(received);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error),
        }
    };

    socket.set_read_timeout(Some(CONFIRM_TIMEOUT + TIMEOUT))?;
    channel.send(&grant)?;
    if grant != Grant::Allow {
        return Ok(());
    }
    match match peer_grant {
        Some(grant) => grant,
        None => channel.receive::<Grant>(128)?,
    } {
        Grant::UnknownPair if initiator && hello.session.is_some() => {
            return notify(Message::Revoked);
        }
        Grant::Allow => {}
        _ => return Ok(()),
    }
    socket.set_read_timeout(Some(TIMEOUT))?;
    notify(Message::Ready)?;
    // Alternating turns avoid two large writes blocking one another. A reply
    // acknowledges exactly the previous batch after the receiver's commit.
    let mut received: Packet = if initiator {
        Packet::default()
    } else {
        channel.packet(hello.media)?
    };
    let mut ack = Vec::new();
    loop {
        let idle = received.changes.is_empty() && received.copy.is_none();
        let (reply, next) = mpsc::channel();
        notify(Message::Exchange {
            received,
            ack,
            reply,
        })?;
        let mut outgoing = next
            .recv_timeout(TIMEOUT)
            .map_err(|_| io::ErrorKind::TimedOut)?;
        channel.send_packet(&mut outgoing)?;
        ack = outgoing.changes;
        if initiator && idle && ack.is_empty() && outgoing.copy.is_none() {
            thread::sleep(Duration::from_millis(300));
        }
        received = channel.packet(hello.media)?;
    }
}
