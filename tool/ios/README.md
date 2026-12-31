# iOS host, Packet Tunnel and widget extensions

Source of truth: `src-tauri/gen/apple/project.yml` (xcodegen). Do not edit
`billow.xcodeproj` by hand; regenerate it. `src-tauri/tauri.ios.conf.json` is
not needed: the host bundle id, entitlements and extension embedding all live
in `project.yml`.

| Target | Kind | Bundle id | Sources |
| --- | --- | --- | --- |
| `billow_iOS` | app | `app.billow.client` | Tauri `Sources/`, `network-extension/Host`, `network-extension/Shared` |
| `BillowMihomo` | packet-tunnel extension | `app.billow.client.mihomo` | `network-extension/Shared`, `network-extension/MihomoExtension`, `libmihomo_ios.a` |
| `BillowRust` | packet-tunnel extension (Rust kernel via libapp.a, T7) | `app.billow.client.rust` | `network-extension/Shared`, `network-extension/RustExtension` + `Externals/arm64/<platform>/rust/libapp.a` |
| `BillowWidget` | widget and Control Center extension | `app.billow.client.widget` | `widget-extension`, `network-extension/Shared/BillowSurfaces.swift`, `localization/widget` |

Both packet tunnels are embedded and signed with the host and carry
`com.apple.developer.networking.networkextension = packet-tunnel-provider`
plus the App Group `group.app.billow.client` (same for the host). Neither
extension links `libapp.a` or runs Tauri's "Build Rust Code" script.

## Build

```sh
node tool/ios/build-mihomo-ios.mjs --platform device      # libmihomo_ios.a (Externals/, git-ignored)
node tool/ios/build-mihomo-ios.mjs --platform simulator
node tool/ios/build-rust-kernel.mjs --platform device     # libapp.a = billow-kernel --features ios-vpn (offline)
node tool/ios/build-rust-kernel.mjs --platform simulator
tool/ios/build.sh --platform device                 # archives + xcodegen + both extensions (CODE_SIGNING_ALLOWED=NO)
tool/ios/build.sh --platform simulator
tool/ios/verify-mihomo-archive.sh simulator        # link + run a probe against the Mihomo archive
tool/ios/verify-rust-kernel.sh                     # link + run the Rust kernel smoke in the booted simulator
npm run ios:rust-kernel && npm run ios:verify-rust # the same two steps via package.json
```

`tool/ios/build-rust-kernel.mjs` builds the `billow-kernel` staticlib with
`--features ios-vpn`, copies it to
`src-tauri/gen/apple/Externals/arm64/<platform>/rust/libapp.a` and fails if
the archive does not export `billow_ios_vpn_start/_drain`. It uses the
workspace `Cargo.lock` (no downloads) and asks `cargo metadata` for the target
directory, so a shared `CARGO_TARGET_DIR` works.

`tool/ios/build-mihomo-ios.mjs` verifies the pinned tarball
(`tool/ios/mihomo-ios.json`: MetaCubeX/mihomo v1.19.34,
commit `0455d0d28c4526937380505153e65a843d8612e8`, sha256
`db0cc414…c0cfe`, tags `with_gvisor,cmfa`), copies
`src-tauri/gen/apple/mihomo-ios/` (Go bridge + `go.mod`/`go.sum`) into a
temp module, runs `go vet`, then `GOOS=ios GOARCH=arm64 CGO_ENABLED=1
go build -buildmode=c-archive`. The cgo header is installed as the Swift
module `Externals/arm64/<platform>/include/billow_mihomo_bridge/`.

Host (`billow_iOS`) signing-free compile is not possible with plain
xcodebuild: the target's pre-build script runs `tauri ios xcode-script`,
which only works inside `npx tauri ios build` / `tauri ios dev`. Use
`npx tauri ios build --debug --ci` on a machine with a Team.

The Rust host target can still be checked without signing:

```sh
cargo check --manifest-path src-tauri/Cargo.toml --target aarch64-apple-ios
```

