# Billow 内核性能测试

对照版本、候选版和同平台 Mihomo 使用相同配置、节点和负载。比较有效吞吐、并行短请求首字节、失败恢复、CPU 与内存。每次完整校验端点收到的载荷，记录版本与构建摘要。结果保存在本地临时目录。

## 本地横评

从仓库根目录运行 [compare.mjs](compare.mjs)。需要 Node.js 22 或更新版本，Windows 还需系统自带的 Windows PowerShell，Linux 和 macOS 需要 `ps`。脚本只用 Node.js 内置模块，不需要安装前端依赖、管理员权限、订阅或公网节点。

准备同一平台、同一架构的可信内核可执行文件。Billow Rust 使用安装目录 `runtime` 下的 `billow-kernel`。也可从源码构建，构建完成后使用 Cargo 输出目录里的 `release/billow-kernel`。

```sh
cargo build --locked --release --manifest-path native-kernel/Cargo.toml --config native-kernel/.cargo/desktop-release.toml -p billow-kernel-cli --features desktop-tun
```

其他内核可从 [Mihomo](https://github.com/MetaCubeX/mihomo/releases)、[sing-box](https://github.com/SagerNet/sing-box/releases) 和 [Concord](https://github.com/concord-net/concord/releases) 获取。sing-box 需要包含 Clash API。脚本不会下载或安装内核。把下面的文件名替换为本机路径，路径包含空格时加引号。

### 先跑一轮

```sh
node tool/kernel-performance/compare.mjs --billow ./bin/billow-kernel --rounds 1 --skip-bulk
```

### 四款内核同机对照

Windows PowerShell 示例，任选一个或多个内核。命令也可将 `npm run bench:kernel --` 替换为 `node tool/kernel-performance/compare.mjs`。macOS 和 Linux 使用对应可执行文件名。

```powershell
npm run bench:kernel -- --billow .\bin\billow-kernel.exe --mihomo .\bin\mihomo.exe --sing-box .\bin\sing-box.exe --sing-box-rules both --concord .\bin\concord.exe
```

### Concord 官方版和自编译版

```sh
node tool/kernel-performance/compare.mjs --concord ./bin/concord --concord-source ./bin/concord-local --out ./tool/kernel-performance/.cache/concord
```

默认输出到 `tool/kernel-performance/.cache/comparison/`，重复运行会覆盖同名文件。`report.md` 的表头含内核自报版本，`results.json` 记录负载、二进制 SHA-256、逐轮数据及汇总。部分程序的版本命令省略发布标签中的重构建编号，例如 Concord v0.1.1+3 显示为 v0.1.1，可用文件哈希区分。报告保留平台和架构，省略主机名、硬件型号、用户名、路径、PID、精确时间戳和进程日志。分享时只需提供这两个文件，终端诊断可能包含本地路径。

### 测量口径

- 默认 `--rounds 4 --rules 20000`。轮换起始内核，每个进程单独运行。保持相同的 Node.js 版本和电源模式，测试期间避免同时编译、测速或下载。单轮只适合检查能否运行。
- Billow、Mihomo 和 Concord 使用逐条 DOMAIN 规则。sing-box 默认 `--sing-box-rules merged` 将相同域名放入一条规则，`split` 逐条配置，`both` 每轮交替先后测两种写法。目标是回环 IP，所有域名规则未命中，最后走手动选择组。
- 主测试分别启动零域名和指定域名配置。后者测 8 MiB 上传和下载、单向 60 ms 延迟、60 ± 20 ms 抖动、300 ms 中断恢复、至少 4 秒连续下载及 3 次出口切换。CPU 只计内核进程，RSS 是工作集采样，非峰值。sing-box 跳过配置重载，其 Clash API 对该请求只返回 204。
- 64 MiB 补测分别使用零域名和指定域名配置，每轮交替顺序。首次请求成功后静置 250 ms，做两对上下行传输并交换方向顺序。`--skip-bulk` 只跑主测试。
- Windows 通过 PowerShell 读取进程累计 CPU 时间，Linux 和 macOS 使用 `ps`。部分系统的 `ps` 只显示整秒，短时间测量可能出现零值或较大波动。
- [loopback.mjs](loopback.mjs) 通过 mixed 端口发起 HTTP CONNECT，经 HTTP 出口到本机端点，校验出口、长度及 SHA-256。每次首字节到达后以 10 ms 间隔发出 5 个短请求。首字节 P95 只计与传输重叠的探针，合并上下行。结果包含端点、校验及调度开销，不能外推真实公网、域名命中、TUN、UDP 或移动端表现。
- 每轮每列有 1 组主测试和 2 组补测。出现非预期失败时返回非零退出码，报告列出失败组并隐藏该列性能数字。用 `node --test tool/kernel-performance/compare.test.mjs tool/kernel-performance/benchmark.test.mjs` 运行工具自测。

## 历史发布基线与受控网络

[benchmark.mjs](benchmark.mjs) 的发布验证保留锁定的旧版本和候选构建要求。上述本地横评使用单独的报告格式，不能替代发布验证。

```sh
work=$(mktemp -d)
node tool/kernel-performance/benchmark.mjs --collect \
  --rust-013 "$RUST_013" --rust-014 "$RUST_014" \
  --origin "published release runtime" --out "$work/loopback.json"
sudo unshare -n python3 tool/kernel-performance/tls-wan.py \
  "$BILLOW_KERNEL" "$RUST_013" "$MIHOMO" \
  --rounds 3 --profiles local high-rtt loss outage \
  --protocols shadowsocks reality-vision anytls > "$work/tls-wan.json"
```

Linux 网络对照需要 iproute2、ethtool 和 OpenSSL，且必须使用独立网络命名空间。流量默认走 HTTP CONNECT，使用 `--direction upload` 复测长上传。大传输开始后按固定间隔发出短请求，断网场景则从链路恢复起计时。需要低频采样和真实系统 VPN 数据时，在同一款设备上完成锁屏、切网与恢复。iOS 的验收使用整个扩展的 [Physical Footprint](../../docs/testing/2026-11-23-ios-rust-extension-memory.md)。

## 原生 Smart

`smart-baseline.mjs` 测试多出口故障、持续慢传输和同站学习，`smart-udp-stream.mjs` 测试持续 UDP 流，`smart-jitter.mjs` 测试两条出口的独立与共同抖动。先采集原版对照，再用同环境候选运行。浏览器播放与长跑使用[持续负载工具](smart-client/README.md)。

## macOS 进程对照

`kernel_process.py` 使用 Python 3.11 以上版本的标准库。传入同平台、同构建参数的 Billow Rust CLI。每轮交换二进制的执行顺序，标准输出每行记录一个周期的 JSON，包含二进制 SHA-256 和负载参数。请预留足够的文件描述符，每条持久连接在测试进程中需要两个套接字。使用 `--hold-each-reload` 时，每次重载后会额外保留一条连接，直到所有周期完成。

```sh
python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
  --rounds 8 --seconds 60 > "$work/process.jsonl"
python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
  --rules 50000 --connections 128 --reloads 5 --rounds 6 > "$work/large.jsonl"
python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
  --hold-each-reload --rules 20000 --connections 32 --reloads 16 \
  --seconds 5 --rounds 6 > "$work/generations.jsonl"
python3 tool/kernel-performance/kernel_process.py "$CANDIDATE" \
  --cycles 80 --rounds 1 --seconds 45 --connections 96 --mib 8 \
  --rules 5000 --reloads 5 > "$work/sustained.jsonl"
python3 tool/kernel-performance/kernel_process.py "$BASE" "$CANDIDATE" \
  --yaml --skip-short --seconds 2 --rounds 2 --cycles 8 --mib 8 \
  --connections 16 --rules 80000 --reloads 4 > "$work/yaml.jsonl"
```

- 每轮新启一个内核，仅绑定回环地址。空载采样后建立持久 HTTP CONNECT，每周期测空闲、恢复、双向回显、288 条短连接、16 条 SOCKS5 关联上的 1,024 个 UDP 包、500 次本地 hosts 查询和配置重载。所有流量走规则选出的 DIRECT。校验回显内容、DNS 事务和应答地址、重载前后的连接数。最后一个周期关闭持久连接并确认活动连接清零。
- `--seconds` 控制空载、每周期空闲及最终回收阶段的采样时间。`--mib` 是回显的单向数据量。`--cycles` 在同一进程重复负载，便于检查内存趋势。`resume` 和 `short` 的延迟包括本机客户端调度和回显时间。
- 默认写入 JSON 配置，`--yaml` 切换到分行的 YAML 规则列表。高频重载对照可用 `--skip-short` 省去短连接阶段，避免临时端口被大量处于 TIME_WAIT 的连接占用。对照双方需用相同参数。
- 通过 Darwin `proc_pid_rusage` V6 获取内核进程的累计 CPU 时间、中断唤醒次数、指令和系统归因能耗 `ri_energy_nj`，结果取各阶段前后差值。内存列记录阶段结束时的 RSS、物理占用与进程启动以来的物理占用峰值。系统可能不提供部分计数器。归因能耗以 mJ 表示，不能推算整机续航。此脚本不启用系统 TUN，也不测真实网络和无线电。
