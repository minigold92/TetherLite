use crate::rndis::{self, Control, PACKET_HEADER_LEN, RX_TRANSFER};
use crate::text;
use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, Direction, In, Out, TransferError};
use nusb::{DeviceInfo, Endpoint, MaybeFuture};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::time::Instant;
use std::io;
use std::time::Duration;

const QUEUE: usize = 8;

/// The USB descriptor, not the vendor, identifies the transport. Leave other
/// interfaces (including ADB, MTP and native Ethernet) alone.
fn rndis(class: u8, subclass: u8, protocol: u8) -> bool {
    matches!(
        (class, subclass, protocol),
        (0xe0, 1, 3) | (2, 2, 0xff) | (0xef, 4, 1)
    )
}

fn native_ethernet(class: u8, subclass: u8) -> bool {
    class == 2 && matches!(subclass, 6 | 13)
}
fn pair(interfaces: impl Iterator<Item = (u8, u8, u8, u8)>) -> Option<(u8, u8)> {
    // A composite phone may expose a second CDC data interface for a serial
    // modem. Only the interface directly after the unique RNDIS control belongs to us.
    let mut control = None;
    let mut data = [false; 256];
    for (number, class, sub, protocol) in interfaces {
        if rndis(class, sub, protocol) {
            if control.replace(number).is_some() {
                return None;
            }
        } else if class == 0x0a {
            let seen = &mut data[usize::from(number)];
            if *seen {
                return None;
            }
            *seen = true;
        }
    }
    let ctrl = control?;
    let adjacent = ctrl.checked_add(1)?;
    data[usize::from(adjacent)].then_some((ctrl, adjacent))
}

fn interfaces(d: &DeviceInfo) -> Option<(u8, u8)> {
    pair(
        d.interfaces()
            .map(|i| (i.interface_number(), i.class(), i.subclass(), i.protocol())),
    )
}

pub fn scan() -> io::Result<(Vec<DeviceInfo>, usize)> {
    let mut devices = Vec::new();
    let mut native = 0;
    for info in nusb::list_devices().wait().map_err(io::Error::other)? {
        if interfaces(&info).is_some() {
            devices.push(info);
        } else if info
            .interfaces()
            .any(|i| native_ethernet(i.class(), i.subclass()))
        {
            native += 1;
        }
    }
    Ok((devices, native))
}

pub fn phone() -> io::Result<DeviceInfo> {
    let (candidates, native) = scan()?;
    if candidates.is_empty() && native > 0 {
        return Err(io::Error::other(text(
            "폰의 USB 테더링을 확인하세요. NCM·ECM 장치는 시스템 설정의 네트워크에서 연결할 수 있습니다.",
            "Check USB tethering. For NCM or ECM, use System Settings → Network instead.",
        )));
    }
    single(candidates.into_iter())
}

pub fn single<T>(mut phones: impl Iterator<Item = T>) -> io::Result<T> {
    let phone = phones.next().ok_or_else(|| {
        io::Error::other(text(
            "Android RNDIS 장치가 없습니다. 폰에서 USB 테더링을 켜세요.",
            "No RNDIS device. Connect your phone and turn on USB tethering.",
        ))
    })?;
    if phones.next().is_some() {
        return Err(io::Error::other(text(
            "여러 대가 연결돼 있습니다. 사용할 폰 한 대만 연결하세요.",
            "Multiple RNDIS devices. Leave only your phone connected.",
        )));
    }
    Ok(phone)
}

fn bulk_error(error: TransferError) -> io::Error {
    match error {
        TransferError::Disconnected | TransferError::Cancelled => io::Error::new(
            io::ErrorKind::NotConnected,
            text("USB 연결이 끊겼습니다.", "USB link lost."),
        ),
        _ => io::Error::other(text(
            "USB 전송이 멈췄습니다. 폰의 테더링을 껐다 켜세요.",
            "USB transfer failed. Toggle tethering on the phone.",
        )),
    }
}

fn frame_limit(max_frame: u32, tx_limit: u32) -> Option<usize> {
    // Reserve one byte for a short USB transfer terminator.
    let mtu = max_frame
        .min(1500)
        .min(tx_limit.saturating_sub(PACKET_HEADER_LEN as u32 + 15));
    (mtu >= 576).then_some(mtu as usize + 14)
}