T7-A2 fixed the two pre-existing host blockers this exposed: `rquickjs` 0.14
ships no iOS bindings (the iOS target now enables its `bindgen` feature, like
Android), and `current_desktop_os()` had no `ios` branch. The host also gets
`BILLOW_ENGINE_MIHOMO` in `project.yml` because `Shared/ProviderSupport.swift`
requires exactly one engine identity, and the App Intents are marked
`@available(iOS 16.0, *)` while the deployment target stays 15.0.

## Widgets, Control Center and Shortcuts

`BillowWidget` installs from iOS 15 and holds the App Group entitlement only.

| System | What is available |
| --- | --- |
| iOS 15 | small and medium Home Screen widgets; a tap opens Billow |
| iOS 16 | also circular and rectangular Lock Screen widgets, and Shortcuts |
| iOS 17 | connect and disconnect on the Home Screen widgets |
| iOS 18 | also the toggle for Control Center, Lock Screen and Action button |

- The extension reads and switches the VPN configurations the app saved. It never
  creates one: before the first connection it asks to open Billow. A disconnect
  pauses On-Demand, and a later connect turns it back on if the user has it on.
- The Control Center toggle does not open Billow when it cannot connect. We found
  no reliable public way to open the app only in that case. The toggle returns to
  off and names the reason and the next step.
- A start from a widget or the toggle gives up 20 seconds after the tap, because
  the system ends an intent after about 30. Billow itself waits longer.
- When such a start fails, the extension writes `widget-failure/<edition>.json` in
  the App Group: the kind of failure and the time, never the system's error text. The
  next start of the tunnel from anywhere removes it. `widget/` belongs to the app
  and `status/` to the tunnels; the extension only reads them.
- The app writes `widget/<edition>.json` in the App Group: profile name, exit node,
  mode, today's traffic with its date, allowance and time. It contains no links or
  passwords. Choices are written at once, growing traffic every five minutes.
- The app and both packet tunnels ask for a redraw when the connection changes.
  The system decides when it happens.
- `billow://open/<page>` opens `home`, `proxies`, `profiles`, `rules`, `activity`,
  `diagnostics` or `settings`. Any other page, query or fragment is refused.
- Texts are in `localization/app` (App Intents, Siri phrases, permissions) and
  `localization/widget`. The keys are the English literals in the Swift code.
  Never rename an App Intent type, parameter, enum value or entity id: saved
  shortcuts refer to them.

CI type-checks every target and builds the widget of both editions. Behaviour on
a device has to be checked by hand with [verify-device.md](verify-device.md) and
the list below.

### Device checklist

Use a signed build. Repeat for the Mihomo and the Billow Rust edition.

iOS 17:

1. Before adding a profile, add the small and medium widgets. Both say that there
   is no profile, and a tap opens the profile page.
2. Add a profile without connecting. The widget says "Connect in Billow", and a tap
   opens Billow without a permission dialog.
3. Connect once in Billow, then disconnect and connect with the widget button. The
   widget, Billow and Settings › VPN agree each time. If the VPN is connected but the
   widget still says "Connect in Billow" and that the VPN configuration is
   unavailable, the extension cannot see the configuration. It may then need the
   `networkextension` entitlement, which it does not declare today. Record the iOS
   version and how the app was signed.
4. Turn on trusted Wi-Fi in Billow. Disconnect with the widget: the VPN stays off.
   Connect with the widget: Connect On Demand is on again in Settings.
5. Switch node, mode and profile. The widget follows. In direct mode it shows
   "Direct".
6. Compare today's usage and the remaining allowance with Billow. After midnight
   yesterday's usage is gone. With traffic history off the row is absent.
7. Break the profile and connect with the widget. It shows a failure, and a tap
   opens the diagnostics page. Repeat with a start that takes over 20 seconds (it
   says that the connection timed out) and with a tunnel process that is killed while
   connecting (it says that the connection failed).
8. After each failure connect once in Billow, once with Shortcuts and once in
   Settings, then disconnect. The widget says "Not Connected" without the old reason.
