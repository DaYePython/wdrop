//! A routed tailnet does not forward link-local multicast. Ask the local
//! Tailscale client for online addresses, then send the usual wdrop beacon.
use super::{Network, PORT};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(super) fn candidate(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    first == 100 && (64..=127).contains(&second)
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "BackendState")]
    state: String,
    #[serde(rename = "TailscaleIPs")]
    ips: Vec<IpAddr>,
    #[serde(rename = "Peer")]
    peers: Option<BTreeMap<String, Peer>>,
}

#[derive(Deserialize)]
struct Peer {
    #[serde(rename = "Online", default)]
    online: bool,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<IpAddr>>,
}

pub(super) fn online_peers(bytes: &[u8], local: Ipv4Addr) -> Option<BTreeSet<Ipv4Addr>> {
    let status: Status = serde_json::from_slice(bytes).ok()?;
    if status.state != "Running" || !status.ips.contains(&IpAddr::V4(local)) {
        return None;
    }
    let mut peers = BTreeSet::new();
    for peer in status
        .peers
        .unwrap_or_default()
        .into_values()
        .filter(|p| p.online)
    {
        for addr in peer.ips.unwrap_or_default() {
            if let IpAddr::V4(ip) = addr
                && candidate(ip)
                && ip != local
            {
                peers.insert(ip);
            }
        }
    }
    Some(peers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_only_online_unique_tailnet_ipv4_peers() {
        let status = br#"{
            "BackendState":"Running", "TailscaleIPs":["100.64.1.2", "fd00::2"],
            "Peer": {
                "device1":{"Online":true,"TailscaleIPs":["100.97.208.15", "fd00::3"]},
                "device2":{"Online":false,"TailscaleIPs":["100.97.208.16"]},
                "device3":{"Online":true,"TailscaleIPs":["192.168.1.8", "100.64.1.2"]},
                "device4":{"Online":true,"TailscaleIPs":["100.97.208.15"]}
            }
        }"#;
        let local = Ipv4Addr::new(100, 64, 1, 2);
        let peers = online_peers(status, local).unwrap();
        assert_eq!(
            peers.into_iter().collect::<Vec<_>>(),
            [Ipv4Addr::new(100, 97, 208, 15)]
        );
        assert!(online_peers(status, Ipv4Addr::new(100, 64, 1, 3)).is_none());
        assert!(online_peers(b"{}", local).is_none());
    }
}

fn client() -> Option<PathBuf> {
    #[cfg(windows)]
    let paths = [PathBuf::from(std::env::var_os("ProgramFiles")?).join(r"Tailscale\tailscale.exe")];
    #[cfg(not(windows))]
    let paths = [
        "/opt/homebrew/bin/tailscale",
        "/usr/local/bin/tailscale",
        "/usr/bin/tailscale",
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
    ]
    .map(PathBuf::from);
    paths.into_iter().find(|p| p.is_file())
}

struct Lookup {
    child: Child,
    result: mpsc::Receiver<Option<BTreeSet<Ipv4Addr>>>,
    deadline: Instant,
}

impl Drop for Lookup {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Lookup {
    fn start(local: Ipv4Addr) -> io::Result<Self> {
        let mut cmd = Command::new(client().ok_or(io::ErrorKind::NotFound)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let (send, result) = mpsc::channel();
        let child = cmd
            .args(["status", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut lookup = Self {
            child,
            result,
            deadline: Instant::now() + Duration::from_secs(4),
        };
        let pipe = lookup.child.stdout.take().unwrap();
        thread::Builder::new()
            .name("wdrop-tailnet-status".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let peers = pipe
                    .take(8 * 1024 * 1024)
                    .read_to_end(&mut bytes)
                    .ok()
                    .and_then(|_| online_peers(&bytes, local));
                let _ = send.send(peers);
            })?;
        Ok(lookup)
    }
}

pub(super) struct Tailnet {
    pub network: Network,
    socket: UdpSocket,
    peers: BTreeSet<Ipv4Addr>,
    lookup: Option<Lookup>,
    next: Instant,
    available: bool,
}

impl Tailnet {
    pub fn bind(network: &Network) -> io::Result<Self> {
        let socket = UdpSocket::bind((network.ip, 0))?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            network: network.clone(),
            socket,
            peers: BTreeSet::new(),
            lookup: None,
            next: Instant::now(),
            available: false,
        })
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        self.peers.contains(&ip)
    }

    pub fn refresh(&mut self) {
        if self.lookup.is_none() {
            self.next = Instant::now() + Duration::from_secs(15);
            self.lookup = Lookup::start(self.network.ip).ok();
            if self.lookup.is_none() {
                self.available = false;
                self.peers.clear();
            }
        }
    }

    pub fn poll(&mut self, now: Instant) -> bool {
        if now >= self.next {
            self.refresh();
        }
        let Some(lookup) = &mut self.lookup else {
            return false;
        };
        let peers = match lookup.child.try_wait() {
            Ok(None) if now < lookup.deadline => return false,
            Ok(Some(status)) if status.success() => match lookup.result.try_recv() {
                Ok(peers) => peers,
                Err(mpsc::TryRecvError::Empty) if now < lookup.deadline => return false,
                _ => None,
            },
            _ => None,
        };
        self.lookup = None;
        self.available = peers.is_some();
        self.peers = peers.unwrap_or_default();
        true
    }

    pub fn announce(&self, bytes: &[u8]) -> bool {
        let mut sent = self.lookup.is_some() || (self.available && self.peers.is_empty());
        for &ip in &self.peers {
            sent |= self.socket.send_to(bytes, (ip, PORT)).is_ok();
        }
        sent
    }
}