pub struct Usb {
    input: Endpoint<Bulk, In>,
    output: Endpoint<Bulk, Out>,
    _control: Control,
    incoming: Option<Buffer>,
    offset: usize,
    outgoing: Vec<Buffer>,
    max_packet: usize,
    mtu: usize,
}

impl Usb {
    pub fn open(info: DeviceInfo) -> io::Result<(Self, [u8; 6])> {
        let (ctrl, data) = interfaces(&info).ok_or_else(|| {
            io::Error::other(text(
                "USB 구성이 변경됐습니다.",
                "USB configuration changed.",
            ))
        })?;
        let dev = info.open().wait().map_err(io::Error::other)?;
        let claim = |id| dev.claim_interface(id).wait().map_err(io::Error::other);
        let mut control = Control::new(claim(ctrl)?);
        let interface = claim(data)?;
        let desc = interface
            .descriptor()
            .ok_or_else(|| io::Error::other("no RNDIS data descriptor"))?;
        let endpoint = |direction| {
            desc.endpoints()
                .find(|ep| ep.transfer_type() == TransferType::Bulk && ep.direction() == direction)
                .ok_or_else(|| io::Error::other("missing bulk endpoint"))
        };
        let rx = endpoint(Direction::In)?;
        let tx = endpoint(Direction::Out)?;
        let max_packet = tx.max_packet_size();
        if !matches!(max_packet, 8 | 16 | 32 | 64 | 512 | 1024)
            || !matches!(rx.max_packet_size(), 8 | 16 | 32 | 64 | 512 | 1024)
        {
            return Err(io::Error::other("invalid USB packet size"));
        }
        let mut input = interface
            .endpoint::<Bulk, In>(rx.address())
            .map_err(io::Error::other)?;
        let output = interface
            .endpoint::<Bulk, Out>(tx.address())
            .map_err(io::Error::other)?;
        let p = control.bring_up()?;
        let mtu = frame_limit(p.max_frame, p.tx_max_transfer)
            .filter(|_| p.mac != [0; 6] && p.mac[0] & 1 == 0)
            .ok_or_else(|| {
                io::Error::other(text(
                    "폰이 지원하지 않는 전송 규격을 보냈습니다.",
                    "Incompatible RNDIS MAC or transfer limits.",
                ))
            })?;
        // Some phones announce RNDIS before their tethering link is up.
        // If the optional media query isn't implemented, let DHCP decide.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            match control.media_connected() {
                Ok(false) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(200))
                }
                Ok(false) => {
                    return Err(io::Error::other(text(
                        "USB 테더링을 껐다 켜고 다시 연결하세요.",
                        "Toggle USB tethering and reconnect.",
                    )));
                }
                Err(e) if e.kind() == io::ErrorKind::NotConnected => return Err(e),
                _ => break,
            }
        }
        eprintln!(
            "RNDIS: MTU {}, single packet (device limit: {})",
            mtu - 14,
            p.max_packets_per_transfer
        );
        for _ in 0..QUEUE {
            let buffer = input.allocate(RX_TRANSFER);
            input.submit(buffer);
        }
        let outgoing = (0..QUEUE).map(|_| output.allocate(2048)).collect();
        Ok((
            Self {
                input,
                output,
                _control: control,
                incoming: None,
                offset: 0,
                outgoing,
                max_packet,
                mtu,
            },
            p.mac,
        ))
    }

    /// At most one completed IN buffer per poll: a busy device cannot starve timers.
    pub fn wait(&mut self, timeout: Duration) -> io::Result<()> {
        // Never block on an IN transfer while the upstream producer is backlogged.
        let timeout = if self.outgoing.is_empty() {
            Duration::ZERO
        } else {
            timeout
        };
        while self.output.pending() > 0 {
            let Some(done) = self.output.wait_next_complete(Duration::ZERO) else {
                break;
            };
            done.status.map_err(bulk_error)?;
            self.outgoing.push(done.buffer);
        }
        if self.outgoing.is_empty() {
            let done = self
                .output
                .wait_next_complete(Duration::from_secs(2))
                .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "USB write stalled"))?;
            done.status.map_err(bulk_error)?;
            self.outgoing.push(done.buffer);
        }
        if let Some(buffer) = self.incoming.take() {
            if rndis::frame(&buffer[self.offset..]).is_some() {
                self.incoming = Some(buffer);
                return Ok(());
            }
            self.input.submit(buffer);
        }
        if let Some(done) = self.input.wait_next_complete(timeout) {
            done.status.map_err(bulk_error)?;
            self.incoming = Some(done.buffer);
            self.offset = 0;
        }
        Ok(())
    }
}

