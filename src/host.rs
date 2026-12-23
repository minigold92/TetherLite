//! The unprivileged USB worker owns the data plane. Only a short-lived, pinned
//! native executable creates utun and owns temporary SystemConfiguration keys.
use crate::bridge::{Bridge, Lease};
use crate::{link, network::Network};
use smoltcp::phy::Device;
use std::ffi::{CStr, OsStr};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::mem::{self, size_of};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn request_stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/session"));
const HASH: &str = env!("SESSION_SHA256");
const PLIST: &str = "/Library/LaunchDaemons/local.tetherlite.personal.session.plist";
const TOOL: &str = "/Library/PrivilegedHelperTools/local.tetherlite.personal.session";
unsafe extern "C" {
    fn tl_submit(fd: libc::c_int) -> *mut libc::c_void;
    fn tl_finish(connection: *mut libc::c_void);
}
const SETUP: &str = include_str!("../native/setup.sh");
use crate::text;
fn vpn_conflict() -> io::Error {
    io::Error::other(text(
        "기존 VPN이 인터넷 경로를 사용 중입니다. VPN 설정은 변경하지 않았습니다. USB를 먼저 연결하세요.",
        "A VPN owns this route. No settings changed. Connect USB before starting your VPN.",
    ))
}

struct Stage(PathBuf);
impl Stage {
    fn create() -> io::Result<Self> {
        let mut path = *b"/private/tmp/tetherlite.XXXXXXXXXXXX\0";
        // mkdtemp creates an exclusive 0700 directory. All shell arguments below
        // come from this fixed template, the build hash, or parsed numeric values.
        let ptr = unsafe { libc::mkdtemp(path.as_mut_ptr().cast()) };
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let root = OsStr::from_bytes(unsafe { CStr::from_ptr(ptr) }.to_bytes());
        Ok(Self(PathBuf::from(root)))
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("session"));
        let _ = fs::remove_dir(&self.0);
    }
}

fn engine_hash() -> io::Result<String> {
    // Resolve the running worker by PID, not by an interchangeable file path.
    let result = Command::new("/usr/bin/codesign")
        .args(["--display", "--verbose=4"])
        .arg(std::process::id().to_string())
        .output()?;
    let signature = String::from_utf8_lossy(&result.stderr);
    let hash = signature
        .lines()
        .find_map(|s| s.strip_prefix("CDHash="))
        .filter(|s| s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit()));
    if !result.status.success()
        || !signature.lines().any(|l| l == "Signature=adhoc")
        || !signature.contains("runtime)")
    {
        return Err(io::Error::other(text(
            "개인용 로컬 서명 빌드에서만 등록할 수 있습니다.",
            "Run the locally signed worker inside the app built with make app.",
        )));
    }
    hash.map(str::to_owned).ok_or_else(|| {
        io::Error::other(text(
            "앱 코드 해시를 읽을 수 없습니다.",
            "Cannot read the worker's code hash.",
        ))
    })
}

pub fn check_build() -> io::Result<()> {
    let _ = engine_hash()?;
    println!(
        "{}",
        text(
            "개인용 임시 서명 확인 · 인증서 사용 안 함",
            "Verified local ad-hoc signature · no signing certificate"
        )
    );
    Ok(())
}

