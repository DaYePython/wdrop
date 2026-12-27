use crate::DeviceId;
mod tailnet;
use if_addrs::IfAddr;
use serde::{Deserialize, Serialize};
use socket2::{Domain, Socket, Type};
use std::{
    collections::BTreeMap,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant},
};

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 87, 68);
const PORT: u16 = 48761;
const BEACON: &str = "wdrop-lan/1";
const TTL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Network {
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

impl Network {
    pub fn subnet(&self) -> String {
        format!(
            "{}/{}",
            self.ip & Ipv4Addr::from_bits(u32::MAX << (32 - self.prefix)),
            self.prefix
        )
    }

    pub(crate) fn contains(&self, ip: Ipv4Addr) -> bool {
        (self.ip.to_bits() ^ ip.to_bits()).leading_zeros() >= u32::from(self.prefix)
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !ip.is_broadcast()
    }
}

pub(crate) fn interfaces() -> io::Result<Vec<Network>> {
    let mut networks = Vec::new();
    for iface in if_addrs::get_if_addrs()? {
        let IfAddr::V4(addr) = iface.addr else {
            continue;
        };
        if let Some(network) = ipv4_network(iface.name, addr.ip, addr.netmask) {
            networks.push(network);
        }
    }
    networks.sort();
    networks.dedup();
    Ok(networks)
}

fn ipv4_network(name: String, ip: Ipv4Addr, netmask: Ipv4Addr) -> Option<Network> {
    let prefix = netmask.to_bits().leading_ones() as u8;
    if !(1..=32).contains(&prefix) || ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return None;
    }
    Some(Network { name, ip, prefix })
}

pub(crate) fn device_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(64)
        .collect();
    if clean.trim().is_empty() {
        "wdrop".into()
    } else {
        clean.trim().to_string()
    }
}

#[derive(Serialize, Deserialize)]
struct Beacon {
    service: String,
    key: DeviceId,
    name: String,
    port: u16,
    probe: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Route {
    pub network: Network,
    pub address: SocketAddrV4,
    pub name: String,
    pub seen: Instant,
}

#[derive(Default)]
pub(crate) struct Directory(BTreeMap<DeviceId, Vec<Route>>);

impl Directory {
    pub(crate) fn record(&mut self, key: DeviceId, route: Route) {
        if self.0.len() >= 256 && !self.0.contains_key(&key) {
            return;
        }
        let routes = self.0.entry(key).or_default();
        routes.retain(|r| r.network.ip != route.network.ip || r.address.ip() != route.address.ip());
        if routes.len() >= 16 {
            let oldest = routes
                .iter()
                .enumerate()
                .min_by_key(|(_, r)| r.seen)
                .unwrap()
                .0;
            routes.remove(oldest);
        }
        routes.push(route);
        // Keep retry order stable across beacon arrival orders. Prefer a direct
        // private LAN to a host route or a point-to-point proxy interface.
        routes.sort_by_key(|route| {
            let net = &route.network;
            (
                !net.ip.is_private() || net.prefix >= 30 || tailnet::candidate(net.ip),
                net.prefix,
                net.ip,
                route.address,
            )
        });
    }

    pub fn expire(&mut self, now: Instant) {
        self.0.retain(|_, routes| {
            routes.retain(|route| now.duration_since(route.seen) < TTL);
            !routes.is_empty()
        });
    }

    pub fn route(&self, device: &DeviceId, attempt: usize) -> Option<&Route> {
        let routes = self.0.get(device)?;
        routes.get(attempt % routes.len())
    }

    pub fn has_route_on(&self, network: &Network, address: Ipv4Addr) -> bool {
        self.0.values().any(|routes| {
            routes
                .iter()
                .any(|route| route.network == *network && *route.address.ip() == address)
        })
    }

