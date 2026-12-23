use crate::network::Network;
use smoltcp::iface::SocketHandle;
use smoltcp::socket::{dns, tcp};
use smoltcp::wire::IpAddress;
use std::io::{self, Read, Write};
use std::net::Ipv4Addr;
use std::time::Duration;

const MAX_HEADER: usize = 8192;
const OK: &[u8] = b"HTTP/1.1 200 Connection Established\r\n\r\n";
const DENIED: &[u8] = b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
const UNREACHABLE: &[u8] =
    b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

pub struct Proxy<S> {
    clients: Vec<Client<S>>,
}

impl<S> Default for Proxy<S> {
    fn default() -> Self {
        Self { clients: vec![] }
    }
}

struct Client<S> {
    local: S,
    state: State,
    last_activity: Duration,
    // A CONNECT header and the beginning of TLS may arrive in the same read.
    pending: Vec<u8>,
}

#[derive(Clone, Copy)]
enum State {
    Header,
    Resolving(dns::QueryHandle),
    Connecting(SocketHandle),
    Reply(SocketHandle, usize),
    Tunnel(SocketHandle),
    Closing(SocketHandle),
}

impl<S: Read + Write> Proxy<S> {
    pub fn has_room(&self) -> bool {
        self.clients.len() < 32
    }

    pub fn wait_limit(&self) -> Duration {
        Duration::from_millis(if self.clients.is_empty() { 50 } else { 4 })
    }

    pub fn accept(&mut self, local: S, now: Duration) {
        self.clients.push(Client {
            local,
            state: State::Header,
            last_activity: now,
            pending: Vec::new(),
        });
    }

    pub fn poll(&mut self, net: &mut Network, now: Duration) {
        self.clients.retain_mut(|client| {
            let limit = match client.state {
                State::Tunnel(_) => 300,
                _ => 20,
            };
            if now - client.last_activity >= Duration::from_secs(limit) {
                if matches!(client.state, State::Resolving(_) | State::Connecting(_)) {
                    let _ = client.reject(UNREACHABLE);
                }
            } else if client.step(net, now).unwrap_or(false) {
                return true;
            }
            match client.state {
                State::Resolving(query) => net.dns().cancel_query(query),
                State::Connecting(id)
                | State::Reply(id, _)
                | State::Tunnel(id)
                | State::Closing(id) => net.remove(id),
                State::Header => (),
            }
            false
        });
    }
}

/// Resolve only on the USB link. No OS hostname resolution and no direct fallback.
fn target(header: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(header.split(|&b| b == b'\r').next()?).ok()?;
    let mut words = line.split(' ');
    if words.next()? != "CONNECT" {
        return None;
    }
    let host = words.next()?.strip_suffix(":443")?;
    if !matches!(words.next()?, "HTTP/1.1" | "HTTP/1.0") || words.next().is_some() {
        return None;
    }
    if host.len() > 253
        || !host.contains('.')
        || !host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(host)
}

fn public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    a != 0
        && a < 224
        && !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !matches!(
            (a, b, c),
            (100, 64..=127, _) | (198, 18..=19, _) | (192, 0, 0) | (192, 88, 99)
        )
}

fn nonblocking(result: io::Result<usize>) -> io::Result<Option<usize>> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
        other => other.map(Some),
    }
}

impl<S: Read + Write> Client<S> {
    fn reject(&mut self, response: &[u8]) -> io::Result<bool> {
        self.local.write_all(response)?;
        Ok(false)
    }

    fn dial(&mut self, net: &mut Network, ip: Ipv4Addr) -> io::Result<bool> {
        if !public(ip) {
            return self.reject(DENIED);
        }
        self.state = State::Connecting(net.connect(ip)?);
        Ok(true)
    }