9. Tap Connect in the widget and stop the VPN in Settings before it is connected. The
   widget says "Not Connected", not a failure.
10. Disconnect and delete the profile in use. The widget says that there is no
    profile and has no Connect button. The Control Center toggle does not connect.
11. Turn the VPN on and off in Settings. The widgets follow.
12. Add both Lock Screen widgets. A tap opens Billow.
13. Check light and dark mode, and Chinese and English as the system language.
14. Measure the packet tunnel's memory again; it now loads WidgetKit.

iOS 18 and later:

1. Add the Billow toggle to Control Center, the Lock Screen and the Action button.
   Each one connects and disconnects.
2. Change the connection in Billow, a widget and Settings, then open Control
   Center again. The toggle is right each time.
3. Tap the toggle without a profile, without a VPN configuration and with a
   broken profile. Billow does not open. In every size the toggle goes back to off
   and never stays at "Connected". Medium and large sizes show the reason and
   "Open Billow" in the label. The small size, which has only an icon, shows them
   as the status text of Control Center. Repeat on the Lock Screen and with the
   Action button, and note where no text appears.

Shortcuts:

1. Create shortcuts with all seven actions in the previous release and update.
   They still run with the same profile, group and node.
2. With Chinese as the system language, no Billow action, parameter, result or
   common error is in English.
3. Refuse the VPN permission and run Connect. The result says that Billow needs VPN
   permission. Any other VPN error keeps the system's own text.

Re-signing:

1. Sign all three bundles with their own profiles. Widgets and VPN work.
2. Change the bundle ids while signing. After opening Billow once, the widget
   button still controls the right tunnel.
3. Delete `PlugIns/BillowWidget.appex` before signing. The app installs, and the
   VPN and Shortcuts work.

## GitHub release IPA

Each release includes an ARM64 IPA with a local ad-hoc code signature. Download
the installer for your edition and re-sign the application, its Packet Tunnel
extension and its widget extension before installing on a device. The app and the
tunnel need the `packet-tunnel-provider` Network Extensions entitlement, and all
three need the same App Group as their Apple provisioning profiles. The widget
(`PlugIns/BillowWidget.appex`) needs a profile of its own. It can be deleted
before signing, which removes the widgets and the Control Center toggle only. GitHub Actions applies the local
signature and verifies the bundle IDs, versions and embedded extension.

| Edition | Host bundle ID | Packet Tunnel bundle ID | Widget bundle ID | App Group |
| --- | --- | --- | --- | --- |
| Mihomo | `app.billow.client` | `app.billow.client.mihomo` | `app.billow.client.widget` | `group.app.billow.client` |
| Rust | `app.billow.client.rust` | `app.billow.client.rust.rust` | `app.billow.client.rust.widget` | `group.app.billow.client` |

## macOS Rust Packet Tunnel

On an Apple Silicon build machine with Xcode, XcodeGen, Python 3, Node and the
`aarch64-apple-darwin` Rust target, build both macOS 12+ components from the
repository root. Set the extension build number to the host's build number.

```sh
BILLOW_BUILD_NUMBER=2 npm run macos:packet-tunnel
```

The build uses the Rust edition version from `tauri.rust.mobile.conf.json`.
`BILLOW_APP_VERSION` and `BILLOW_APP_GROUP` can override the marketing version
and the default group `group.app.billow.client`. The host's `BillowAppGroup`
Info.plist key and the App Group entitlement on both bundles must match.

The command prints the two verified products under
`src-tauri/target/mac-packet-tunnel/products/`. Embed `BillowRust.appex` in
`Contents/PlugIns/` and `libBillowVPN.dylib` in `Contents/Frameworks/` of
the `app.billow.client.rust` host before signing. The build checks Mach-O
architecture and deployment target, extension metadata, linked kernel symbols
and a request through the host bridge C ABI.

## Engineers' notes (verified on macOS 27.2, Xcode 27.2, Go 1.26.2)