pub struct Rx<'a>(&'a [u8]);
impl RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(self.0)
    }
}

pub struct Tx<'a> {
    output: &'a mut Endpoint<Bulk, Out>,
    spare: &'a mut Vec<Buffer>,
    max_packet: usize,
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut buf = self
            .spare
            .pop()
            .expect("token reserves one free USB buffer");
        buf.clear();
        buf.extend_from_slice(&rndis::header(len));
        let result = f(buf.extend_fill(len, 0));
        if buf.len().is_multiple_of(self.max_packet) {
            buf.extend_from_slice(&[0]);
        }
        self.output.submit(buf);
        result
    }
}

impl Device for Usb {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        if self.outgoing.is_empty() {
            return None;
        }
        let (frame, size) = rndis::frame(&self.incoming.as_ref()?[self.offset..])?;
        self.offset += size;
        Some((
            Rx(frame),
            Tx {
                output: &mut self.output,
                spare: &mut self.outgoing,
                max_packet: self.max_packet,
            },
        ))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        if self.outgoing.is_empty() {
            return None;
        }
        Some(Tx {
            output: &mut self.output,
            spare: &mut self.outgoing,
            max_packet: self.max_packet,
        })
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = self.mtu;
        caps.max_burst_size = Some(QUEUE);
        caps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_rndis_variants_without_claiming_native_ethernet_or_modems() {
        for ctrl in [(4, 224, 1, 3), (4, 2, 2, 255), (4, 239, 4, 1)] {
            assert_eq!(pair([ctrl, (5, 10, 0, 0)].into_iter()), Some((4, 5)));
            assert!(pair([ctrl, (7, 10, 0, 0)].into_iter()).is_none());
            assert!(pair([ctrl, (5, 10, 0, 0), (6, 2, 2, 255)].into_iter()).is_none());
        }
        for ctrl in [(0, 2, 6, 0), (0, 2, 13, 0), (0, 2, 2, 1), (0, 255, 66, 1)] {
            assert!(pair([ctrl, (1, 10, 0, 0)].into_iter()).is_none());
        }
        assert!(native_ethernet(2, 6) && native_ethernet(2, 13) && !native_ethernet(2, 2));
    }
    #[test]
    fn handles_small_transfer_limits_and_distinguishes_usb_loss() {
        assert_eq!(frame_limit(1500, 1558), Some(1513));
        assert_eq!(frame_limit(1500, 1559), Some(1514));
        assert_eq!(frame_limit(1500, 635), Some(590));
        assert_eq!(frame_limit(1500, 634), None);
        for error in [TransferError::Disconnected, TransferError::Cancelled] {
            assert_eq!(bulk_error(error).kind(), io::ErrorKind::NotConnected);
        }
        assert_ne!(
            bulk_error(TransferError::Stall).kind(),
            io::ErrorKind::NotConnected
        );
    }
    #[test]
    fn ignores_adb_and_rejects_ambiguous_composites() {
        let control = (0, 224, 1, 3);
        let data = (1, 10, 0, 0);
        let adb = (2, 255, 66, 1);
        assert_eq!(pair([adb, data, control].into_iter()), Some((0, 1)));
        assert!(pair([control, adb].into_iter()).is_none());
        assert_eq!(
            pair([control, data, (2, 2, 2, 1), (3, 10, 0, 0)].into_iter()),
            Some((0, 1))
        );
        assert!(pair([control, data, data].into_iter()).is_none());
        assert!(pair([(255, 224, 1, 3), (0, 10, 0, 0)].into_iter()).is_none());
        assert!(single([1, 2].into_iter()).is_err());
        assert!(single(std::iter::empty::<u8>()).is_err());
    }
}