fn registered_build() -> io::Result<bool> {
    let value = Command::new("/usr/bin/plutil")
        .args(["-extract", "ProgramArguments.2", "raw", PLIST])
        .output()?;
    if !value.status.success() || String::from_utf8_lossy(&value.stdout).trim() != engine_hash()? {
        return Ok(false);
    }
    let mut tool = match File::open(TOOL) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if tool.metadata()?.len() != HELPER.len() as u64 {
        return Ok(false);
    }
    let mut bytes = [0; 8192];
    for expected in HELPER.chunks(bytes.len()) {
        let section = &mut bytes[..expected.len()];
        tool.read_exact(section)?;
        if section != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn manage(install: bool) -> io::Result<()> {
    let uid = unsafe { libc::getuid() };
    if uid == 0 || unsafe { libc::geteuid() } != uid {
        return Err(io::Error::other(text(
            "일반 사용자로 실행하세요.",
            "Run as your normal user.",
        )));
    }
    let stage = Stage::create()?;
    let operation = if install { "install" } else { "remove" };
    let pin = engine_hash()?;
    let path = stage.0.join("session");
    if install {
        File::create_new(&path)?.write_all(HELPER)?;
    }
    // No caller-controlled shell input. The authorization prompt is never in the connect path.
    let script = format!(
        "set -- {operation} {uid} {pin} {HASH} {}\n{SETUP}",
        path.display()
    );
    let result = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "do shell script (item 1 of argv) with administrator privileges",
            "-e",
            "end run",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()?;
    if !result.status.success() {
        let detail = String::from_utf8_lossy(&result.stderr);
        let reason = if detail.contains("(-128)") {
            text(
                "관리자 승인을 취소했습니다.",
                "Administrator approval was cancelled.",
            )
        } else if detail.contains("(4)") {
            text(
                "기존 USB 연결을 먼저 해제하세요.",
                "Disconnect the current USB session first.",
            )
        } else if detail.contains("(5)") {
            text(
                "다른 사용자 또는 확인되지 않은 설치 파일입니다. 변경하지 않았습니다.",
                "Installation belongs to another user or cannot be verified. No changes made.",
            )
        } else if detail.contains("(8)") {
            text(
                "헬퍼 파일을 검증하지 못했습니다. 앱을 다시 빌드하세요.",
                "Helper verification failed. Rebuild the app.",
            )
        } else if detail.contains("(11)") {
            text(
                "이전 헬퍼 복구 실패. 등록을 다시 확인하세요.",
                "Could not reload the previous helper. Check registration before reconnecting.",
            )
        } else {
            text(
                "헬퍼 등록 변경 실패. macOS의 백그라운드 실행 권한을 확인하세요.",
                "Registration failed. Check background permissions in System Settings.",
            )
        };
        return Err(io::Error::other(reason));
    }
    if install && !registered_build()? {
        return Err(io::Error::other(text(
            "등록한 빌드가 일치하지 않습니다.",
            "Registered helper does not match this build.",
        )));
    }
    Ok(())
}

fn route(to: &str) -> io::Result<Option<String>> {
    lookup(to, None)
}

fn lookup(to: &str, scope: Option<&str>) -> io::Result<Option<String>> {
    let mut cmd = Command::new("/sbin/route");
    cmd.env("LC_ALL", "C").args(["-n", "get", "-inet"]);
    if let Some(name) = scope {
        cmd.args(["-ifscope", name]);
    }
    let result = cmd.arg(to).output()?;
    parse_route(
        result.status.success(),
        &String::from_utf8_lossy(&result.stdout),
        &String::from_utf8_lossy(&result.stderr),
    )
}

fn parse_route(success: bool, output: &str, err: &str) -> io::Result<Option<String>> {
    if [
        "not in table",
        "not found",
        "Network is unreachable",
        "No route to host",
    ]
    .iter()
    .any(|m| err.contains(m) || output.contains(m))
    {
        return Ok(None);
    }
    if !success {
        return Err(io::Error::other(text(
            "Mac 경로를 확인할 수 없습니다.",
            "Could not read the route table.",
        )));
    }
    output
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("interface:")
                .map(|v| Some(v.trim().to_owned()))
        })
        .ok_or_else(|| {
            io::Error::other(text(
                "경로의 인터페이스를 확인할 수 없습니다.",
                "Could not identify the route interface.",
            ))
        })
}

