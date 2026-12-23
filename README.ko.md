<p align="center">
  <img src="assets/icon.png" width="76" height="76" alt="">
</p>
<h1 align="center">TetherLite</h1>
<p align="center"><strong>Mac에서 쓰는 Android USB 테더링</strong><br>
폰에 앱을 설치할 필요 없이 Mac 메뉴 막대에서 RNDIS 연결을 관리합니다.</p>
<p align="center">
  <a href="#시작하기"><strong>시작하기</strong></a> ·
  <a href="#관리자-권한">관리자 권한</a> ·
  <a href="#문제-해결">문제 해결</a> ·
  <a href="README.md">English</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/usb-ko-dark.webp">
  <img src="assets/usb-ko-light.webp" width="100%" alt="USB 연결 상태에서 수신·송신 속도와 연결 해제 버튼을 보여주는 TetherLite 메뉴">
</picture>
<p align="center"><sub>속도는 예시입니다 · Apple silicon · 소스 빌드 베타</sub></p>

## 내 폰에도 필요한가요?

먼저 **데이터 전송이 되는 USB 케이블**로 폰과 Mac을 연결하세요. 폰에서 **USB 테더링**을 켜고 Mac의 **시스템 설정 → 네트워크**를 엽니다.

| 지금 상태 | 다음 단계 |
| --- | --- |
| 이더넷 연결이 생기고 인터넷도 됩니다 | 그대로 쓰세요. NCM과 ECM은 보통 macOS가 직접 처리합니다. |
| Mac이 USB 장치는 인식하지만 네트워크 연결은 생기지 않습니다 | 폰이 RNDIS 방식이면 TetherLite로 연결할 수 있습니다. |
| Mac에서 폰이 아예 보이지 않습니다 | 폰 잠금을 풀고 액세서리 연결을 허용하세요. 충전 전용 케이블이라면 교체하세요. |

메뉴에서 연결하면 Mac의 **IPv4** 기본 경로가 폰으로 바뀝니다. IPv6는 기존 경로로 나갑니다. 통신사 테더링 한도는 그대로 적용됩니다.

## 시작하기