    pub fn devices(&self) -> impl Iterator<Item = (&DeviceId, &Route)> {
        self.0
            .iter()
            .filter_map(|(key, routes)| routes.first().map(|r| (key, r)))
    }
}

pub(crate) struct Discovery {
    socket: UdpSocket,
    networks: Vec<Network>,
    tailnet: Option<tailnet::Tailnet>,
    beacon: Beacon,
    last_sent: Option<Instant>,
}

impl Discovery {
    pub fn bind(networks: &[Network], key: DeviceId, name: String, port: u16) -> io::Result<Self> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        socket.set_reuse_address(true)?;
        #[cfg(unix)]
        socket.set_reuse_port(true)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
        socket.set_nonblocking(true)?;
        socket.set_multicast_ttl_v4(1)?;
        let tailnet = networks
            .iter()
            .filter(|n| n.prefix == 32 && tailnet::candidate(n.ip))
            .find_map(|n| tailnet::Tailnet::bind(n).ok());
        let joined = networks
            .iter()
            .filter(|n| n.prefix != 32 && socket.join_multicast_v4(&GROUP, &n.ip).is_ok())
            .cloned()
            .collect::<Vec<_>>();
        if joined.is_empty() && tailnet.is_none() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        Ok(Self {
            socket: socket.into(),
            networks: joined,
            tailnet,
            beacon: Beacon {
                service: BEACON.into(),
                key,
                name,
                port,
                probe: true,
            },
            last_sent: None,
        })
    }

    pub fn announce(&mut self, probe: bool) -> io::Result<()> {
        self.last_sent = Some(Instant::now());
        self.beacon.probe = probe;
        let bytes = serde_json::to_vec(&self.beacon)?;
        let socket = socket2::SockRef::from(&self.socket);
        let mut sent = false;
        if let Some(tailnet) = &mut self.tailnet {
            if probe {
                tailnet.refresh();
            }
            sent |= tailnet.announce(&bytes);
        }
        for net in &self.networks {
            if socket.set_multicast_if_v4(&net.ip).is_ok()
                && self.socket.send_to(&bytes, (GROUP, PORT)).is_ok()
            {
                sent = true;
            }
        }
        if sent {
            Ok(())
        } else {
            Err(io::ErrorKind::NetworkUnreachable.into())
        }
    }