    fn step(&mut self, net: &mut Network, now: Duration) -> io::Result<bool> {
        match self.state {
            State::Header => {
                let mut buf = [0; 1024];
                let Some(n) = nonblocking(self.local.read(&mut buf))? else {
                    return Ok(true);
                };
                if n == 0 {
                    return Ok(false);
                }
                self.pending.extend_from_slice(&buf[..n]);
                let Some(end) = self.pending.windows(4).position(|w| w == b"\r\n\r\n") else {
                    if self.pending.len() >= MAX_HEADER {
                        return self.reject(DENIED);
                    }
                    return Ok(true);
                };
                if end + 4 > MAX_HEADER {
                    return self.reject(DENIED);
                }
                let Some(host) = target(&self.pending[..end]) else {
                    return self.reject(DENIED);
                };
                let ip = host.parse::<Ipv4Addr>().ok();
                if ip.is_none() {
                    self.state = State::Resolving(net.resolve(host)?);
                }
                self.pending.drain(..end + 4);
                if let Some(ip) = ip {
                    return self.dial(net, ip);
                }
            }
            State::Resolving(query) => {
                let result = net.dns().get_query_result(query);
                if matches!(result, Err(dns::GetQueryResultError::Pending)) {
                    return Ok(true);
                }
                // A completed query has already released its slot, even on failure.
                self.state = State::Header;
                let Some(IpAddress::Ipv4(ip)) = result.ok().and_then(|ips| ips.first().copied())
                else {
                    return self.reject(UNREACHABLE);
                };
                return self.dial(net, ip);
            }
            State::Connecting(id) => match net.tcp(id).state() {
                tcp::State::SynSent | tcp::State::SynReceived => (),
                tcp::State::Established => {
                    net.tcp(id)
                        .set_keep_alive(Some(smoltcp::time::Duration::from_secs(30)));
                    self.state = State::Reply(id, 0);
                }
                _ => return self.reject(UNREACHABLE),
            },
            State::Reply(id, sent) => {
                if let Some(n) = nonblocking(self.local.write(&OK[sent..]))? {
                    if n == 0 {
                        return Ok(false);
                    }
                    if sent + n == OK.len() {
                        self.state = State::Tunnel(id);
                        self.last_activity = now;
                    } else {
                        self.state = State::Reply(id, sent + n);
                    }
                }
            }
            State::Tunnel(id) => {
                let socket = net.tcp(id);
                if socket.can_send() {
                    if !self.pending.is_empty() {
                        let n = socket.send_slice(&self.pending).map_err(io::Error::other)?;
                        self.pending.drain(..n);
                    } else {
                        let n = socket
                            .send(|out| {
                                let read = nonblocking(self.local.read(out));
                                (read.as_ref().ok().copied().flatten().unwrap_or(0), read)
                            })
                            .map_err(io::Error::other)??;
                        match n {
                            Some(0) => socket.close(),
                            Some(_) => self.last_activity = now,
                            None => (),
                        }
                    }
                }
                if socket.can_recv() {
                    let n = socket
                        .recv(|data| {
                            let sent = nonblocking(self.local.write(data));
                            (sent.as_ref().ok().copied().flatten().unwrap_or(0), sent)
                        })
                        .map_err(io::Error::other)??;
                    match n {
                        Some(0) => return Ok(false),
                        Some(_) => self.last_activity = now,
                        None => (),
                    }
                }
                if !socket.may_recv() {
                    socket.close();
                    self.state = State::Closing(id);
                    self.last_activity = now;
                }
            }
            State::Closing(id) => {
                return Ok(!matches!(
                    net.tcp(id).state(),
                    tcp::State::Closed | tcp::State::TimeWait
                ));
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_authorities_and_nonpublic_destinations() {
        assert_eq!(
            target(b"CONNECT www.example.com:443 HTTP/1.1\r\nHost: ignored"),
            Some("www.example.com")
        );
        for line in [
            "GET / HTTP/1.1",
            "CONNECT a.b:80 HTTP/1.1",
            "CONNECT x@a.b:443 HTTP/1.1",
            "CONNECT [::1]:443 HTTP/1.1",
            "CONNECT a..b:443 HTTP/1.1",
        ] {
            assert_eq!(target(line.as_bytes()), None);
        }
        for addr in [
            "127.0.0.1",
            "100.64.1.1",
            "192.168.42.1",
            "172.31.2.1",
            "10.0.0.1",
            "169.254.169.254",
            "224.0.0.1",
        ] {
            assert!(!public(addr.parse().unwrap()));
        }
        assert!(public(Ipv4Addr::new(1, 1, 1, 1)));
    }
}
