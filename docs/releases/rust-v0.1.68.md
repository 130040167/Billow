### 新功能

- **自研内核安全防泄漏与网络增强（零 WinDivert / 零新增驱动）**：Billow Rust 内核原生支持进程血缘继承与短命进程墓碑追踪、零 MITM ECH ClientHello 保留与可选 QUIC 默认阻断（防浏览器 HTTP/3 绕过）、Windows NRPT 策略同步、853 DoT/DoQ 绕过拦截、严格 DNS Fail-Closed、三层 IPv6 防泄漏阻断及企业 VPN 路由自动排除共存。
- **原生分应用精细路由、副通道与多入口**：支持在 Billow Rust 内核按进程树/命令行/工作目录/应用包进行精细分流、应用内域名/端口副通道（Split Lanes）、`strict` 与 `kill_switch` 强约束模式，以及自定义多入口（SOCKS5/HTTP/Mixed/Transparent）流量归属与原生 WSL 2 代理通道。
- **Windows 纯用户态持久化 WFP 网络锁与一键紧急解锁**：基于原生用户态 WFP（`fwpuclnt.dll`）实现 6 级权重持久化 Kill Switch（默认关闭），覆盖全局与分应用离线/崩溃/重启防泄漏、目标缺失 Fail-Closed 阻断与自动恢复、Windows 防火墙同步、局域网暴露防护及多条件网络场景自动化，并在托盘与设置页提供一键紧急解锁。
- **AI 出口风控守护（Exit Guard）**：支持默认关闭的隐藏探测槽位出口质量巡检、国家/AI 风险/数据中心与 IP 漂移判定、零重启自动切备及 Billow Rust 内核原生按应用/策略组实时熔断（`/billow/circuit-break`）。
- **原生连接诊断、进程树与 `billow-cli` / 双传输 MCP Server**：Billow Rust 内核新增 `/billow/diagnostics/connections` 与 `/billow/process-tree` 端点，连接页支持进程树分组、连接异常归因与一键修复；新增跨平台 `billow-cli`（会话代理 `billow run`、透明命令托管 `billow shim`、快捷控制与 `billow mcp` stdio 桥接）及默认关闭、仅绑 `127.0.0.1`、默认只读与递归脱敏的双传输 MCP Server（支持桌面高危操作二次确认弹窗）；设置页新增支持脱敏与三阶段预览回滚的备份恢复。

### 问题修复

- 修复关闭 DNS 覆写且配置未显式声明 `dns` 块时启用 TUN 丢失 `block_ipv6`、`sync-nrpt` 与 `fail-closed` 标志，以及热重载/`PATCH /configs` 切换 IPv6 时运行中 TUN 数据面原子状态未实时同步的问题。
- 修复 Windows 未开启全局持久化网络锁时 `block_ipv6` 误下发整机持久化 WFP 阻断的问题，严格区分为全局持久、分应用持久与在线动态阻断（断连/退出/重启自动收回）。
- 修复订阅刷新、配置/覆写/自建节点/可视化代理集变更与崩溃恢复后 Windows 持久化网络锁目标目录未及时同步，以及紧急解锁内存态遗漏重置离线内网白名单的问题。

### 优化与调整

- **保存自定义分流规则与规则热更新毫秒级加速**：在 Billow Rust 内核实现纯规则热切换快速路径与未变更 Rule/Proxy Provider 复用，并在桌面宿主保留节点元数据缓存（附带代际校验防离线测速污染）、跳过未变更策略组重复 `PUT`、大规则集重载跳过冗余前置抓取及同步热重载跳过多余监听轮询。
- 优化设置各面板精简融入与平台/内核能力门控，保持无新增顶层一级导航与无头服务端/移动端零死入口。
