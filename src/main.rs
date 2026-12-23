//! Single foreground session. USB is only claimed on explicit user request.
mod bridge;
mod host;
mod link;
mod network;
#[cfg(test)]
mod offline;
mod proxy;
mod rndis;

use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::process::ExitCode;
use std::time::{Duration, Instant};

fn text(ko: &'static str, en: &'static str) -> &'static str {
    static KOREAN: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|s| !s.is_empty())
            .is_some_and(|s| s.starts_with("ko"))
    });
    if *KOREAN { ko } else { en }
}

fn help() -> &'static str {
    text(
        "TetherLite — Android USB

  scan            USB 규격 확인 (장치를 열지 않음)
  check-build     개인용 로컬 서명 확인
  install-helper  헬퍼 등록·갱신 (관리자 승인)
  remove-helper   헬퍼 삭제 (관리자 승인)
  connect         Mac 전체 IPv4 연결 (등록 후 사용)
  serve           앱별 HTTPS 프록시 (헬퍼 불필요)

일반 사용자로 실행하세요. 종료: Ctrl+C. IPv6는 기존 경로를 사용합니다.
serve는 이 Mac의 다른 프로세스에서도 사용할 수 있습니다.",
        "TetherLite — Android USB

  scan            List compatible USB interfaces without opening them
  check-build     Verify the local ad-hoc signature
  install-helper  Register or update the helper (admin approval)
  remove-helper   Remove the helper (admin approval)
  connect         Route Mac IPv4 over USB (requires the helper)
  serve           Start an app-specific HTTPS proxy (no helper)

Run as your normal user. Press Ctrl+C to stop. IPv6 keeps its existing route.
Other local processes can use the proxy while serve is running.",
    )
}

fn serve() -> io::Result<()> {
    let phone = link::phone()?;
    let (mut link, mac) = link::Usb::open(phone)?;
    let mut net = network::Network::new(&mut link, mac);
    let started = Instant::now();
    let mut listener = None;
    let mut proxy = proxy::Proxy::default();
    eprintln!(
        "{}",
        text(
            "USB 연결됨. 폰에서 DHCP 응답을 기다립니다.",
            "USB link up. Waiting for DHCP."
        )
    );
    loop {
        let now = started.elapsed();
        let ready = net.poll(&mut link, now)?;
        if ready && listener.is_none() {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            socket.set_nonblocking(true)?;
            let addr = socket.local_addr()?;
            println!(
                "{} http://{addr}",
                text("로컬 HTTPS 프록시:", "Local HTTPS proxy:")
            );
            listener = Some(socket);
        } else if !ready && now >= Duration::from_secs(20) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                text(
                    "DHCP 응답 없음. USB 테더링과 모바일 데이터를 확인하세요.",
                    "No DHCP response. Check USB tethering and mobile data.",
                ),
            ));
        }
        if let Some(listener) = &listener {
            if proxy.has_room() {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(true)?;
                        proxy.accept(stream, now);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                    Err(e) => return Err(e),
                }
            }
            proxy.poll(&mut net, now);
        }
        link.wait(net.delay(now).min(proxy.wait_limit()))?;
    }
}

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if args.next().is_some() {
        return Err(io::Error::other(help()));
    }
    match command.as_deref().and_then(|s| s.to_str()) {
        None if command.is_none() => println!("{}", help()),
        Some("--help" | "-h") => println!("{}", help()),
        Some("scan") => {
            let (devices, native) = link::scan()?;
            for d in &devices {
                println!("USB RNDIS {:04x}:{:04x}", d.vendor_id(), d.product_id());
            }
            println!(
                "RNDIS: {} · NCM/ECM: {native} ({})",
                devices.len(),
                text("macOS 기본 처리", "native macOS")
            );
        }
        Some("check-build") => return host::check_build(),
        Some("install-helper") => return host::manage(true),
        Some("remove-helper") => return host::manage(false),
        Some("serve") => return serve(),
        Some("connect") => return host::run(),
        _ => return Err(io::Error::other(help())),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if error.kind() == io::ErrorKind::NotConnected {
                eprintln!("LINK_LOST");
            }
            eprintln!("TetherLite: {error}");
            ExitCode::FAILURE
        }
    }
}