이 베타는 **Apple silicon Mac(macOS 14 이상)**을 대상으로 빌드합니다. Apple의 Command Line Tools(`xcode-select --install`)와 Cargo·rustfmt·Clippy가 포함된 [안정 버전 Rust](https://www.rust-lang.org/tools/install)가 필요합니다. 첫 빌드에는 의존성을 내려받을 인터넷 연결이 필요합니다.

```sh
git clone https://github.com/minigold92/TetherLite.git
cd TetherLite
make test
make app
open target/TetherLitePersonal.app
```

`sudo` 없이 평소 계정으로 실행하세요. 유료 Apple 개발자 계정 없이 로컬 임시 서명으로 빌드합니다. Apple 공증을 받은 배포판은 아닙니다. Gatekeeper와 시스템 무결성 보호(SIP)는 켜 두세요.

1. **헬퍼를 한 번 등록합니다.** 메뉴 막대의 곡선 두 개를 누르고 **헬퍼 등록…**을 선택한 뒤 macOS 창에서 승인하세요. [설치되는 항목](#관리자-권한)을 먼저 확인하거나, 등록 없이 [앱별 프록시](#헬퍼-없이-쓰기)를 쓸 수도 있습니다.
2. **신뢰하는 폰 한 대만 연결합니다.** 갤럭시는 **설정 → 연결 → 모바일 핫스팟 및 테더링 → USB 테더링**을 켜세요. USB 디버깅은 필요 없습니다.
3. **Mac 전체 연결**을 누르고 브라우저에서 웹사이트를 열어 보세요. 메뉴의 수신·송신 속도는 현재 Mac에서 오가는 데이터입니다. 별도 속도 측정 서버에는 접속하지 않습니다.

계속 쓰려면 앱을 종료한 뒤 `target/TetherLitePersonal.app`을 응용 프로그램 폴더에 복사하고 그쪽에서 다시 여세요. 두 복사본을 동시에 실행하지 마세요.

### 메뉴 막대 읽는 법

<img src="assets/marks.png" width="200" alt="밝고 어두운 메뉴 막대에 표시된 대기, 처리 중, 연결, 중단, 등록 상태">

왼쪽부터 **대기 · 처리 중 · 연결됨 · 끊김 또는 확인 필요 · 등록 또는 갱신**입니다. 연결되면 두 곡선이 맞물리고 끊기면 대각선으로 벌어집니다. 마우스를 올리면 상태가, 누르면 다음에 할 일이 보입니다.

**연결 해제**를 누르면 메뉴가 남고 **종료**를 누르면 앱도 닫힙니다. Mac이 잠자기에 들어가면 메뉴에서 시작한 연결을 끊습니다. 깨어난 뒤에는 직접 다시 연결하세요.

## 관리자 권한

폰과 통신하는 USB 엔진은 일반 사용자 권한으로 실행됩니다. Mac 전체를 연결할 때만 별도 헬퍼가 root 권한으로 가상 인터페이스(`utun`)를 만들고 임시 IPv4 경로와 DNS를 설정합니다. 연결이 끝나면 헬퍼가 종료되고, 재부팅해도 등록은 유지됩니다.

- 관리자 승인은 macOS가 처리합니다. TetherLite는 암호를 저장하지 않습니다.
- 헬퍼는 XPC로 사용자와 USB 엔진의 코드 해시를 확인합니다. 그 사용자 권한으로 승인된 엔진을 실행할 수 있는 다른 프로그램도 연결을 요청할 수 있습니다. 새 빌드에서 엔진이 바뀌면 **헬퍼 갱신…**으로 다시 승인하세요.
- USB 정보로는 통신 방식만 알 수 있고 장치 소유자를 확인할 수는 없습니다. 연결한 폰이 공유기 역할을 하므로 신뢰하는 기기만 사용하세요.

<details>
<summary>설치되는 파일과 승인 전 살펴볼 코드</summary>

| 파일 | 용도 |
| --- | --- |
| `/Library/PrivilegedHelperTools/local.tetherlite.personal.session` | root 소유의 네트워크 헬퍼 |
| `/Library/LaunchDaemons/local.tetherlite.personal.session.plist` | 요청 시 실행하는 launchd 등록 정보, 사용자 ID, 승인된 엔진 해시 |

[등록과 복구](native/setup.sh), [헬퍼 인증과 네트워크 설정](native/session.c), [세션 관리](src/host.rs), [패킷 전달](src/bridge.rs) 코드를 확인할 수 있습니다. USB 데이터는 일반 사용자 권한으로 처리합니다. 제어 연결이 끊기거나 엔진에서 주기적으로 보내는 신호가 멈추면 헬퍼가 종료됩니다.

</details>

### 헬퍼 없이 쓰기

프록시를 설정할 수 있는 앱 하나만 연결한다면 **Mac 전체 연결** 대신 `serve`를 쓰세요. Mac의 경로와 DNS 설정은 바뀌지 않습니다. `make app`을 마친 뒤 소스 폴더에서 실행합니다.

```sh
CLI=target/TetherLitePersonal.app/Contents/MacOS/tetherlite
"$CLI" scan
"$CLI" serve
```

`scan`은 장치를 열지 않고 USB 인터페이스를 나열합니다. `serve`가 출력한 **HTTP 프록시** 주소를 사용할 앱에 지정하세요. 공인 IPv4 목적지의 TCP 443으로 보내는 HTTP CONNECT만 지원합니다. 이 Mac의 다른 프로세스도 실행 중인 로컬 프록시를 인증 없이 쓸 수 있습니다. 프록시 통신은 Mac의 VPN과 별도로 폰을 통해 나갑니다. 중지하려면 <kbd>Ctrl</kbd> + <kbd>C</kbd>를 누르고 앱의 프록시 설정을 해제하세요.

## 제거하기

**연결 해제 → 헬퍼 제거…** 순서로 누르고 macOS 창에서 승인하세요. 그다음 앱을 **종료**하고 휴지통에 넣으세요. **앱만 지우면 헬퍼 등록이 남습니다.** 이미 앱을 지웠다면 다시 빌드한 뒤 등록한 사용자 계정에서 `target/TetherLitePersonal.app/Contents/MacOS/tetherlite remove-helper`를 실행하세요.

## 문제 해결

<details>
<summary>USB 연결이 끊겼거나, 연결됐는데 인터넷이 안 됩니다</summary>

<img src="assets/menu-ko.png" width="300" alt="끊김 상태의 다시 연결 버튼">

먼저 폰에서 인터넷이 되는지 확인하세요. 케이블을 다시 꽂고 USB 테더링을 껐다 켠 뒤 **다시 연결**을 누르세요. 통신이 뜸해지면 앱은 ARP로 폰이 응답하는지 확인합니다. **연결됨**은 USB 경로가 열렸다는 뜻입니다. 모바일 데이터가 끊긴 경우에도 표시될 수 있습니다.

헬퍼 등록이 안 되면 **시스템 설정 → 일반 → 로그인 항목 및 확장 프로그램**에서 백그라운드 실행 권한을 확인하세요.

</details>

<details>
<summary>VPN이나 Tailscale을 함께 써도 되나요?</summary>

TetherLite는 충돌하는 터널 경로를 감지하면 연결을 중단합니다. VPN을 자동으로 끄지 않습니다. 네트워크 정책이 허용하면 USB를 먼저 연결한 뒤 VPN을 켜고, VPN 앱에서 경로와 DNS를 확인하세요. TetherLite 자체는 VPN이 아니며 다른 회선의 통신을 차단하지도 않습니다.

</details>

<details>
<summary>연결 해제 후 ‘확인 필요’가 표시됩니다</summary>

다른 TetherLite 연결을 종료하고 **상태 다시 확인**을 누르세요. 다음 명령은 상태만 조회합니다.

```sh
printf 'list State:/Network/Service/TetherLite/.*\n' | scutil
route -n get default
launchctl print system/local.tetherlite.personal.session
```

연결을 해제하면 임시 키가 사라지고 macOS가 남은 회선을 선택합니다. 헬퍼를 제거하기 전에는 미실행 상태로 등록이 남아 있을 수 있습니다. `utun`은 VPN이 쓰는 인터페이스일 수도 있으니 임의로 지우지 마세요.

</details>

## 호환성과 기여

[![macOS 빌드와 테스트](https://github.com/minigold92/TetherLite/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/minigold92/TetherLite/actions/workflows/ci.yml)

**실기 확인:** Galaxy S25 Ultra(Android 17·One UI 9)와 Apple silicon Mac(macOS 27) 조합에서 앱 0.4.0으로 USB 경로를 통한 HTTPS 응답을 확인했습니다. 당시 Tailscale은 출구 노드 없이 사용 중이었습니다. 다른 기종, 이전 macOS 버전, 전체 터널 VPN은 추가 사례가 필요합니다.

[USB 인식 코드](src/link.rs)는 `e0/01/03`, `02/02/ff`, `ef/04/01`과 바로 다음 CDC 데이터 인터페이스를 찾습니다. `make test`는 프로토콜, 가상 네트워크 장애, 로컬 XPC 인증을 확인합니다. `make preview`는 한글·영문 메뉴를 라이트·다크 모드로 렌더링합니다. CI에서는 관리자 헬퍼를 설치하거나 실제 폰에 접속하지 않습니다.

[기기 호환성이나 문제를 제보](https://github.com/minigold92/TetherLite/issues/new)할 때는 폰 모델, Android와 macOS 버전, `scan`에 표시된 규격, 실패한 단계를 알려주세요. 일련번호, IP 주소, VPN 상대 이름, 인증 정보, 시스템 로그 원문은 제외해 주세요.

## 라이선스와 출처

[MIT](LICENSE-MIT). [RNDIS 코드](src/rndis.rs)는 [Philipp Rolinek의 UsbTether](https://github.com/PhilRoli/usbtether/tree/9c4cc0f267e5e1663d35fa134129193a45882891)를 수정해 사용했습니다. 원 프로젝트는 [Nurzhan Kazbekov의 rtether](https://github.com/nkazbekov/rtether)에서 파생됐습니다. 기존 저작권 고지는 유지했습니다. nusb, smoltcp 등 의존성에는 각각의 라이선스가 적용됩니다.
