# Billow Rust 内核与 Mihomo Alpha 验证记录

2026-12-31，macOS 27.0，Apple M3，Rust 1.100.1，arm64。对照版本为 `47d3d8c6`。协议对端使用 [Mihomo Alpha 4629332](https://github.com/MetaCubeX/mihomo/tree/4629332adae24aa39b5d6668364e76c4978a1da7)。兼容性清单仍以 v1.19.36 为基准。

## 测量方法

在独立目录用相同的桌面发布参数构建两个版本，分别设置 `BASE` 和 `CANDIDATE`。每轮新启进程，交替运行顺序。使用[进程测试脚本](../../tool/kernel-performance/kernel_process.py)，只监听回环地址，每次传输都核对回显。表中取中位数。空闲采样结束后会唤醒所有持久连接，继续传输，再检查关闭后的活动连接数。

```sh
cargo build --release --locked --config native-kernel/.cargo/desktop-release.toml \
  --manifest-path native-kernel/Cargo.toml -p billow-kernel-cli \
  --features desktop-tun --target aarch64-apple-darwin
python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
  --seconds 60 --rounds 8 > idle.jsonl
python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
  --seconds 6 --rounds 6 --rules 20000 --connections 32 \
  --hold-each-reload --reloads 16 > generations.jsonl
python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
  --seconds 7 --rounds 3 --rules 50000 --connections 64 \
  --mib 8 --reloads 5 --cycles 6 > json-reload.jsonl
for count in 50000 80000 130000
do
  python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
    --seconds 2 --rounds 3 --cycles 8 --rules "$count" --connections 16 \
    --mib 8 --reloads 4 --yaml --skip-short > "yaml-$count.jsonl"
done
```

CPU 时间、中断唤醒、物理占用及系统归因能耗来自 Darwin `proc_pid_rusage` V6。能耗列是内核进程在采样期内的 `ri_energy_nj` 增量，单位换算为 mJ。无线电、系统 VPN、屏幕及真实外网未计入。编译与互通长跑会影响调度，短阶段耗时及能耗波动较大，不能用来推算整机续航。

## 代理进程

以下为 256 条持久 CONNECT 连接、2,000 条域名规则、DIRECT 回环转发的八轮对照。候选为修改空闲唤醒和会话释放后的中间构建，SHA-256 前缀 `1ac41393c90be0e3`。后续独立 CLI 的大块扩容策略和 JSON 解析调整另测。

| 指标 | 原版 | 候选 |
| --- | ---: | ---: |
| 空闲 60 秒 CPU 时间，ms | 430.30 | 29.49 |
| 空闲中断唤醒次数 | 4,620.5 | 625 |
| 空闲归因能耗，mJ | 247.19 | 15.20 |
| 空闲物理占用，MiB | 11.32 | 11.41 |
| 恢复首个回显 P95，ms | 1.11 | 0.64 |
| 64 MiB 双向回显耗时，ms | 136 | 122 |
| 64 MiB 双向回显归因能耗，mJ | 74.01 | 80.39 |
| 288 条短连接 P95，ms | 4.27 | 4.22 |
| 1,024 个 SOCKS5 UDP 包耗时，ms | 37 | 45 |
| 500 次本地 hosts 查询耗时，ms | 37 | 32 |

macOS 挂起读保留丢失唤醒时的兜底轮询，间隔由 1 ms 逐步退避至 4 秒。正常 I/O 就绪会直接唤醒。模拟时钟覆盖丢失唤醒、持续空闲后的数据和半关闭。空闲收益较明显。大流量阶段的能耗和 UDP 耗时在本组样本中上升。

## 规则重载

本组使用整核优化后的独立 CLI，SHA-256 前缀 `e3a3e81fad023316`。物理占用取各轮完整进程的中位数。CPU 时间为单周期中全部重载的合计，再对所有周期取中位数。2 万条规则用六轮，每次重载后多留一条连接。其余场景用三轮，保留最初建立的连接。

| 规则与负载 | 峰值 MiB 原版 → 候选 | 断开后 MiB 原版 → 候选 | 每周期重载 CPU 时间 ms 原版 → 候选 |
| --- | ---: | ---: | ---: |
| 2 万条 JSON，16 次重载 | 147.38 → 39.91 | 94.10 → 39.91 | 228.07 → 108.24 |
| 5 万条 JSON，6 周期各 5 次 | 225.22 → 82.80 | 32.27 → 66.81 | 196.10 → 124.07 |
| 5 万条 YAML，8 周期各 4 次 | 207.27 → 75.30 | 31.19 → 70.14 | 180.29 → 259.96 |
| 8 万条 YAML，8 周期各 4 次 | 455.74 → 101.33 | 439.86 → 90.84 | 321.12 → 241.61 |
| 13 万条 YAML，8 周期各 4 次 | 726.50 → 153.38 | 104.50 → 118.34 | 400.33 → 395.28 |

以上样本中，5 万条 YAML 的重载 CPU 时间上升，5 万条及 13 万条规则的部分样本在全部断开后占用较高。

TCP 选路并建连后，普通转发释放旧规则快照。仍需处理新流的复用入站保留上下文。控制器在阻塞线程解码配置并按阶段释放请求体，分块请求执行同一 32 MiB 上限。有效 JSON 对象直接解析，包含转义代理对的策略组名称可重载。YAML 流式映射仍走原解析器。

macOS 的 `vmmap` 显示大表反复重载后有多个空闲的 `Malloc Large` 区域。仅独立 CLI 对容量 1 至 16 MiB 的两倍扩容调用标准分配器的分配、复制、释放路径。其他扩容、缩容及嵌入式内核保持不变。峰值与最后断开后的物理占用分开列出，后者受分配器保留空闲页影响。不能保证所有规模的收尾占用都下降。

## 互通与稳定性

- 对端覆盖 Tsubasa v2、Naive、Hysteria2 WebRTC 和 Sudoku v2。42 个指定互通测试通过，另有一批 151 个外部对端用例全通过。命令入口为 `native-kernel/crates/billow-kernel/tests/mihomo_peers.rs`，外部对端与辅助程序需单独准备。特殊选项见[内核说明](../../native-kernel/README.md)。
- Alpha 原版 WebRTC 客户端连接其自身入站也出现超时。Rust 出站使用原版 Alpha 对端。Rust 入站使用上游 WebRTC 包先建立连接再启动 QUIC，完整原版客户端路径仍需复验。
- Tsubasa 同进程双端八条连接空闲 60 秒，调优前测三轮，调优后测四轮，中位数分别为 3,835 和 190.5 次中断唤醒，182.19 和 9.37 ms CPU 时间，56.10 和 4.01 mJ 归因能耗。使用独立的 Argon2 工作区后，稳态物理占用从 72.48 降至 8.53 MiB，启动峰值仍约 72 MiB。此处比较两个已支持 Tsubasa 的构建。移动设备启动峰值尚未实测。
- 早期长跑发现备用地址不可达、UDP 间歇超时。备用地址已有修复。Darwin 下观察到原版 Go 对端 IPv6 通配 UDP 临时端口与 IPv4 端口碰撞，另有一次上游环回检测拒绝。测试专用端口避开系统默认临时范围，未放宽断言。强制 IPv4 的临时 Go 对端仅用于诊断，相关轮次不计入原版结果。并发压力实验中临时端口用尽的探索样本已丢弃，单独重跑。
- 截至北京时间 17:25，中间构建同一进程连续完成 258 个周期，每周期 5 次配置重载、8 MiB 回显、短连接、UDP 及 DNS，检查点均回到 96 条活动连接。另一个 Tsubasa 保活测试完成 40 批、共 5,200 次旧流跨重载验证。此处为阶段性记录。

## 平台范围

- 非 Linux 顶层 `redir-port`、`tproxy-port` 校验后告警并保持关闭，控制器读回 0。非法端口仍拒绝。显式声明 Linux 专用监听时仍会报错。Windows x64 GNU 测试程序已交叉编译，Linux x64 musl 桌面 CLI 已通过带 `desktop-tun` 的交叉检查。未在 Windows 或 Linux 实机执行。
- macOS GitHub 版在隔离的应用目录里验证主程序退出、替换旧可执行文件、丢失 PID 记录、错误路径保护和原 TCP/UDP 端口复用。没有执行已安装应用的实际升级或提权 TUN 测试。TestFlight 网络扩展不参与回收。
- iOS arm64 已完成 `ios-vpn` 交叉检查。Android 和 iOS 相关模块执行宿主机特性测试，未验证真机锁屏、切网、内存上限和续航。
