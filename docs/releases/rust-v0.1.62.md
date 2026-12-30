### 新功能

- Billow Rust 内核与客户端同步对齐 Mihomo **`v1.19.35`–`v1.19.36`**：
  - 原生实现 **Naive (`naive`)** 出站协议（支持 `https` HTTP/2 & HTTP/1.1、`quic` HTTP/3 与 `http` 传输、NaiveProxy 8 帧随机填充、自定义根证书 `ca`、ECH、附加请求头与 UoT v1/v2 UDP 转发），并支持客户端表单编辑、YAML 补全及 `naive+https://` / `naive+quic://` / `naive+http://` 分享链接导入导出。
  - 原生支持 Tailscale `advertise-tags`、Snell v6 `userkey`（ClientID）、GOST relay WebSocket（`ws` / `ws-opts` 与延迟响应头读取）、XHTTP HTTP/2 单流接收窗口 `max-receive-buffer-per-stream`、DNS `fake-ip-disable-mapping`、Sudoku `padding-rate` 与 RESTful API 代理组测速 `keep-fixed=true`。
- Apple 极简风格视觉与首页 Bento 驾驶舱重做（参考 macOS Tahoe / Sequoia 与 iOS 26 设计语言）：
  - 升级全端 Apple 系统色板（浅色 `#f5f5f7` / `#ffffff` / `#0071e3`，深色 `#0b0b0d` / `#1c1c1e` / `#58a6ff`）、Liquid Glass 导航/工具栏/底栏/弹窗材质，大幅精简冗余边框、角标与套娃卡片，收紧全站字号层级；窄屏底栏回归纯粹 4 栏 iOS 导航。
  - 连接主控与实时速率拆分为两张独立浮动 Bento 卡片，配备胶囊电源按钮、胶囊分段模式选择器、无边框系统代理 / TUN 开关（窄屏自动等宽双列排布）与双通道渐变波形图。
  - 订阅余量、今日用量、出口 IP 与 Tailscale 卡片精简图标底框与角标，补充纤细进度条与今日代理占比条。
  - 桌面端常用代理组升级为 2/3 列 Bento 卡片网格，代理页分组快跳与节点协议信息全面去框精简，一屏直览更清爽。

### 问题修复

- 修正默认 `fake-ip-filter` 中的 `msftncsi` 域名拼写（`dns.msftncsi.com` / `www.msftncsi.com`）。
- 修复 IPv6 Hysteria2 端口跳跃分享链接解析，补充 Legacy SS 填充 Base64 与 Trojan WS `host` 回归覆盖。

### 优化与调整

- 精简桌面端侧边栏底部状态卡片，不再重复显示截断的节点名称，仅保留连接状态、出站模式/接管状态与实时速率。
- 默认 User-Agent 对齐 `clash.meta/v1.19.36`。
