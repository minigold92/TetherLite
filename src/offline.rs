//! Two actual TCP stacks on an in-memory Ethernet link. No USB, DNS, or host network access.
use crate::{network::Network, proxy::Proxy, rndis};
use smoltcp::iface::{Config, Interface, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant;
use smoltcp::wire::*;
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const CLIENT: EthernetAddress = EthernetAddress([2, 0, 0, 0, 0, 1]);
const PHONE: EthernetAddress = EthernetAddress([2, 0, 0, 0, 0, 2]);
const ROUTER: Ipv4Address = Ipv4Address::new(192, 168, 42, 129);
const SERVER: Ipv4Address = Ipv4Address::new(1, 1, 1, 1);

#[derive(Default)]
struct Wire {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
}
struct Incoming(Vec<u8>);
struct Outgoing<'a>(&'a mut VecDeque<Vec<u8>>);
impl RxToken for Incoming {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Outgoing<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let result = f(&mut frame);
        let mut transfer = rndis::header(len).to_vec();
        transfer.extend_from_slice(&frame);
        self.0
            .push_back(rndis::frame(&transfer).unwrap().0.to_vec());
        result
    }
}
impl Device for Wire {
    type RxToken<'a> = Incoming;
    type TxToken<'a> = Outgoing<'a>;
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1514;
        caps
    }
    fn transmit(&mut self, _: Instant) -> Option<Outgoing<'_>> {
        Some(Outgoing(&mut self.tx))
    }
    fn receive(&mut self, _: Instant) -> Option<(Incoming, Outgoing<'_>)> {
        Some((Incoming(self.rx.pop_front()?), Outgoing(&mut self.tx)))
    }
}

fn udp_reply(port: u16, dest: Ipv4Address, dest_port: u16, payload: &[u8]) -> Vec<u8> {
    let sum = ChecksumCapabilities::default();
    let mut bytes = vec![0; 42 + payload.len()];
    let mut eth = EthernetFrame::new_unchecked(&mut bytes[..]);
    eth.set_ethertype(EthernetProtocol::Ipv4);
    eth.set_dst_addr(CLIENT);
    eth.set_src_addr(PHONE);
    let mut ip = Ipv4Packet::new_unchecked(eth.payload_mut());
    Ipv4Repr {
        src_addr: ROUTER,
        dst_addr: dest,
        next_header: IpProtocol::Udp,
        payload_len: payload.len() + 8,
        hop_limit: 64,
    }
    .emit(&mut ip, &sum);
    UdpRepr {
        src_port: port,
        dst_port: dest_port,
    }
    .emit(
        &mut UdpPacket::new_unchecked(ip.payload_mut()),
        &ROUTER.into(),
        &dest.into(),
        payload.len(),
        |out| out.copy_from_slice(payload),
        &sum,
    );
    bytes
}

fn dhcp(wire: &mut Wire, kind: DhcpMessageType) {
    let discover = wire.tx.pop_front().unwrap();
    let request = DhcpPacket::new_checked(&discover[42..]).unwrap();
    let mut reply = DhcpRepr::parse(&request).unwrap();
    assert_eq!(
        reply.message_type,
        if kind == DhcpMessageType::Offer {
            DhcpMessageType::Discover
        } else {
            DhcpMessageType::Request
        }
    );
    reply.message_type = kind;
    reply.your_ip = Ipv4Address::new(192, 168, 42, 5);
    reply.server_ip = ROUTER;
    reply.server_identifier = Some(ROUTER);
    reply.router = Some(ROUTER);
    reply.subnet_mask = Some(Ipv4Address::new(255, 255, 255, 0));
    reply.dns_servers = Some(Default::default());
    reply.dns_servers.as_mut().unwrap().push(ROUTER).unwrap();
    reply.lease_duration = Some(1800);
    reply.requested_ip = None;
    reply.parameter_request_list = None;
    let mut bytes = vec![0; reply.buffer_len()];
    reply
        .emit(&mut DhcpPacket::new_unchecked(&mut bytes[..]))
        .unwrap();
    wire.rx
        .push_back(udp_reply(67, Ipv4Address::BROADCAST, 68, &bytes));
}

fn leased() -> (Wire, Network) {
    let mut wire = Wire::default();
    let mut net = Network::new(&mut wire, CLIENT.0);
    assert!(!net.poll(&mut wire, Duration::ZERO).unwrap());
    dhcp(&mut wire, DhcpMessageType::Offer);
    assert!(!net.poll(&mut wire, Duration::from_millis(1)).unwrap());
    dhcp(&mut wire, DhcpMessageType::Ack);
    assert!(net.poll(&mut wire, Duration::from_millis(2)).unwrap());
    (wire, net)
}