    pub fn poll(&mut self, directory: &mut Directory, now: Instant) -> io::Result<()> {
        // Reserve one extra byte so a truncated datagram cannot pass as valid JSON.
        const MAX_BEACON_BYTES: usize = 1024;
        let mut bytes = [0; MAX_BEACON_BYTES + 1];
        if self
            .tailnet
            .as_mut()
            .is_some_and(|tailnet| tailnet.poll(now))
        {
            self.announce(false)?;
        }
        let mut respond = false;
        for _ in 0..64 {
            let (len, source) = match self.socket.recv_from(&mut bytes) {
                Ok((len, _)) if len > MAX_BEACON_BYTES => continue,
                Ok(packet) => packet,
                #[cfg(windows)]
                Err(e) if e.raw_os_error() == Some(10040) => continue, // WSAEMSGSIZE
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            };
            let SocketAddr::V4(source) = source else {
                continue;
            };
            let Ok(packet) = serde_json::from_slice::<Beacon>(&bytes[..len]) else {
                continue;
            };
            if packet.service != BEACON || packet.key == self.beacon.key || packet.port < 1024 {
                continue;
            }
            for network in self
                .networks
                .iter()
                .filter(|net| net.contains(*source.ip()))
                .chain(
                    self.tailnet
                        .iter()
                        .filter(|tailnet| tailnet.contains(*source.ip()))
                        .map(|tailnet| &tailnet.network),
                )
            {
                directory.record(
                    packet.key,
                    Route {
                        network: network.clone(),
                        address: SocketAddrV4::new(*source.ip(), packet.port),
                        name: device_name(&packet.name),
                        seen: now,
                    },
                );
                respond |= packet.probe;
            }
        }
        if self.last_sent.is_none_or(|t| {
            now.duration_since(t) >= Duration::from_millis(if respond { 300 } else { 3000 })
        }) {
            self.announce(false)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_host_route_is_preserved_as_a_selectable_interface() {
        let network = ipv4_network(
            "utun3".into(),
            Ipv4Addr::new(100, 102, 108, 43),
            Ipv4Addr::BROADCAST,
        )
        .unwrap();
        assert_eq!(network.name, "utun3");
        assert_eq!(network.subnet(), "100.102.108.43/32");
    }

    #[test]
    fn refresh_on_a_tunnel_does_not_displace_a_direct_lan_route() {
        let mut directory = Directory::default();
        let key = [8; 32];
        for (name, ip, prefix) in [
            ("wifi", [192, 168, 1, 1], 24),
            ("tailscale", [100, 97, 208, 15], 32),
        ] {
            let network = Network {
                name: name.into(),
                ip: ip.into(),
                prefix,
            };
            directory.record(
                key,
                Route {
                    address: SocketAddrV4::new(network.ip, 4040),
                    network,
                    name: "peer".into(),
                    seen: Instant::now(),
                },
            );
        }
        assert_eq!(directory.route(&key, 0).unwrap().network.name, "wifi");
        assert_eq!(directory.route(&key, 1).unwrap().network.name, "tailscale");
        assert_eq!(directory.devices().next().unwrap().1.network.name, "wifi");
    }

    #[test]
    fn tailnet_discovery_only_uses_online_ipv4_peers_for_this_interface() {
        let status = br#"{
            "BackendState":"Running", "TailscaleIPs":["100.64.1.2", "fd00::2"],
            "Peer": {
                "device1":{"Online":true,"TailscaleIPs":["100.97.208.15", "fd00::3"]},
                "device2":{"Online":false,"TailscaleIPs":["100.97.208.16"]},
                "device3":{"Online":true,"TailscaleIPs":["192.168.1.8", "100.64.1.2"]}
            }
        }"#;
        let local = Ipv4Addr::new(100, 64, 1, 2);
        let peers = tailnet::online_peers(status, local).unwrap();
        assert_eq!(
            peers.into_iter().collect::<Vec<_>>(),
            [Ipv4Addr::new(100, 97, 208, 15)]
        );
        assert!(tailnet::online_peers(status, Ipv4Addr::new(100, 64, 1, 3)).is_none());
        assert!(tailnet::online_peers(b"{}", local).is_none());
    }

    #[test]
    fn multihomed_peer_keeps_live_routes_and_expires_old_addresses() {
        let mut directory = Directory::default();
        let start = Instant::now();
        for (i, subnet) in [1, 2, 1].into_iter().enumerate() {
            let network = Network {
                name: format!("en{subnet}"),
                ip: Ipv4Addr::new(192, 168, subnet, 1),
                prefix: 24,
            };
            let ip = Ipv4Addr::new(192, 168, subnet, i as u8 + 2);
            assert!(network.contains(ip));
            assert!(!network.contains(Ipv4Addr::new(10, 0, 0, 1)));
            assert_eq!(network.subnet(), format!("192.168.{subnet}.0/24"));
            directory.record(
                [7; 32],
                Route {
                    network,
                    address: SocketAddrV4::new(ip, 4242),
                    name: "other".into(),
                    seen: start + Duration::from_secs(i as u64),
                },
            );
        }
        assert_eq!(directory.devices().count(), 1);
        directory.expire(start + TTL + Duration::from_secs(1));
        assert_eq!(
            directory.route(&[7; 32], 0).unwrap().address.ip().octets(),
            [192, 168, 1, 4]
        );
        directory.expire(start + TTL + Duration::from_secs(2));
        assert_eq!(directory.devices().count(), 0);
    }

    #[test]
    fn discovered_peer_outside_a_tailscale_host_route_is_known_on_that_interface() {
        let network = Network {
            name: "utun3".into(),
            ip: Ipv4Addr::new(100, 102, 108, 43),
            prefix: 32,
        };
        let peer = Ipv4Addr::new(100, 97, 208, 15);
        assert!(!network.contains(peer));

        let mut directory = Directory::default();
        directory.record(
            [7; 32],
            Route {
                network: network.clone(),
                address: SocketAddrV4::new(peer, 4242),
                name: "paired device".into(),
                seen: Instant::now(),
            },
        );

        assert!(directory.has_route_on(&network, peer));
        assert!(!directory.has_route_on(&network, Ipv4Addr::new(100, 97, 208, 16)));
    }
}

impl crate::Status {
    /// Pair each selectable interface name with its display label.
    pub fn interface_options(&self) -> Vec<(String, String)> {
        let mut options: Vec<(String, String)> = Vec::new();
        for network in &self.networks {
            let label = format!("{} · {}", network.ip, network.subnet());
            if let Some((name, label_text)) = options.last_mut() {
                if name == &network.name {
                    label_text.push_str(", ");
                    label_text.push_str(&label);
                    continue;
                }
            }
            options.push((
                network.name.clone(),
                format!("{} · {}", network.name, label),
            ));
        }
        options
    }
}