fn is_vpn(name: &str) -> bool {
    ["utun", "ppp", "ipsec", "tun", "tap"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

// Read only the routing table. These lookups never send traffic to the addresses.
fn preflight(lease: Lease) -> io::Result<()> {
    for address in [
        "default",
        "1.1.1.1",
        "208.67.222.222",
        &lease.gateway.to_string(),
        &lease.address.to_string(),
    ] {
        if route(address)?.as_deref().is_some_and(is_vpn) {
            return Err(vpn_conflict());
        }
    }
    Ok(())
}

fn read_tunnel(peer: &UnixStream) -> io::Result<(File, String)> {
    let fd = peer.as_raw_fd();
    // This is a private socketpair. Only the privileged XPC service got the other half.
    let mut tag = [0u8];
    let mut vec = libc::iovec {
        iov_base: tag.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control = [0usize; 8];
    // recvmsg initializes the control buffer; require exactly one SCM_RIGHTS fd.
    let file = unsafe {
        let mut msg: libc::msghdr = mem::zeroed();
        msg.msg_iov = &mut vec;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = size_of::<[usize; 8]>() as _;
        if libc::recvmsg(fd, &mut msg, 0) != 1 {
            return Err(io::Error::other(text(
                "가상 인터페이스를 만들지 못했습니다. 헬퍼 등록과 백그라운드 권한을 확인하세요.",
                "Could not create the interface. Check helper registration and background permissions.",
            )));
        }
        if tag[0] == b'C' {
            return Err(io::Error::other(text(
                "USB 주소가 기존 네트워크와 겹칩니다. 폰의 USB 테더링을 껐다 켜세요.",
                "USB conflicts with a local address. Toggle tethering on the phone.",
            )));
        }
        let h = libc::CMSG_FIRSTHDR(&msg);
        if tag[0] != b'T'
            || msg.msg_flags & libc::MSG_CTRUNC != 0
            || h.is_null()
            || (*h).cmsg_level != libc::SOL_SOCKET
            || (*h).cmsg_type != libc::SCM_RIGHTS
            || (*h).cmsg_len != libc::CMSG_LEN(size_of::<i32>() as _)
        {
            return Err(io::Error::other(text(
                "헬퍼 응답 형식 오류",
                "Invalid helper response.",
            )));
        }
        let raw = libc::CMSG_DATA(h).cast::<i32>().read_unaligned();
        File::from_raw_fd(raw)
    };
    let mut name = [0u8; libc::IFNAMSIZ];
    let mut n = name.len() as libc::socklen_t;
    let raw = file.as_raw_fd();
    if unsafe { libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) } < 0
        || unsafe {
            libc::getsockopt(
                raw,
                libc::SYSPROTO_CONTROL,
                libc::UTUN_OPT_IFNAME,
                name.as_mut_ptr().cast(),
                &mut n,
            )
        } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let name = CStr::from_bytes_until_nul(&name)
        .map_err(io::Error::other)?
        .to_str()
        .map_err(io::Error::other)?;
    if !name.starts_with("utun") {
        return Err(io::Error::other("unexpected tunnel"));
    }
    Ok((file, name.to_owned()))
}

fn request(lease: Lease, mtu: u16) -> [u8; 18] {
    let mut msg = [0; 18];
    msg[..4].copy_from_slice(b"TL01");
    msg[4..8].copy_from_slice(&lease.address.octets());
    msg[8..12].copy_from_slice(&lease.gateway.octets());
    msg[12..16].copy_from_slice(&lease.dns.octets());
    msg[16..].copy_from_slice(&mtu.to_be_bytes());
    msg
}

fn acquire(
    lease: Lease,
    mtu: usize,
    parent: Option<i32>,
) -> io::Result<(UnixStream, File, String)> {
    preflight(lease)?;
    let (mut peer, other) = UnixStream::pair()?;
    peer.set_read_timeout(Some(Duration::from_secs(5)))?;
    peer.set_write_timeout(Some(Duration::from_secs(3)))?;
    peer.write_all(&request(lease, mtu as u16))?;
    // xpc_dictionary_set_fd duplicates the endpoint. Keep the connection alive
    // until the service has accepted it or the bounded read has failed.
    let connection = unsafe { tl_submit(other.as_raw_fd()) };
    if connection.is_null() {
        return Err(io::Error::other(text(
            "시스템 헬퍼를 열 수 없습니다.",
            "Cannot open the system helper.",
        )));
    }
    drop(other);
    let result = read_tunnel(&peer);
    unsafe {
        tl_finish(connection);
    }
    let (tunnel, name) = result?;
    preflight(lease)?;
    if should_stop(parent, &STOP)? {
        return Err(io::Error::other(text("연결 취소", "Connection cancelled.")));
    }
    peer.write_all(b"KK")?;
    let mut ready = [0];
    peer.read_exact(&mut ready)?;
    if ready[0] != b'R' {
        return Err(io::Error::other(text(
            "임시 경로 적용 실패",
            "Could not apply the temporary route.",
        )));
    }
    peer.set_nonblocking(true)?;
    Ok((peer, tunnel, name))
}

fn heartbeat(peer: &mut UnixStream) -> io::Result<()> {
    match peer.read(&mut [0]) {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => peer.write_all(b"K"),
        _ => Err(io::Error::other(text(
            "네트워크 헬퍼가 종료됐습니다.",
            "The network helper stopped.",
        ))),
    }
}

fn should_stop(parent: Option<i32>, requested: &AtomicBool) -> io::Result<bool> {
    if requested.load(Ordering::Relaxed) {
        return Ok(true);
    }
    if parent.is_some_and(|pid| pid != unsafe { libc::getppid() }) {
        return Err(io::Error::other(text(
            "메뉴바 앱이 종료됐습니다.",
            "Menu bar app closed.",
        )));
    }
    Ok(false)
}

pub fn run() -> io::Result<()> {
    if unsafe { libc::geteuid() } == 0 {
        return Err(io::Error::other(text(
            "sudo 없이 실행하세요.",
            "Run without sudo.",
        )));
    }
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        if unsafe { libc::signal(signal, request_stop as *const () as libc::sighandler_t) }
            == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error());
        }
    }
    let parent = std::env::var("TETHERLITE_PARENT")
        .ok()
        .map(|s| s.parse::<i32>().map_err(io::Error::other))
        .transpose()?;
    if should_stop(parent, &STOP)? {
        return Ok(());
    }
    let phone = link::phone()?;
    if !registered_build()? {
        println!("UPDATE");
        return Err(io::Error::other(text(
            "이 빌드의 헬퍼 등록이 필요합니다. 메뉴에서 등록하거나 갱신하세요.",
            "Register or update the helper for this build in the menu.",
        )));
    }
    if route("default")?.as_deref().is_some_and(is_vpn) {
        return Err(vpn_conflict());
    }
    let product = format!("{:04x}:{:04x}", phone.vendor_id(), phone.product_id());
    let (mut usb, mac) = link::Usb::open(phone)?;
    let mut net = Network::new(&mut usb, mac);
    let mut bridge = Bridge::<File>::new(mac);
    let start = Instant::now();
    let lease = loop {
        if should_stop(parent, &STOP)? {
            return Ok(());
        }
        if bridge.pump(&mut usb, &mut net, start.elapsed())? {
            break bridge.lease.unwrap();
        }
        if start.elapsed() > Duration::from_secs(20) {
            return Err(io::Error::other(text(
                "폰의 DHCP 또는 ARP 응답이 없습니다. USB 테더링을 껐다 켜세요.",
                "No DHCP or ARP response. Toggle tethering on your phone.",
            )));
        }
        usb.wait(Duration::from_millis(30))?;
    };
    println!("ROUTING");
    let (mut peer, tun, name) =
        acquire(lease, usb.capabilities().max_transmission_unit - 14, parent)?;
    bridge.tunnel = Some(tun);
    let applied = Instant::now();
    let mut checked = None;
    let mut last_status = None;
    let mut next_check = Duration::ZERO;
    let mut lost_since = None;
    loop {
        if should_stop(parent, &STOP)? {
            return Ok(());
        }
        bridge.pump(&mut usb, &mut net, start.elapsed())?;
        if checked.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(500)) {
            heartbeat(&mut peer)?;
            checked = Some(Instant::now());
            if applied.elapsed() >= next_check {
                let primary = route("default")?;
                let status = match primary.as_deref() {
                    Some(current) if current == name => Some("UP"),
                    Some(current)
                        if is_vpn(current)
                            && lookup("default", Some(&name))?.as_deref() == Some(&name) =>
                    {
                        Some("VPN")
                    }
                    _ => None,
                };
                if let Some(tag) = status {
                    if last_status != status {
                        println!("{tag} {name} · {product}");
                    }
                    last_status = status;
                    lost_since = None;
                    next_check = applied.elapsed() + Duration::from_secs(5);
                } else if lost_since.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_secs(5)
                {
                    return Err(io::Error::other(text(
                        "USB의 기본 IPv4 경로를 확인하지 못해 연결을 해제합니다.",
                        "Disconnected because the USB route could not be verified.",
                    )));
                }
            }
        }
        usb.wait(Duration::from_millis(2))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lease_wire_format_matches_native_helper() {
        let lease = Lease {
            address: "192.168.42.5".parse().unwrap(),
            gateway: "192.168.42.129".parse().unwrap(),
            dns: "8.8.8.8".parse().unwrap(),
        };
        assert_eq!(
            request(lease, 1500),
            *b"TL01\xc0\xa8\x2a\x05\xc0\xa8\x2a\x81\x08\x08\x08\x08\x05\xdc"
        );
    }
    #[test]
    fn disconnected_mac_can_bootstrap_but_unknown_output_fails_closed() {
        for success in [true, false] {
            assert_eq!(
                parse_route(
                    success,
                    "",
                    "route: writing to routing socket: not in table"
                )
                .unwrap(),
                None
            );
        }
        assert_eq!(
            parse_route(true, "  interface: utun8\n", "")
                .unwrap()
                .as_deref(),
            Some("utun8")
        );
        assert!(parse_route(false, "", "permission denied").is_err());
        assert!(parse_route(true, "unknown", "").is_err());
    }
    #[test]
    fn lost_helper_ends_client_lease() {
        let (mut client, mut helper) = UnixStream::pair().unwrap();
        client.set_nonblocking(true).unwrap();
        heartbeat(&mut client).unwrap();
        let mut b = [0];
        helper.read_exact(&mut b).unwrap();
        assert_eq!(b, *b"K");
        drop(helper);
        assert!(heartbeat(&mut client).is_err());
    }
    #[test]
    fn parent_death_and_vpn_routes_are_detected() {
        let requested = AtomicBool::new(false);
        assert!(!should_stop(None, &requested).unwrap());
        assert!(should_stop(Some(-1), &requested).is_err());
        requested.store(true, Ordering::Relaxed);
        assert!(should_stop(None, &requested).unwrap());
        assert!(is_vpn("utun7") && is_vpn("ipsec0") && !is_vpn("en0"));
    }
}
