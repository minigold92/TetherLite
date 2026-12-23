<p align="center">
  <img src="assets/icon.png" width="76" height="76" alt="">
</p>
<h1 align="center">TetherLite</h1>
<p align="center"><strong>Android USB tethering for macOS</strong><br>
Connect an RNDIS phone from the Mac menu bar. Nothing to install on your phone.</p>
<p align="center">
  <a href="#get-started"><strong>Get started</strong></a> ·
  <a href="#permissions">Permissions</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="README.ko.md">한국어</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/usb-en-dark.webp">
  <img src="assets/usb-en-light.webp" width="100%" alt="TetherLite connected over USB, showing download and upload rates and a Disconnect button">
</picture>
<p align="center"><sub>Preview with sample rates · Apple silicon · Source beta</sub></p>

## Do you need TetherLite?

Plug your phone into your Mac with a **USB data cable** and turn on **USB tethering**. Check **System Settings → Network** on the Mac.

| What you see | What to do |
| --- | --- |
| The phone already works as an Ethernet connection | Use it directly. macOS usually handles NCM and ECM on its own. |
| The Mac sees the phone over USB but has no usable network connection | If the phone speaks RNDIS, TetherLite can provide the missing connection. |
| The Mac doesn’t see the phone at all | Unlock the phone, allow the accessory and try a data cable instead of a charge-only cable. |

The menu app routes **IPv4** through the phone. IPv6 keeps its existing route. Your carrier’s tethering limits still apply.

## Get started

