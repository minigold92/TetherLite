//! This entire IPv4 stack belongs to this process. No host resolver, utun or route commands.
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::Device;
use smoltcp::socket::{dhcpv4, dns, tcp};
use smoltcp::time::Instant;
use smoltcp::wire::{DnsQueryType, EthernetAddress, IpAddress, IpCidr, Ipv4Cidr};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;

pub struct Network {
    iface: Interface,
    sockets: SocketSet<'static>,
    dhcp: SocketHandle,
    dns: SocketHandle,
    lease: Option<(Ipv4Cidr, Ipv4Addr)>,
    resolver: Option<Ipv4Addr>,
    port: u16,
}

fn timestamp(now: Duration) -> Instant {
    Instant::from_millis(now.as_millis() as i64)
}

fn valid_lease(cidr: Ipv4Cidr, router: Ipv4Addr) -> bool {
    let ip = cidr.address();
    (8..=30).contains(&cidr.prefix_len())
        && ip != router
        && cidr.contains_addr(&router)
        && [ip, router]
            .into_iter()
            .all(|a| a.is_private() && a != cidr.network().address() && Some(a) != cidr.broadcast())
}

fn host_resolver(ip: Ipv4Addr, router: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip == router
        || (a != 0
            && a < 224
            && !ip.is_private()
            && !ip.is_link_local()
            && !ip.is_loopback()
            && !(a == 100 && (64..=127).contains(&b)))
}

impl Network {
    pub fn new(device: &mut impl Device, mac: [u8; 6]) -> Self {
        let mut config = Config::new(EthernetAddress(mac).into());
        config.random_seed = RandomState::new().hash_one(mac);
        let port = 49152 + (config.random_seed % 16384) as u16;
        let iface = Interface::new(config, device, Instant::from_millis(0));
        let mut sockets = SocketSet::new(vec![]);
        let mut client = dhcpv4::Socket::new();
        let mut retry = client.get_retry_config();
        retry.discover_timeout = smoltcp::time::Duration::from_secs(4);
        client.set_retry_config(retry);
        let dhcp = sockets.add(client);
        let dns = sockets.add(dns::Socket::new(&[], vec![]));
        Self {
            iface,
            sockets,
            dhcp,
            dns,
            lease: None,
            resolver: None,
            port,
        }
    }

