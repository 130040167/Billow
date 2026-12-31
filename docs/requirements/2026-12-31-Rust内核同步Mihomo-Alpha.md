# Billow Rust 内核同步 Mihomo Alpha

2026-12-31

## 摘要

让使用 Billow Rust 的用户可直接使用 Mihomo Alpha 的 Tsubasa 节点（R1），补齐 Naive 兼容性（R2），针对近期内核变化持续回归至北京时间 19:30（R3）。

## 完整需求

### R1 Tsubasa v2 Streams

按 Alpha 的配置和实际报文接入 Rust 内核，优先验证 TCP 代理和 UDP 转发。用本地上游对端验证连接、数据传输与断开。无效或未实现的参数应明确报错，不能静默直连。

### R2 Naive

核查已有出站和 UDP-over-TCP 兼容性，修复与上游的差异，补齐入站能力。通过本地回环测试验证认证、填充协商和数据转发。

### R3 近期新增功能与持续打磨

对照近期稳定版及 Alpha 变动，按实际差距改进内核。持续执行互通、异常路径、并发与回归检查到 2026-12-31 19:30（Asia/Shanghai），记录已验证范围、未覆盖选项和平台限制。

### R4 整体 Rust 内核质量

用户补充，性能、稳定性、内存和功耗的评估及改进范围为整个 Rust 内核。以拉取后的版本为对照，覆盖日常路由转发、空闲与活跃连接、DNS、重载和资源回收。区分实测能耗与 CPU、唤醒次数等替代指标。继续遵守 19:30 的截止时间。

### R5 Windows 共享配置

用户报告 Windows 启动提示 `[unsupported] unsupported configuration: redir-port requires a Linux host`。修复同一份配置在非 Linux 桌面系统启动与重载时因透明代理端口而中断的问题，保留 Linux 功能和有效性校验。

### R6 GitHub 发布版 macOS 更新后的端口占用

用户提供截图，更新后提示 127.0.0.1:7890 已被占用，需要自行关闭 Billow 网络进程。限定 GitHub 发布的 macOS 版，排除 TestFlight。主程序退出后应释放其独立 Rust 内核，重新启动能沿用原端口，不能误关其他程序或系统网络扩展。

### R7 真实配置与 Shadowsocks 性能

用用户提供的本地配置检查加载、协议与路由。针对 Shadowsocks AES-128-GCM 和 HTTP 混淆优化连接、传输、内存和能耗。原配置只供本地验证，用回环对端和临时凭据开展负载测试，仓库中只保留可独立复现的合成数据和汇总结果。

## 来源

- 用户指定 Billow Rust 内核、Naive 和 Tsubasa、截止时间及 [Mihomo Alpha](https://github.com/MetaCubeX/mihomo/tree/Alpha)（R1–R3）。
- 用户补充整个内核的资源与稳定性范围，并提供 Windows 启动错误（R4、R5）。
- 用户补充 macOS GitHub 版更新后出现持续占用端口的截图和发行渠道（R6）。
- 用户提供本地 YAML 配置并要求改善支持和协议资源开销（R7）。
