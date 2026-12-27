//! Versioned, length-bounded messages over an authenticated Noise stream.
use crate::DeviceId;
use crate::connection::Packet;
use serde::{Serialize, de::DeserializeOwned};
use snow::{Builder, TransportState};
use std::{
    fs,
    io::{self, Read, Write},
    net::TcpStream,
    path::Path,
    time::Duration,
};
use uuid::Uuid;
use wdrop_persistence::lan::{MAX_MEDIA_BYTES, MAX_SELECTION};

const PROTOCOL: &str = "Noise_XX_25519_ChaChaPoly_SHA256";
const CHUNK: usize = 60_000;
const MAX_MESSAGE: usize = 6 * 1024 * 1024;
pub(crate) const TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Identity {
    pub key: DeviceId,
    secret: [u8; 32],
}

impl Identity {
    pub fn load(database: &Path) -> io::Result<Self> {
        let file = database.with_file_name("lan.identity");
        if !file.try_exists()? {
            let pair = Builder::new(PROTOCOL.parse().map_err(io::Error::other)?)
                .generate_keypair()
                .map_err(io::Error::other)?;
            let mut tmp =
                tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            tmp.write_all(&pair.private)?;
            tmp.write_all(&pair.public)?;
            tmp.as_file().sync_all()?;
            if let Err(err) = tmp.persist_noclobber(&file)
                && err.error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(err.error);
            }
        }
        let metadata = fs::symlink_metadata(&file)?;
        if !metadata.is_file() || metadata.len() != 64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut input = fs::File::open(file)?;
        let mut identity = Self {
            key: [0; 32],
            secret: [0; 32],
        };
        input.read_exact(&mut identity.secret)?;
        input.read_exact(&mut identity.key)?;
        Ok(identity)
    }
}

pub(crate) struct Channel {
    pub peer: DeviceId,
    pub code: String,
    pub ticket: Uuid,
    stream: TcpStream,
    noise: TransportState,
}

fn write_frame(stream: &mut TcpStream, data: &[u8]) -> io::Result<()> {
    let length = u16::try_from(data.len()).map_err(io::Error::other)?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(data)
}

fn read_frame(stream: &mut TcpStream, limit: usize) -> io::Result<Vec<u8>> {
    let mut prefix = [0; 2];
    stream.read_exact(&mut prefix)?;
    let length = usize::from(u16::from_be_bytes(prefix));
    if length == 0 || length > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut buf = vec![0; length];
    stream.read_exact(&mut buf)?;
    Ok(buf)
}

impl Channel {
    pub fn handshake(
        mut stream: TcpStream,
        identity: &Identity,
        expected: Option<DeviceId>,
    ) -> io::Result<Self> {
        // Accepted sockets inherit a non-blocking listener on BSD.
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let builder = Builder::new(PROTOCOL.parse().map_err(io::Error::other)?)
            .prologue(b"wdrop-lan/1")
            .map_err(io::Error::other)?
            .local_private_key(&identity.secret)
            .map_err(io::Error::other)?;
        let mut handshake = if expected.is_some() {
            builder.build_initiator()
        } else {
            builder.build_responder()
        }
        .map_err(io::Error::other)?;
        let mut buf = [0; 256];
        while !handshake.is_handshake_finished() {
            if handshake.is_my_turn() {
                let len = handshake
                    .write_message(&[], &mut buf)
                    .map_err(io::Error::other)?;
                write_frame(&mut stream, &buf[..len])?;
            } else {
                let data = read_frame(&mut stream, 256)?;
                handshake
                    .read_message(&data, &mut buf)
                    .map_err(io::Error::other)?;
            }
        }
        let peer: DeviceId = handshake
            .get_remote_static()
            .ok_or(io::ErrorKind::InvalidData)?
            .try_into()
            .map_err(io::Error::other)?;
        if peer == identity.key || expected.is_some_and(|key| key != peer) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let hash = handshake.get_handshake_hash();
        let digits = u32::from_be_bytes(hash[..4].try_into().unwrap()) % 100_000_000;
        let code = format!("{:04} {:04}", digits / 10000, digits % 10000);
        let ticket = Uuid::from_slice(&hash[4..20]).map_err(io::Error::other)?;
        let noise = handshake.into_transport_mode().map_err(io::Error::other)?;
        Ok(Self {
            peer,
            code,
            ticket,
            stream,
            noise,
        })
    }

    pub fn socket(&self) -> io::Result<TcpStream> {
        self.stream.try_clone()
    }

    pub fn send(&mut self, message: &impl Serialize) -> io::Result<()> {
        let payload = serde_json::to_vec(message)?;
        if payload.len() > MAX_MESSAGE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.send_bytes(&payload)
    }

    fn send_bytes(&mut self, payload: &[u8]) -> io::Result<()> {
        if payload.is_empty() {
            let mut encrypted = [0; 17];
            self.noise
                .write_message(&[0], &mut encrypted)
                .map_err(io::Error::other)?;
            return write_frame(&mut self.stream, &encrypted);
        }
        let mut chunks = payload.chunks(CHUNK).peekable();
        while let Some(bytes) = chunks.next() {
            let mut plain = Vec::with_capacity(bytes.len() + 1);
            plain.push(u8::from(chunks.peek().is_some()));
            plain.extend_from_slice(bytes);
            let mut encrypted = vec![0; plain.len() + 16];
            let len = self
                .noise
                .write_message(&plain, &mut encrypted)
                .map_err(io::Error::other)?;
            write_frame(&mut self.stream, &encrypted[..len])?;
        }
        Ok(())
    }

    pub fn receive<T: DeserializeOwned>(&mut self, limit: usize) -> io::Result<T> {
        Ok(serde_json::from_slice(&self.receive_bytes(limit)?)?)
    }

    fn receive_bytes(&mut self, limit: usize) -> io::Result<Vec<u8>> {
        let mut message = Vec::new();
        loop {
            let ciphertext = read_frame(&mut self.stream, CHUNK.min(limit) + 17)?;
            let mut buf = vec![0; ciphertext.len()];
            let count = self
                .noise
                .read_message(&ciphertext, &mut buf)
                .map_err(io::Error::other)?;
            if count == 0 || message.len() + count - 1 > limit || buf[0] > 1 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            message.extend_from_slice(&buf[1..count]);
            if buf[0] == 0 {
                return Ok(message);
            }
            if count != CHUNK + 1 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    }

    // Preserve the v1 JSON limit. Each negotiated attachment follows its
    // metadata on the same authenticated stream before the next receipt.
    pub fn send_packet(&mut self, packet: &mut Packet) -> io::Result<()> {
        self.send(packet)?;
        for part in packet.parts_mut() {
            self.send_bytes(&std::mem::take(&mut part.data))?;
        }
        Ok(())
    }

    pub fn packet(&mut self, media: bool) -> io::Result<Packet> {
        let mut packet: Packet = self.receive(MAX_MESSAGE)?;
        let mut remaining = MAX_MEDIA_BYTES;
        for (index, part) in packet.parts_mut().enumerate() {
            if !media || index >= MAX_SELECTION {
                return Err(io::ErrorKind::InvalidData.into());
            }
            part.data = self.receive_bytes(remaining)?;
            remaining -= part.data.len();
        }
        Ok(packet)
    }
}
