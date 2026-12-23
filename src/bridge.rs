//! Keep ARP and lease renewal in smoltcp. Hand all other IPv4 traffic to macOS
//! exactly once; feeding it to a second TCP stack would generate spurious resets.
use crate::network::Network;
use smoltcp::phy::{Device, DeviceCapabilities, RxToken, TxToken};
use smoltcp::time::Instant;
use std::io::{self, IoSlice, Read, Write};
use std::net::Ipv4Addr;
use std::time::Duration;

const INET: [u8; 4] = (libc::AF_INET as u32).to_be_bytes();
const IPV4: [u8; 2] = [8, 0];
const ARP: [u8; 2] = [8, 6];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    pub address: Ipv4Addr,
    pub gateway: Ipv4Addr,
    pub dns: Ipv4Addr,
}

pub struct Bridge<T> {
    pub tunnel: Option<T>,
    pub lease: Option<Lease>,
    mac: [u8; 6],
    gateway_mac: Option<[u8; 6]>,
    last_probe: Option<Duration>,
    gateway_seen: bool,
    last_seen: Duration,
    error: Option<io::Error>,
}

fn ipv4(bytes: &[u8]) -> Option<&[u8]> {
    let header = bytes.get(..20)?;
    let ihl = usize::from(header[0] & 15) * 4;
    let size = u16::from_be_bytes([header[2], header[3]]) as usize;
    if header[0] >> 4 != 4 || ihl < 20 || size < ihl {
        return None;
    }
    bytes.get(..size)
}

fn dhcp(packet: &[u8]) -> bool {
    let start = usize::from(packet[0] & 15) * 4;
    packet[9] == 17
        && packet[6] & 0x3f == 0
        && packet[7] == 0
        && packet.get(start..start + 4) == Some(&[0, 67, 0, 68])
}

fn transient(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::WouldBlock || e.raw_os_error() == Some(libc::ENOBUFS)
}

impl<T: Read + Write> Bridge<T> {
    pub fn new(mac: [u8; 6]) -> Self {
        Self {
            tunnel: None,
            lease: None,
            mac,
            gateway_mac: None,
            last_probe: None,
            gateway_seen: false,
            last_seen: Duration::ZERO,
            error: None,
        }
    }

    /// True only for frames that belong to the link management stack.
    fn ingress(&mut self, frame: &[u8]) -> bool {
        if frame.len() < 14 || (frame[..6] != self.mac && frame[..6] != [255; 6]) {
            return false;
        }
        if frame[12..14] == ARP {
            if let Some(lease) = self.lease
                && frame.len() >= 42
                && frame[14..21] == [0, 1, 8, 0, 6, 4, 0]
                && matches!(frame[21], 1 | 2)
                && frame[28..32] == lease.gateway.octets()
                && frame[38..42] == lease.address.octets()
                && frame[22..28] == frame[6..12]
                && frame[6] & 1 == 0
                && frame[6..12] != [0; 6]
            {
                self.gateway_mac = Some(frame[6..12].try_into().unwrap());
                self.gateway_seen = true;
            }
            return true;
        }
        if frame[12..14] != IPV4 {
            return false;
        }
        let Some(ip) = ipv4(&frame[14..]) else {
            return false;
        };
        if dhcp(ip) {
            return true;
        }
        if let (Some(tun), Some(lease), Some(gw)) = (&mut self.tunnel, self.lease, self.gateway_mac)
            && frame[..6] == self.mac
            && frame[6..12] == gw
            && ip[16..20] == lease.address.octets()
        {
            self.gateway_seen = true;
            match tun.write_vectored(&[IoSlice::new(&INET), IoSlice::new(ip)]) {
                Ok(n) if n == ip.len() + 4 => (),
                Err(e) if transient(&e) => (),
                Err(e) => self.error = Some(e),
                _ => self.error = Some(io::Error::other("short utun write")),
            }
        }
        false
    }