The build targets **Apple silicon Macs running macOS 14 or later**. You’ll need Apple’s Command Line Tools (`xcode-select --install`) and [stable Rust](https://www.rust-lang.org/tools/install) with Cargo, rustfmt and Clippy. The first build needs an internet connection to fetch dependencies.

```sh
git clone https://github.com/minigold92/TetherLite.git
cd TetherLite
make test
make app
open target/TetherLitePersonal.app
```

Run these commands as your usual user, without `sudo`. The app uses a local ad-hoc signature. It isn’t notarized, and you don’t need a paid Apple developer account. Leave Gatekeeper and System Integrity Protection enabled.

1. **Approve the helper once.** Click the two curved pieces in the menu bar, choose **Register helper…**, then approve the macOS prompt. [See what gets installed](#permissions) or [use the app-specific proxy](#without-the-helper).
2. **Connect one trusted phone.** On Samsung, go to **Settings → Connections → Mobile Hotspot and Tethering → USB tethering**. Leave USB debugging off.
3. **Choose Connect Mac.** Open a website to check internet access. The menu shows the USB route and transfer rates measured on your Mac, not a carrier speed test.

For everyday use, quit TetherLite, copy `target/TetherLitePersonal.app` to Applications and open that copy. Avoid running two copies at once.

### Read the menu bar

<img src="assets/marks.png" width="200" alt="Light and dark menu bar symbols, from left to right: ready, working, connected, interrupted, setup">

**Ready → Working → Connected → Interrupted → Setup.** The pieces meet when connected and pull apart if the link drops. Hover for details. Click to see what to do next.

**Disconnect** stops sharing and leaves the menu available. **Quit** also closes the app. The menu ends the session on sleep; reconnect after wake.

## Permissions

The USB worker runs as your regular user. For a Mac-wide connection, a root helper creates a temporary `utun` interface and publishes the IPv4 route and DNS settings. The helper starts on demand and exits when the session ends. Its registration survives a reboot.

- TetherLite doesn’t store the administrator password. macOS handles approval.
- The helper checks the requesting user and the exact worker build through XPC. A process that can run that approved worker as your user can request a session. A changed worker requires **Update helper…**.
- USB descriptors identify the protocol, not the owner of the device. A connected phone acts as your router. Use only a device you trust.

<details>
<summary>Installed files and code to review before approval</summary>

| File | Purpose |
| --- | --- |
| `/Library/PrivilegedHelperTools/local.tetherlite.personal.session` | Root-owned network helper |
| `/Library/LaunchDaemons/local.tetherlite.personal.session.plist` | On-demand launchd registration, user ID and approved worker hash |

Review [registration and rollback](native/setup.sh), [helper authentication and network setup](native/session.c), [session lifecycle](src/host.rs) and [packet forwarding](src/bridge.rs). USB data stays in the unprivileged worker. The helper exits if its control channel closes or heartbeats stop.

</details>

### Without the helper

For one proxy-aware app, use `serve` instead of **Connect Mac**. It leaves macOS routes and DNS alone. From the source directory after `make app`:

```sh
CLI=target/TetherLitePersonal.app/Contents/MacOS/tetherlite
"$CLI" scan
"$CLI" serve
```

`scan` lists USB interfaces without opening them. Set the printed **HTTP proxy** URL in your client. Only HTTP CONNECT to public IPv4 destinations on TCP 443 is supported. Other processes on the Mac can use this unauthenticated loopback proxy. Its traffic goes through the phone independently of the Mac’s VPN. To stop, press <kbd>Ctrl</kbd> + <kbd>C</kbd> and remove the client’s proxy setting.

## Uninstall

Choose **Disconnect → Remove helper…**, approve removal, then **Quit** and move the app to Trash. **Deleting the app alone leaves the registration behind.** If you already deleted it, rebuild the app and run `target/TetherLitePersonal.app/Contents/MacOS/tetherlite remove-helper` as the user who registered it.

## Troubleshooting

<details>
<summary>USB disconnected, or connected without internet</summary>

<img src="assets/menu-en.png" width="300" alt="Disconnected menu with the Reconnect button">

Check that the phone itself has internet access. Reconnect the cable, toggle USB tethering, then choose **Reconnect**. The app checks the local link to the phone with ARP when it goes quiet. **Connected** confirms the route, not the phone’s mobile data service.

If registration failed, check **System Settings → General → Login Items & Extensions** for background permissions.

</details>

<details>
<summary>Can I keep my VPN or Tailscale running?</summary>

TetherLite stops if it detects a conflicting tunnel route. It doesn’t turn off your VPN. If your network policy allows it, establish USB first, then connect the VPN. Verify the routes and DNS in your VPN client. TetherLite is not a VPN or a kill switch.

</details>

<details>
<summary>The menu says “Check” after a disconnect</summary>

Close other TetherLite sessions and choose **Check again**. To inspect the state without changing it:

```sh
printf 'list State:/Network/Service/TetherLite/.*\n' | scutil
route -n get default
launchctl print system/local.tetherlite.personal.session
```

After disconnecting, the temporary keys should be absent. macOS selects the remaining route, if any. The job may still be registered but idle until you remove it. Don’t delete unfamiliar `utun` interfaces; they may belong to your VPN.

</details>

## Compatibility and contributions

[![macOS build and tests](https://github.com/minigold92/TetherLite/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/minigold92/TetherLite/actions/workflows/ci.yml)

**Tested on hardware:** Galaxy S25 Ultra, Android 17 / One UI 9, Apple silicon and macOS 27. The 0.4.0 app routed a real HTTPS request over USB with Tailscale running without an exit node. Other models, older macOS releases and full-tunnel VPNs need reports.

The [USB matcher](src/link.rs) looks for `e0/01/03`, `02/02/ff` or `ef/04/01` with an adjacent CDC data interface. `make test` checks protocol behavior, simulated network failures and local XPC authentication. `make preview` renders English and Korean menus in both appearances. CI does not install a helper or exercise a real phone.

[Report a device or issue](https://github.com/minigold92/TetherLite/issues/new) with your phone model, Android and macOS versions, the protocol from `scan`, and the step that failed. Please omit serial numbers, IP addresses, VPN peer names, credentials and raw logs.

## License and credits

[MIT](LICENSE-MIT). The [RNDIS code](src/rndis.rs) adapts [Philipp Rolinek’s UsbTether](https://github.com/PhilRoli/usbtether/tree/9c4cc0f267e5e1663d35fa134129193a45882891), derived from [Nurzhan Kazbekov’s rtether](https://github.com/nkazbekov/rtether). Original notices are preserved. Dependencies, including nusb and smoltcp, retain their own licenses.