#[test]
fn full_mode_relays_datagrams_without_a_second_tcp_stack() {
    use crate::bridge::Bridge;
    use std::fs::File;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixDatagram;

    let (mut wire, mut net) = leased();
    let mut bridge = Bridge::<File>::new(CLIENT.0);
    let now = Duration::from_millis;
    assert!(!bridge.pump(&mut wire, &mut net, now(3)).unwrap());
    let mut arp = wire.tx.pop_front().unwrap();
    assert_eq!(&arp[38..42], &ROUTER.octets());
    let local = Ipv4Address::new(192, 168, 42, 5);
    arp[..6].copy_from_slice(&CLIENT.0);
    arp[6..12].copy_from_slice(&PHONE.0);
    arp[21] = 2;
    arp[22..28].copy_from_slice(&PHONE.0);
    arp[28..32].copy_from_slice(&ROUTER.octets());
    arp[32..38].copy_from_slice(&CLIENT.0);
    arp[38..42].copy_from_slice(&local.octets());
    wire.rx.push_back(arp.clone());
    assert!(bridge.pump(&mut wire, &mut net, now(4)).unwrap());

    let (host, tunnel) = UnixDatagram::pair().unwrap();
    host.set_nonblocking(true).unwrap();
    tunnel.set_nonblocking(true).unwrap();
    bridge.tunnel = Some(File::from(OwnedFd::from(tunnel)));
    let frame = udp_reply(443, local, 44333, b"reply");
    let mut bad = frame.clone();
    bad[30..34].copy_from_slice(&SERVER.octets());
    wire.rx.extend([bad, frame.clone()]);
    bridge.pump(&mut wire, &mut net, now(5)).unwrap();
    let mut bytes = [0; 1600];
    let n = host.recv(&mut bytes).unwrap();
    assert_eq!(&bytes[..4], &(libc::AF_INET as u32).to_be_bytes());
    assert_eq!(&bytes[4..n], &frame[14..]);
    assert_eq!(
        host.recv(&mut bytes).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert!(wire.tx.is_empty(), "no duplicate response from smoltcp");
    host.send(&bytes[..n]).unwrap(); // foreign source
    bytes[16..20].copy_from_slice(&local.octets());
    bytes[20..24].copy_from_slice(&SERVER.octets());
    host.send(&bytes[..n]).unwrap();
    bridge.pump(&mut wire, &mut net, now(6)).unwrap();
    let sent = wire.tx.pop_front().unwrap();
    assert_eq!(&sent[..6], &PHONE.0);
    assert_eq!(&sent[6..12], &CLIENT.0);
    assert_eq!(&sent[14..], &bytes[4..n]);
    assert!(wire.tx.is_empty());
    // Idle USB is not a disconnect. Only an unanswered gateway probe expires it.
    assert!(bridge.pump(&mut wire, &mut net, now(10004)).unwrap());
    assert!(wire.tx.is_empty());
    assert!(bridge.pump(&mut wire, &mut net, now(10005)).unwrap());
    assert_eq!(&wire.tx.pop_front().unwrap()[38..42], &ROUTER.octets());
    wire.rx.push_back(arp);
    assert!(bridge.pump(&mut wire, &mut net, now(10020)).unwrap());
    assert!(bridge.pump(&mut wire, &mut net, now(30006)).unwrap());
    assert_eq!(
        bridge
            .pump(&mut wire, &mut net, now(40020))
            .unwrap_err()
            .kind(),
        ErrorKind::NotConnected
    );
}

#[test]
fn connect_uses_usb_dns_waits_for_tcp_and_moves_bytes_both_ways() {
    let (mut wire, mut net) = leased();
    let mut peer = Wire::default();
    let mut router = Interface::new(
        Config::new(PHONE.into()),
        &mut peer,
        Instant::from_millis(0),
    );
    router.update_ip_addrs(|ips| {
        ips.push(IpCidr::new(ROUTER.into(), 24)).unwrap();
        ips.push(IpCidr::new(SERVER.into(), 32)).unwrap();
    });
    let mut sockets = SocketSet::new(vec![]);
    let buffer = || tcp::SocketBuffer::new(vec![0; 4096]);
    let mut service = tcp::Socket::new(buffer(), buffer());
    service.listen(443).unwrap();
    let id = sockets.add(service);
    let (mut browser, local) = UnixStream::pair().unwrap();
    for s in [&browser, &local] {
        s.set_nonblocking(true).unwrap();
    }
    let mut proxy = Proxy::default();
    proxy.accept(local, Duration::ZERO);
    browser
        .write_all(b"CONNECT example.test:443 HTTP/1.1\r\n")
        .unwrap();
    proxy.poll(&mut net, Duration::from_millis(3));
    browser.write_all(b"\r\nfirst").unwrap();
    let mut dns_seen = false;
    let mut reply = Vec::new();
    for ms in 4..1000 {
        let now = Duration::from_millis(ms);
        net.poll(&mut wire, now).unwrap();
        proxy.poll(&mut net, now);
        while let Some(frame) = wire.tx.pop_front() {
            if frame[12..14] == [8, 0] && frame[23] == 17 && frame[36..38] == [0, 53] {
                assert_eq!(&frame[30..34], &ROUTER.octets());
                let mut dns = frame[42..].to_vec();
                assert_eq!(&dns[12..], b"\x07example\x04test\x00\x00\x01\x00\x01");
                dns[2..4].copy_from_slice(&[0x81, 0x80]);
                dns[7] = 1;
                dns.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
                dns.extend_from_slice(&SERVER.octets());
                let port = u16::from_be_bytes([frame[34], frame[35]]);
                wire.rx
                    .push_back(udp_reply(53, Ipv4Address::new(192, 168, 42, 5), port, &dns));
                dns_seen = true;
            } else {
                peer.rx.push_back(frame);
            }
        }
        router.poll(Instant::from_millis(ms as i64), &mut peer, &mut sockets);
        wire.rx.append(&mut peer.tx);
        let server = sockets.get_mut::<tcp::Socket>(id);
        if server.can_recv() {
            let mut data = [0; 5];
            assert_eq!(server.recv_slice(&mut data).unwrap(), 5);
            assert_eq!(&data, b"first");
            assert_eq!(server.send_slice(b"second").unwrap(), 6);
        }
        let mut bytes = [0; 256];
        match browser.read(&mut bytes) {
            Ok(0) => panic!("tunnel closed early"),
            Ok(n) => {
                assert_eq!(server.state(), tcp::State::Established);
                reply.extend_from_slice(&bytes[..n]);
            }
            Err(e) => assert_eq!(e.kind(), ErrorKind::WouldBlock),
        }
        if reply.ends_with(b"second") {
            break;
        }
    }
    assert!(dns_seen);
    assert_eq!(reply, b"HTTP/1.1 200 Connection Established\r\n\r\nsecond");
}

#[test]
fn late_phone_can_reply_to_second_discover() {
    let mut wire = Wire::default();
    let mut net = Network::new(&mut wire, CLIENT.0);
    assert!(!net.poll(&mut wire, Duration::ZERO).unwrap());
    wire.tx.clear();
    assert!(!net.poll(&mut wire, Duration::from_secs(5)).unwrap());
    dhcp(&mut wire, DhcpMessageType::Offer);
    assert!(!net.poll(&mut wire, Duration::from_secs(6)).unwrap());
    dhcp(&mut wire, DhcpMessageType::Ack);
    assert!(net.poll(&mut wire, Duration::from_secs(7)).unwrap());
}

#[test]
fn unanswered_dns_and_tcp_get_a_proxy_error() {
    for host in ["example.test", "1.1.1.1"] {
        let (_, mut net) = leased();
        let (mut browser, local) = UnixStream::pair().unwrap();
        browser.set_nonblocking(true).unwrap();
        local.set_nonblocking(true).unwrap();
        let mut proxy = Proxy::default();
        proxy.accept(local, Duration::ZERO);
        write!(browser, "CONNECT {host}:443 HTTP/1.1\r\n\r\n").unwrap();
        proxy.poll(&mut net, Duration::from_secs(1));
        proxy.poll(&mut net, Duration::from_secs(21));
        let mut response = String::new();
        browser.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 502"));
    }
}

#[test]
fn no_lease_no_proxy_and_expired_lease_ends_session() {
    let (mut wire, mut net) = leased();
    assert!(net.poll(&mut wire, Duration::from_secs(1801)).is_err());
}

#[test]
fn local_address_declined_before_any_remote_connection() {
    let (mut wire, mut net) = leased();
    let (mut browser, local) = UnixStream::pair().unwrap();
    let mut proxy = Proxy::default();
    proxy.accept(local, Duration::ZERO);
    browser
        .write_all(b"CONNECT 192.168.42.129:443 HTTP/1.1\r\n\r\n")
        .unwrap();
    proxy.poll(&mut net, Duration::from_secs(1));
    net.poll(&mut wire, Duration::from_secs(1)).unwrap();
    let mut response = String::new();
    browser.set_nonblocking(true).unwrap();
    browser.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 403"));
    assert!(wire.tx.is_empty());
}