    pub fn poll(&mut self, device: &mut impl Device, now: Duration) -> io::Result<bool> {
        self.iface.poll(timestamp(now), device, &mut self.sockets);
        match self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp).poll() {
            Some(dhcpv4::Event::Configured(config)) => {
                let cidr = config.address;
                let router = config
                    .router
                    .filter(|&r| valid_lease(cidr, r))
                    .ok_or_else(|| {
                        io::Error::other(crate::text(
                            "폰의 DHCP 주소 또는 게이트웨이가 잘못됐습니다.",
                            "Invalid DHCP address or gateway from the phone.",
                        ))
                    })?;
                if self.lease.is_some_and(|old| old != (cidr, router)) {
                    return Err(io::Error::other(crate::text(
                        "USB 주소가 변경됐습니다. 다시 연결하세요.",
                        "USB address changed. Reconnect.",
                    )));
                }
                let servers: Vec<_> = config
                    .dns_servers
                    .iter()
                    .copied()
                    .filter(|s| {
                        !s.is_unspecified()
                            && !s.is_loopback()
                            && !s.is_multicast()
                            && !s.is_broadcast()
                    })
                    .take(3)
                    .map(IpAddress::Ipv4)
                    .collect();
                if servers.is_empty() {
                    return Err(io::Error::other(crate::text(
                        "폰이 DNS 서버를 제공하지 않았습니다.",
                        "The phone provided no DNS server.",
                    )));
                }
                self.resolver = servers
                    .iter()
                    .map(|&IpAddress::Ipv4(ip)| ip)
                    .find(|&ip| host_resolver(ip, router));
                self.sockets
                    .get_mut::<dns::Socket>(self.dns)
                    .update_servers(&servers);
                if self.lease.is_none() {
                    self.iface
                        .update_ip_addrs(|addrs| addrs.push(IpCidr::Ipv4(cidr)).unwrap());
                    self.iface
                        .routes_mut()
                        .add_default_ipv4_route(router)
                        .map_err(io::Error::other)?;
                    self.lease = Some((cidr, router));
                }
            }
            Some(dhcpv4::Event::Deconfigured) if self.lease.is_some() => {
                return Err(io::Error::other(crate::text(
                    "USB 주소 임대가 종료됐습니다. 다시 연결하세요.",
                    "USB lease expired. Reconnect.",
                )));
            }
            _ => (),
        }
        Ok(self.lease.is_some())
    }

    pub fn address(&self) -> io::Result<Option<(Ipv4Addr, Ipv4Addr, Ipv4Addr)>> {
        let Some((cidr, gateway)) = self.lease else {
            return Ok(None);
        };
        let dns = self.resolver.ok_or_else(|| {
            io::Error::other(crate::text(
                "폰이 제공한 DNS 주소가 사설망 또는 VPN과 충돌합니다.",
                "Phone DNS conflicts with a private network or VPN.",
            ))
        })?;
        Ok(Some((cidr.address(), gateway, dns)))
    }

    pub fn delay(&mut self, now: Duration) -> Duration {
        self.iface
            .poll_delay(timestamp(now), &self.sockets)
            .map(Duration::from)
            .unwrap_or(Duration::from_millis(100))
    }

    pub fn resolve(&mut self, name: &str) -> io::Result<dns::QueryHandle> {
        self.sockets
            .get_mut::<dns::Socket>(self.dns)
            .start_query(self.iface.context(), name, DnsQueryType::A)
            .map_err(io::Error::other)
    }

    pub fn dns(&mut self) -> &mut dns::Socket<'static> {
        self.sockets.get_mut::<dns::Socket>(self.dns)
    }

    pub fn connect(&mut self, ip: Ipv4Addr) -> io::Result<SocketHandle> {
        let buffer = || tcp::SocketBuffer::new(vec![0; 65536]);
        let mut socket = tcp::Socket::new(buffer(), buffer());
        socket.set_timeout(Some(smoltcp::time::Duration::from_secs(60)));
        self.port = self.port.checked_add(1).unwrap_or(49152);
        socket
            .connect(self.iface.context(), (ip, 443), self.port)
            .map_err(io::Error::other)?;
        Ok(self.sockets.add(socket))
    }

    pub fn tcp(&mut self, id: SocketHandle) -> &mut tcp::Socket<'static> {
        self.sockets.get_mut::<tcp::Socket>(id)
    }

    pub fn remove(&mut self, id: SocketHandle) {
        self.sockets.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn avoid_sending_dns_to_an_unrelated_private_network() {
        let gw = Ipv4Addr::new(192, 168, 42, 129);
        for s in ["10.0.0.2", "100.100.100.100", "169.254.1.1", "127.0.0.1"] {
            assert!(!host_resolver(s.parse().unwrap(), gw));
        }
        assert!(host_resolver(gw, gw));
        assert!(host_resolver(Ipv4Addr::new(8, 8, 8, 8), gw));
    }
    #[test]
    fn accepts_android_subnets_but_not_invalid_routers() {
        for (ip, gw) in [
            ("10.2.3.4", "10.2.3.1"),
            ("172.31.5.2", "172.31.5.1"),
            ("192.168.42.2", "192.168.42.129"),
        ] {
            let cidr = Ipv4Cidr::new(ip.parse().unwrap(), 24);
            assert!(valid_lease(cidr, gw.parse().unwrap()));
            for bad in [
                cidr.address(),
                cidr.network().address(),
                cidr.broadcast().unwrap(),
                Ipv4Addr::LOCALHOST,
            ] {
                assert!(!valid_lease(cidr, bad));
            }
        }
    }
}