    pub fn pump<D: Device>(
        &mut self,
        device: &mut D,
        net: &mut Network,
        now: Duration,
    ) -> io::Result<bool> {
        let stamp = Instant::from_millis(now.as_millis() as i64);
        net.poll(
            &mut Management {
                inner: device,
                bridge: self,
            },
            now,
        )?;
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        let Some((address, gateway, dns)) = net.address()? else {
            return Ok(false);
        };
        let lease = Lease {
            address,
            gateway,
            dns,
        };
        if self.lease.is_some_and(|old| old != lease) {
            return Err(io::Error::other(crate::text(
                "USB 주소 또는 DNS가 바뀌었습니다. 다시 연결하세요.",
                "USB address or DNS changed. Reconnect.",
            )));
        }
        self.lease = Some(lease);
        if std::mem::take(&mut self.gateway_seen) {
            self.last_seen = now;
        }
        // Check only the phone, never an internet endpoint. A successful ARP
        // response proves USB reachability, not carrier connectivity.
        let silent = now.saturating_sub(self.last_seen);
        let learning = self.gateway_mac.is_none();
        if !learning && silent >= Duration::from_secs(30) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                crate::text("폰이 응답하지 않습니다.", "Phone stopped responding."),
            ));
        }
        let interval = Duration::from_secs(if learning { 1 } else { 5 });
        if (learning || silent >= Duration::from_secs(10))
            && self.last_probe.is_none_or(|t| now - t >= interval)
            && let Some(tx) = device.transmit(stamp)
        {
            tx.consume(42, |b| {
                b[..6].fill(255);
                b[6..12].copy_from_slice(&self.mac);
                b[12..22].copy_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
                b[22..28].copy_from_slice(&self.mac);
                b[28..32].copy_from_slice(&address.octets());
                b[32..38].fill(0);
                b[38..42].copy_from_slice(&gateway.octets());
            });
            self.last_probe = Some(now);
        }
        let Some(gw) = self.gateway_mac else {
            return Ok(false);
        };
        if let Some(tun) = &mut self.tunnel {
            let mut buf = [0u8; 1505];
            let mtu = device.capabilities().max_transmission_unit - 14;
            for _ in 0..32 {
                let Some(tx) = device.transmit(stamp) else {
                    break;
                };
                let n = match tun.read(&mut buf) {
                    Ok(0) => {
                        return Err(io::Error::other(crate::text(
                            "USB 가상 인터페이스가 닫혔습니다.",
                            "The USB interface closed.",
                        )));
                    }
                    Ok(n) => n,
                    Err(e) if transient(&e) => break,
                    Err(e) => return Err(e),
                };
                if n < 24 || n > mtu + 4 || buf[..4] != INET {
                    continue;
                }
                let Some(ip) = ipv4(&buf[4..n]) else {
                    continue;
                };
                if ip[12..16] != address.octets() {
                    continue;
                }
                tx.consume(ip.len() + 14, |b| {
                    b[..6].copy_from_slice(&gw);
                    b[6..12].copy_from_slice(&self.mac);
                    b[12..14].copy_from_slice(&IPV4);
                    b[14..].copy_from_slice(ip);
                });
            }
        }
        Ok(true)
    }
}

struct Management<'a, D, T> {
    inner: &'a mut D,
    bridge: &'a mut Bridge<T>,
}
struct Filter<'a, R, T>(R, &'a mut Bridge<T>);
impl<R: RxToken, T: Read + Write> RxToken for Filter<'_, R, T> {
    fn consume<V, F: FnOnce(&[u8]) -> V>(self, f: F) -> V {
        self.0.consume(|bytes| {
            if self.1.ingress(bytes) {
                f(bytes)
            } else {
                f(&[])
            }
        })
    }
}
impl<D: Device, T: Read + Write> Device for Management<'_, D, T> {
    type RxToken<'a>
        = Filter<'a, D::RxToken<'a>, T>
    where
        Self: 'a;
    type TxToken<'a>
        = D::TxToken<'a>
    where
        Self: 'a;
    fn receive(&mut self, now: Instant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let (rx, tx) = self.inner.receive(now)?;
        Some((Filter(rx, self.bridge), tx))
    }
    fn transmit(&mut self, now: Instant) -> Option<Self::TxToken<'_>> {
        self.inner.transmit(now)
    }
    fn capabilities(&self) -> DeviceCapabilities {
        self.inner.capabilities()
    }
}
