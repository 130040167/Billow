# Billow Rust 整核稳定性和平台复验

2026-12-31。基线为 `47d3d8c6`，对应拉取后的 main。协议对端固定到 [Mihomo Alpha 4629332](https://github.com/MetaCubeX/mihomo/tree/4629332adae24aa39b5d6668364e76c4978a1da7)。本文补充[第一阶段的整核测量](2026-12-31-rust-kernel-alpha.md)和 [Shadowsocks 测量](2026-12-31-shadowsocks-obfs.md)。只使用回环网络，没有在用户的应用、系统代理或网络扩展上进行替换。

## 共享配置

### Windows

在 macOS 上为 `x86_64-pc-windows-gnu` 编译桌面 Rust 内核与测试程序。在没有外部网卡或主机共享目录的 QEMU x86_64 客体内，通过 Alpine Linux 3.22.8 和 Wine 10.7 运行这些 Windows 程序。测试只启用客体回环。Wine 可验证 Windows 构建的配置分支和套接字行为，未验证原生 Windows 的服务、UAC 或 Wintun。

- 基线的 Windows CLI 检查包含 `mixed-port` 和非零 `redir-port` 的最小配置，退出码 1。检查含两个透明代理端口、90 个合成节点、21 个组、4,296 条规则、DNS 和嗅探的配置，结果相同，均报 `redir-port requires a Linux host`。
- 候选的 Windows CLI 对上述两份配置执行 `--check --strict` 均返回 0。改成 `redir-port: 65536`，返回 1 并指出合法范围。
- `billow_launcher_keys_are_inert_or_named` 覆盖两个键的告警和非法值。`shared_linux_ports_stay_disabled_on_start_reload_and_patch` 先占住对应端口，再启动、PUT 重载、PATCH 和 GET，检查混合端口可连接、两个透明代理端口读回 0。两个 Windows 测试均通过。
- 非 Linux 平台忽略的是通过校验的顶层端口。显式声明 Linux 专用监听仍会报错。没有在 Windows 上实现 Linux 透明代理。

```yaml
mixed-port: 30086
redir-port: 30087
```

```sh
cargo build --locked --manifest-path native-kernel/Cargo.toml \
  -p billow-kernel-cli --target x86_64-pc-windows-gnu --features desktop-tun
cargo test --no-run --locked --manifest-path native-kernel/Cargo.toml \
  -p billow-kernel --target x86_64-pc-windows-gnu --features desktop-tun \
  --test config --test controller
```

### Linux

在无网卡、无主机共享磁盘的 arm64 Linux 客体中启用回环。系统使用 Alpine Linux 3.22.8、Linux 6.12.115-virt。测试进程在客体内可绑定透明代理端口。桌面 CLI 启动后检查 `redir-port` 和 `tproxy-port` 实际 TCP 监听、后者的 UDP 监听和控制器读回值。PATCH 返回 204，改用新端口并释放旧端口。SIGINT 停机后再次检查所有监听均已释放。没有改变主机路由、防火墙或 TUN。

Linux 的配置测试 71 项、控制器 47 项和库测试 645 项通过，另有 1 项库测试忽略。Mihomo 外部对端 150 项通过，过滤了需要 Go 源码工具链的 WebRTC 入站用例，该项在 macOS 单独验证。Windows 的配置套件在 Wine 下也通过了 71 项。Windows 候选还启动了含 90 个合成节点的配置，混合端口 30081、控制器 30082、DNS 30085 可见，控制器读回两个透明代理端口均为 0，30083 和 30084 未监听。

### Linux TUN

只在上述 Linux 客体内载入系统的 `tun.ko`。关闭自动路由和接口检测，将 `192.0.2.0/24` 和 `2001:db8:4::/64` 指到客体内的 `billow0`。出站按 MATCH 走客体回环上的 SOCKS5 测试程序，DNS 劫持到本地 hosts，应答与外部网络无关。

- 先各建一条 IPv4 和 IPv6 TCP 连接。每轮分别新建 TCP 连接逐字节检查回显、发送 1,212 字节 UDP 回显并查询一次 DNS。用控制器 PUT 热重载，要求返回 204，随后两条既有流各传输并校验 64 KiB。
- 先以 mixed 和 MTU 1400 连续重载 120 次，再在独立客体中各做 192 次。四组分别配置 system 与 1280、mixed 与 1400、gvisor 与 1500、mips 与 9000。四个配置名称都由 Rust 内置用户态 IP 栈处理，未加载其他实现。
- 合计 888 次重载，回环对端收到 1,786 条 TCP 连接和 1,776 个 UDP 负载。1,776 次 DNS 查询命中指定地址。五组都通过停止后的设备、监听端口释放检查。四组 192 次测试里，结束两秒后进程各保留 26 个文件描述符，RSS 为 33,780 到 33,848 KiB。没有在宿主机或移动设备上操作 TUN。

### GitHub 版 macOS

在临时应用包中运行独立 Rust CLI，模拟旧宿主退出、可执行文件被替换、原 PID 文件缺失。核验归属不符时旧进程继续服务，使用正确的启动路径、用户、进程组、父进程与参数后可以回收并重新使用端口。关闭新宿主的管道，CLI 正常退出，再启停后 TCP 和 UDP 均可重新绑定。使用临时端口。没有安装或替换用户的应用，未测试签名更新包、提权 TUN 或 TestFlight 网络扩展。

### 交叉构建

Windows x64 及 Linux arm64 的程序在上述隔离环境内运行。另检查了 x86_64 Linux musl 和 iOS arm64 编译。通过 Android NDK 28.2.13676358 的 API 24 工具链为 Android arm64 链接 CLI 及库、android_tunnel、config 和 controller 测试程序。没有在 Android 或 iOS 设备运行，也没有测量移动设备电量。

## VMess 的 Mekya 和 mKCP 传输

### 行为

- 省略或提供非正的 `polling-interval-initial` 时使用 200 ms。收到很快返回的空应答时两路均退避。若一次接收已等待至少 20 ms，保留一路立即续接，减少无缓冲对端在接收间隙丢包的机会。正值指定常规接收的最小起始间隔。上传和额外的 HTTP/2 请求仍可并行。
- 数据或带包号的 ACK 会启动 400 ms 的快速接收期。单纯保活不会触发。异步 mKCP 的数据、重传、确认、窗口和关闭队列都空闲时，跳过常规 TTI，定时器改等下一次保活或超时。应用写入和网络接收仍能即时唤醒任务。保活和空闲关闭分别为 3 s 和 30 s。
- mKCP 发送在同一缓冲写入头部、段和认证信息，减少中间复制。回归覆盖不同头部、两种封装、篡改、确认与重传、时间戳回绕、收发窗口和关闭流程。

### 方法

[测量脚本](../../tool/kernel-performance/mekya_process.py)每轮更换临时目录、端口、身份和凭据，交替先后顺序。对端使用 Alpha 4629332。Mekya 通过本机 HTTP/2 明文中继统计请求头中直接结束流的空请求和其他上传请求，对端 `max-write-duration-ms` 为 20。直连 mKCP 使用 UDP、随机 seed 和 SRTP 头，等到对端真实绑定 UDP 端口后开始测试。每个内核都检查出口链，并比对主动推送和回显的完整字节。

对照版本已包含通用内核和早期 Shadowsocks 改动。使用桌面发布参数，SHA-256 前缀为 `6ccb47d72ca6e687`。候选为 `dc1d15928467e9e2`，包含轮询、定时器、发包和 Shadowsocks 预读改动。此处的 VMess 测试不经过 Shadowsocks。后续 Tsubasa 改动单独验证。所有表格取轮次中位数。推送 P95 先按每轮求值，样本为 10 或 4 次时等于该轮最大值。归因能耗使用 Darwin `ri_energy_nj` 的进程增量，未测整机功耗。

```sh
python3 -B tool/kernel-performance/mekya_process.py "$BEFORE_MEKYA" "$CANDIDATE" \
  --peer "$MIHOMO_ALPHA" --seconds 9 --rounds 6 --push-trials 20
python3 -B tool/kernel-performance/mekya_process.py "$BEFORE_MEKYA" "$CANDIDATE" \
  --peer "$MIHOMO_ALPHA" --seconds 10 --rounds 6 --packet-buffer 1024 --push-trials 10
python3 -B tool/kernel-performance/mekya_process.py "$BEFORE_MEKYA" "$CANDIDATE" \
  --peer "$MIHOMO_ALPHA" --seconds 12 --rounds 8 --mkcp --push-trials 4 --echo-kib 4096
for interval in 0 -10 200
do
  python3 -B tool/kernel-performance/mekya_process.py "$CANDIDATE" \
    --peer "$MIHOMO_ALPHA" --seconds 5 --rounds 2 --packet-buffer 1024 \
    --push-trials 5 --interval "$interval"
done
```

### Mekya，两种对端缓冲设置

| 指标 | 无缓存对照 | 无缓存候选 | 缓存 1024 对照 | 缓存 1024 候选 |
| --- | ---: | ---: | ---: | ---: |
| 初次空闲，s | 9 | 9 | 10 | 10 |
| 空请求，次 | 884.5 | 455.5 | 969 | 510 |
| 上传，次 | 6 | 6 | 6 | 6 |
| 空闲 CPU 时间，ms | 76.753 | 37.480 | 91.568 | 41.613 |
| 空闲中断唤醒，次 | 394 | 115.5 | 424 | 132 |
| 空闲归因能耗，mJ | 34.126 | 20.785 | 45.876 | 29.821 |
| 512 KiB 回显，s | 11.225 | 10.233 | 0.317 | 0.296 |
| 回显 CPU 时间，ms | 190.540 | 187.328 | 26.554 | 19.331 |
| 回显归因能耗，mJ | 102.021 | 96.937 | 17.365 | 29.046 |
| 推送 P50，ms | 1.166 | 0.877 | 0.692 | 0.456 |
| 推送 P95，ms | 264.117 | 284.909 | 2.157 | 2.774 |

两组空闲开销下降，主动推送的尾延迟增加。无缓存对端在没有请求挂起时可能丢包，需等待 KCP 重传。缓存 1024 的回显快得多，该组候选的传输归因能耗上升。按上述参数将初始值依次设为 0、-10 和 200，五秒内候选空请求中位数分别为 248.5、252.5 和 49.5 次，主动推送 P50 为 1.525、0.621 和 46.369 ms。显式指定较大的接收间隔对延迟敏感业务有代价。

### 直连 mKCP

| 指标 | 对照 | 候选 |
| --- | ---: | ---: |
| 传输后 12 s 空闲 CPU 时间，ms | 8.825 | 1.075 |
| 同期中断唤醒，次 | 423 | 17 |
| 同期归因能耗，mJ | 4.602 | 0.651 |
| 4 MiB 回显，ms | 333 | 200 |
| 回显 CPU 时间，ms | 217.847 | 178.623 |
| 回显归因能耗，mJ | 331.159 | 385.423 |
| 推送 P95，ms | 0.958 | 1.133 |

增加发包优化前的候选 `d21872d100c087a5` 在八轮 512 KiB 直连对照中，传输后 12 s 的唤醒从 419.5 次降至 17.5 次，回显耗时从 36 ms 增至 46 ms。再以该候选为对照，做十二轮 4 MiB 传输并将空闲缩至 2 s，加入发包优化后的回显时间从 199 ms 变为 195 ms，CPU 从 164.452 ms 变为 172.351 ms，归因能耗从 441.024 mJ 变为 383.672 mJ。不同负载的活跃性能方向不一致，无法保证所有传输都更快或更省电。

## 整核回环测量

使用[整核脚本](../../tool/kernel-performance/kernel_process.py)在同一台 Mac 上交替运行两份桌面发布构建。基线 SHA-256 前缀为 `fec0487d7e4f9cea`，候选为 `4b4e3226c5058db6`。候选已包含通用内核和 Shadowsocks 预读优化，尚未包含 mKCP 发包与后续 Tsubasa 变更。此处经 DIRECT 转发，不经过这两条协议路径。

```sh
python3 -B tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" --seconds 60 --rounds 8
```

每轮载入 2,000 条规则，维持 256 条连接 60 秒，然后逐字节验证恢复传输、288 个短连接、64 MiB 批量回显、1,024 个 1,200 字节 UDP 负载、500 次 DNS 查询和 10 次热重载。两份程序各八轮均完成。以下为中位数，内存取进程物理占用，能耗为进程归因估计。测量时机器另有编译、测试和长期负载，不宜将小幅变化归因到某个代码改动。

| 指标 | 基线 | 候选 |
| --- | ---: | ---: |
| 空闲 CPU 时间，ms | 396.868 | 19.960 |
| 空闲中断唤醒，次 | 4,524 | 506 |
| 空闲归因能耗，mJ | 236.870 | 14.223 |
| 空闲物理占用，MiB | 11.149 | 10.758 |
| 恢复 P95，ms | 0.975 | 0.781 |
| 短连接 P95，ms | 2.841 | 4.246 |
| 批量回显时间，ms | 99 | 139 |
| 批量回显 CPU 时间，ms | 56.084 | 52.616 |
| 批量回显归因能耗，mJ | 75.472 | 81.561 |
| UDP 总时间，ms | 29 | 41 |
| DNS 总时间，ms | 23 | 33 |
| 重载 CPU 时间，ms | 18.708 | 11.857 |
| 重载指令数，百万 | 306.97 | 124.32 |
| 释放连接后物理占用，MiB | 14.962 | 13.844 |
| 物理占用峰值，MiB | 15.188 | 14.602 |

空闲和热重载的开销下降。短连接尾延迟、批量回显用时和能耗、UDP 和 DNS 总时间在这组测试中上升。此前的多轮测量也显示活跃吞吐会波动，不能据此推断所有业务都加速或手机续航提高。

## 长时间复验

以下记录截至北京时间 19:03。长跑覆盖开发过程中多个构建，不能等同于最终提交独立运行同样时长。

- 14:11 起同一中间版进程每 45 秒进行一次恢复、8 MiB 回显、UDP、短连接、DNS 和五次热重载，规则数为 5,000。完成 388 个周期和 1,940 次重载，每轮都核实 96 条持久连接。前十轮与最近十轮的空闲物理占用中位数分别为 17.39 和 15.02 MiB，记录的最高值 23.61 MiB。
- 在多轮构建中，Tsubasa 空闲流经历 57 批共 7,410 次出站重载，全部完成。每批启动独立测试进程。
- Tsubasa、Naive、Hysteria2 WebRTC 联合对端回归中，238 批有五批失败。包括早期已修正的地址问题及 macOS 回环 UDP 间歇收发失败，最后一次发生在 Naive UoT。扩大协议范围后也观察到 UDP 返回源端口不符。独立使用 IPv4 套接字的诊断对端连续 240 轮通过，Linux 客体原版对端的重复测试也通过。诊断结果提示与双栈回环端口重叠有关，仍未排除其他原因。没有放宽原版对端测试的断言。