- `GOOS=ios` exists from Go 1.26. `-buildmode=c-archive` requires a `main`
  package; `main()` never runs. Exports are `GoMihomoStart/Version/Reload/
  NetworkChanged/Shutdown/ReadPacket/WritePackets/LoopbackStart/Stop`.
- Go must be *called by* Swift, never the reverse through Go-owned symbols:
  a `//export`ed Go function lives in a host-linked object inside the
  archive, so code the Go linker placed cannot callback into it. The write
  path therefore passes Swift `@convention(c)` function pointers to
  `GoMihomoStart`, and Go calls them through a C helper in its preamble.
  Verified on the iOS simulator (Swift closure -> Go -> C call).
- The darwin Go runtime references `res_9_ninit/nclose/nsearch`; iOS ships no
  libresolv. `tool/ios/mihomo-resolv-stub.c` (compiled into the extension;
  never exercised because mihomo resolves through its own resolver) satisfies
  the linker.
- Archive size is ~165 MB (c-archive carries host-linked Go runtime objects
  for every dependency, no dead-code stripping). Thinned size in the `.appex`
  must be measured on device (T7, memory budget R3).
- `packetFlow.readPackets/writePackets` in the iOS 27 SDK use `[Data]`;
  Swift owns one outstanding read (PacketPump) and writePackets is called
  synchronously from Go.
- BillowRust's base configuration `build/rust-kernel/linked.xcconfig` is a
  committed seed that the "Resolve Rust kernel" phase rewrites on every build
  (xcodegen requires the file to exist before any phase runs).
- Entitlements are static in the three `*.entitlements` files. Ad-hoc signing
  (`CODE_SIGN_IDENTITY=-`) refuses them for device builds ("entitlements that
  require signing with a development certificate"), which is the expected
  behaviour without a Team.

## Data path (Mihomo extension)

`packetFlow.readPackets` -> `PacketPump` -> `GoMihomoReadPacket` (one IP
packet) -> sing-tun gVisor stack (routes from config.yaml, DNS `:53` hijack
to the configured `dns`) -> mihomo `tunnel.HandleTCPConn/HandleUDPPacket` ->
egress `WritePackets` -> `writePackets`. Source mapping to the pinned tree is
in the header of `src-tauri/gen/apple/mihomo-ios/bridge.go`.

## Host API (T7, wired)

`network-extension/Host/BillowMobileBridge.swift` exports one C ABI,
`billow_mobile_request(json)` / `billow_mobile_free(ptr)`, implemented on top
of `BillowVPNManager`, `ResourcesInstaller` and `BillowMobileEntry`.
`src-tauri/src/ios_vpn.rs` wraps it as Tauri commands; `src/lib/backend.ts`
and the settings kernel tab call them. On desktop and Android the same
commands exist and answer code 11 (`notIos`) instead of failing to build.

| Command | Host call |
| --- | --- |
| `ios_vpn_engines` -> `[{engine, installed, connected, version, engineVersion, lastError}]` | `BillowMobileEntry.engineStates()` |
| `ios_vpn_active_version` -> `String?` | `BillowMobileEntry.activeVersion()` |
| `ios_vpn_selected` / `ios_vpn_select(engine)` | App Group `engine.json` via `BillowVPNManager.selected/setSelected` |
| `ios_vpn_prepare(version, stagedDir, engine?)` | `ResourcesInstaller.prepare(version:engines:stagedDir:)`; the engine list defaults to both |
| `ios_vpn_prepare_active(version?, engine?)` | host-only: stage the active profile (effective YAML + referenced rule sets + geo) and then call `ios_vpn_prepare`; version defaults to a content hash |
| `ios_vpn_connect(engine, version)` | `connect(engine:requestedVersion:)` then `waitForState(.connected)`; a timeout/refusal carries `describeLastError` |
| `ios_vpn_disconnect()` | `disconnect()` |
| `ios_vpn_reload(engine)` | `reload(engine:)` (sendProviderMessage `reload`) |
| `ios_vpn_status(engine)` | `status(of:)` |
| `ios_vpn_prune(keeping)` | `ResourcesInstaller.prune(keeping:)` |

Error codes (`BillowVPNError.domain`, `code`): 0 providerFailed,
1 resourceInvalid, 2 engineStartFailed, 3 configurationMissing,
4 engineNotAvailable, 5 networkUnavailable, 6 engineStopped,
7 loopbackFailed, 8 unsupportedCommand, 9 tunnelSetupFailed,
10 hostNotReady. The Rust bridge adds 11 `notIos` and 12 `badResponse`.
Status is also written to the App Group `status/<engine>.json` so the host
can explain a start failure without a session.

Both engines validate the same `versions/<version>`: `prepareVersion` merges
the directory and the `manifest.engines` list instead of removing the version,
and `tool/ios/verify-app-group.sh` runs the dual-engine manifest smoke on the
host without signing.

## Rust extension wiring (T7)

BillowRust is startable in both states. Swift owns `startTunnel`, settings and
`readPackets`; the Rust data plane is reached only through C shims, never
through `@_silgen_name` (the linker rejects undefined Swift-referenced C
symbols in an extension):

```
BillowRustEngine.swift
  └─ RustKernelBridge.c            (compile-time switch BILLOW_RUST_KERNEL_LINKED)
       ├─ unlinked: kernel_image_present()=0, start() returns -2
       │            -> BillowVPNError.engineNotAvailable (code 4)
       └─ linked:   calls the C ABI of libapp.a
```

1. `tool/ios/build.sh` (or the BillowRust "Resolve Rust kernel" phase via
   `network-extension/RustExtension/resolve-mihomo.sh`) looks for
   `src-tauri/gen/apple/Externals/arm64/rust/libapp.a` (override:
   `BILLOW_RUST_KERNEL_ARCHIVE`). To exercise the linked branch before the
   real kernel exists:
   `BILLOW_RUST_KERNEL_ARCHIVE=/path/libapp.a tool/ios/build.sh --platform device`
   prints `BillowRust: linking Rust kernel <path>` and writes
   `OTHER_LDFLAGS = $(inherited) -force_load "<path>"` into
   `build/rust-kernel/linked.xcconfig`. When the archive contains
   `billow_ios_vpn_start` it is linked with `-force_load` and
   `BILLOW_RUST_KERNEL_LINKED=1` is defined for C and Swift. No archive: the
   extension builds and starts, then fails with code 4 and writes that status
   to the App Group (`status/rust.json`), so the host engine selector can show
   and test both engines.
2. The kernel implements the C ABI in
   `network-extension/RustExtension/include/billow_ios_vpn.h`
   (`native-kernel/crates/billow-kernel/src/ios_vpn.rs`, `--features ios-vpn`):
   `billow_ios_vpn_start(port, ctx, home, &err)`,
   `billow_ios_vpn_drain(packets, maxCount, &count)`,
   `billow_ios_vpn_write(packet, length)`, `billow_ios_vpn_stop()`,
   `billow_ios_vpn_version(buf, size)`, `billow_ios_vpn_selected()`,
   `billow_ios_vpn_set_home(home)`, `billow_ios_vpn_reload(&err)`,
   `billow_ios_vpn_stats(buf, size)`, `billow_ios_vpn_free_error(err)`.
   `billow_ios_vpn_selected()` returns 1 when the app state selects the Rust
   kernel, 0 for Mihomo and -1 before any state exists (BillowRust reports
   code 10 `hostNotReady` then). The state is the App Group file
   `<AppGroup>/engine.json` (`{"selected":"rust"}`), written by
   `BillowVPNManager.setSelected`; `billow_ios_vpn_set_home` records the
   directory because `selected` has no path argument.
3. `home` is `<AppGroup>/versions/<active>/` with the validated `config.yaml`
   and assets; Rust parses it there and keeps all state under that directory.
4. Data path: `packetFlow.readPackets` -> `BillowRustEngine.rustIngest` ->
   `billow_rust_kernel_write` (the documented `billow_ios_vpn_write`, one
   record = `[4-byte big-endian length][IP packet]`). Egress goes through the
   `port->write` callback into `packetFlow.writePackets`; `drain` exists for
   polling hosts and tests (its buffer must hold `maxCount * (4 + 65535)`).
   Inside `libapp.a` the userspace IP stack terminates the device's TCP
   (`tunnel/tcp_server.rs`) and UDP (`tunnel/udp.rs`), routes every flow
   through the engine (rules, groups, `dialer-proxy`, DIRECT, DNS `:53`
   hijack) and emits reply packets. IPv4 fragments, IPv6 extension headers,
   ICMP and unhandled protocols are refused and counted by name.
5. Error/status parity: a Rust start failure is mapped by
   `BillowRustEngine` to `BillowVPNError.domain` code 2 with the Rust message
   (code 4 unlinked, code 10 `hostNotReady`); the status reply now also carries
   a `stats` object (`billow_ios_vpn_stats`: counters, high-water marks,
   `peakRssBytes`) and `reload` re-reads `config.yaml` (see
   `docs/testing/2026-11-23-ios-rust-extension-memory.md` for the R3/R4
   sampling entry).
6. `tool/ios/verify-host-sources.sh` (`npm run ios:verify-host`) type-checks
   every iOS Swift target with its real source set and condition: the host
   (`BILLOW_ENGINE_HOST`, all `Shared` + `Host` files), `BillowMihomo` and
   `BillowRust`, then runs `tool/ios/status-codec-smoke.swift` on the macOS host
   to prove `ProviderStatus` decodes/re-encodes the Rust `stats` object. Do not
   exclude `Shared/PacketPump.swift` from the host check;
   it is extension-only and the condition is what keeps the host free of
   `GoMihomoReadPacket`.
7. `tool/ios/verify-rust-kernel.sh` compiles
   `tool/ios/rust-kernel-smoke.c` against the simulator archive and runs it in
   the booted simulator: version, stats, the missing-config error, start with a
   real `config.yaml`, one UDP datagram through DIRECT to a host echo server
   and back through `port->write`, reload, stop and restart. It is a code/ABI
   smoke, not a device memory measurement.
8. Configuration staging is implemented on both sides (T7-A2). The host
   `ios_vpn_prepare_active` writes the active profile's effective YAML plus
   referenced rule sets and the four geo assets into a staging directory,
   rewriting paths to basenames, then `ios_vpn_prepare` copies it into
   `versions/<version>`. Inside the extension `stage_config` reads the shared
   `config.yaml` and writes `config.rust.yaml` in the same `home`:
   - `mixed-port` (and any other listener key) is preserved because the engine
     binds its mixed listener;
   - `tun.enable: true` is removed with a stable warning, because the iOS
     Packet Tunnel already owns the device route (Mihomo keeps the original
     block in `config.yaml`);
   - `sniffer.enable: true` is removed with a warning: this kernel does not
     implement sniffing, so domain rules use the destination IP/DNS result
     instead of a sniffed SNI/Host (without removal `config.rs` would reject
     the file by name and the extension would refuse to start);
   - `rule-providers.*.path` / `proxy-providers.*.path` files outside the
     version directory are copied next to the config and rewritten to their
     basenames.
   `reload` re-reads the shared `config.yaml`, restages `config.rust.yaml` and
   then reloads the engine. Extra `billow_rust_kernel_drain` derives its record
   count from the caller's byte capacity. After a successful prepare the
   settings store calls `ios_vpn_prune` with the new version plus any version a
   connected extension still reports, so superseded `versions/<hash>`
   directories do not accumulate (a running extension keeps its validated
   files).

For the reverse path (Rust packets into mihomo for fair switching), the
Mihomo archive exports `GoMihomoLoopbackStart("127.0.0.1:<port>", fraction)`:
the Rust data plane forwards selected TCP/UDP to it, and those flows go
through mihomo's rules/DNS. T3 did not verify this path (needs T7).
