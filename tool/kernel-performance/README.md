# Billow 内核性能测试

对照版本、候选版和同平台 Mihomo 使用相同配置、节点和负载。比较有效吞吐、并行短请求首字节、失败恢复、CPU 与内存。每次完整校验端点收到的载荷，记录版本与构建摘要。结果保存在本地临时目录。

## 本地横评

从仓库根目录运行 [compare.mjs](compare.mjs)。需要 Node.js 22 或更新版本，Windows 还需系统自带的 Windows PowerShell，Linux 和 macOS 需要 `ps`，Linux 另需 `getconf` 和 `/proc`。脚本只用 Node.js 内置模块，不需要安装前端依赖、管理员权限、订阅或公网节点。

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

- 默认 `--rounds 8 --rules 20000 --seconds 8`。轮换起始内核，每个进程单独运行。保持相同的 Node.js 版本和电源模式，测试期间避免同时编译、测速或下载。单轮只适合检查能否运行。报告用方括号列出各轮指标范围，范围重叠或仅有小幅差异时不宜下结论。
- Billow、Mihomo 和 Concord 使用逐条 DOMAIN 规则。sing-box 默认 `--sing-box-rules merged` 将相同域名放入一条规则，`split` 逐条配置，`both` 每轮交替先后测两种写法。每轮分别请求首条、中间和末条域名，验证命中后流量经备用出口返回，再用规则之外的域名验证默认出口。中继将这些测试名称映射到固定回环端点。首字节包含连接和转发时间。吞吐与资源测试继续使用回环 IP，走默认出口。
- 主测试分别启动零域名和指定域名配置。后者测 8 MiB 上传和下载、单向 60 ms 延迟、60 ± 20 ms 抖动、300 ms 中断恢复、连续下载及 3 次出口切换。sing-box 跳过配置重载，其 Clash API 对该请求只返回 204。
- 每轮在内核测试前或后直接连接本地中继，绕过被测内核，保留客户端、HTTP 中继、端点、载荷与校验。三个角色共用一个 Node.js 进程。报告同时给出 Node CPU 占用（单核为 100%）。对照是测试端吞吐的参考，不能当作硬上限或用来校正内核速度。对照失败时整份报告隐藏性能数字。
- 64 MiB 补测分别使用零域名和指定域名配置，每轮交替顺序。首次请求成功后静置 250 ms，做两对上下行传输并交换方向顺序。`--skip-bulk` 只跑主测试。
- CPU 毫秒/GiB 只计内核进程。Windows 用一个 PowerShell 进程连续采样，Linux 通过 `/proc` 和 `getconf CLK_TCK` 读取 CPU 时间，macOS 用 `ps`。连续下载每约 750 ms 采一次工作集，少于三次视为失败。采样最大值可能低于真实峰值。
- [loopback.mjs](loopback.mjs) 通过 mixed 端口发起 HTTP CONNECT，经 HTTP 出口到本机端点，校验出口、长度及 SHA-256。每次首字节到达后以 10 ms 间隔发出 5 个短请求。首字节 P95 只计与传输重叠的探针，合并上下行。结果包含端点、校验及调度开销，不能外推真实公网、域名命中、TUN、UDP 或移动端表现。
- 每轮每列有 1 组主测试和 2 组补测。出现非预期失败时返回非零退出码，报告列出失败组并隐藏该列性能数字。用 `node --test tool/kernel-performance/compare.test.mjs tool/kernel-performance/benchmark.test.mjs` 运行工具自测。

## 加密协议回环

[tls-wan.py](tls-wan.py) 使用 Python 3.11 以上版本和 PATH 中的 OpenSSL。前三个路径依次是 Billow 候选版、Billow 对照版和 Mihomo。Mihomo 同时提供独立的代理服务端。可选 `--sing-box` 和 `--concord`。各程序需支持所选协议。

```powershell
python tool/kernel-performance/tls-wan.py ./bin/billow-new.exe ./bin/billow-old.exe ./bin/mihomo.exe --sing-box ./bin/sing-box.exe --concord ./bin/concord.exe --profiles loopback --protocols shadowsocks --rules 20000 --rounds 3 > ss-download.json
```

- `loopback` 单独使用，系统需能绑定 127.0.0.2。此模式不调用 `ip`、`tc` 或 `ethtool`，不修改网络配置。以下 Linux 的 `local` 模式仍有 1 ms 延迟和 24 Mbit/s 限速。
- 默认下载，上传加 `--direction upload`。每次经 HTTP CONNECT 和加密节点传输 8 MiB HTTPS 载荷。收到首批正文后以 10 ms 间隔发起 4 波短请求，每波 2 个。用 `duringBulk` 判断发起时大请求是否仍在进行。长短请求均校验内容哈希、端点收据和对端转发连接数。检查退出码和 JSON 的 `ok`，不应仅挑成功的样本统计。
- 支持 `shadowsocks`（AES-256-GCM）、`reality-vision`、`anytls` 和 `trojan-reality`。默认 `--rules 0`。显式加入域名时 sing-box 合并为一个数组，其他客户端逐条配置，HTTPS 目标是本地 IP，匹配最终出口。该工具不测 TUN 或 UDP。

### 排查短传输速度波动

将上述命令的 `--rounds 3` 改为 `--diagnose-loopback --rounds 8`。FlClash Windows 便携包可将 `--concord` 指向解压后的 `FlClashCore.exe`。记录便携包标签与文件哈希，程序自报的内核版本可能在多次发布中保持不变。

每个进程先运行标准 8 MiB 测试，再用新连接分别测 8 MiB 和 64 MiB，每种大小各做一次单独传输和一次带 8 个并发短请求的传输。每 4 轮轮换四种条件的位置。追加结果在每行的 `diagnostics` 中，逐次核验载荷和对端转发数，仅标准测量采集进程资源。任一追加测试失败都会令顶层 `ok` 为假。原有 Linux 网络整形模式不能与该参数混用。

诊断模式最后按相同轮数和四种条件复测 HTTPS 直连，结果写入 `directControls`。直连保留 Python 客户端、TLS 端点、并发调度与哈希校验，跳过 CONNECT、代理内核和代理服务端。它可帮助识别测试环境的波动，但不宜直接相减来估算加密开销。

总吞吐使用 `receivedBytes × 8 / seconds / 1e6`，含 CONNECT、TLS、正文和校验。下载时用 `ttfbMs` 观察收到响应头前的耗时，上传时用 `originFirstReadMs` 观察端点收到首块正文前的耗时。`maxBodyReadGapMs` 是相邻读取之间的最长间隔，可能包含调度和校验开销。分别比较同一进程内有无短请求和不同载荷的变化，避免只比峰值。用 `python -B tool/kernel-performance/test_tls_wan.py` 运行离线自测。

### 稳定吞吐与配对统计

使用 Python 3.11 以上版本和 PATH 中的 OpenSSL，在仓库根目录运行以下 PowerShell 命令。准备好各版本的可执行文件，按实际路径替换。前两个位置依次传入 Billow 候选版和对照版，第三个 Mihomo 同时提供独立的代理服务端。示例中的 Concord 来自 [FlClash 便携包](https://github.com/concord-net/FlClash/releases/tag/v0.9.8-pre.1%2B2)。`--flclash` 用于标注安装包版本，内核自报版本和二进制 SHA-256 单独记录。

```powershell
foreach ($direction in 'download', 'upload') {
  python tool/kernel-performance/tls-wan.py ./bin/billow-new.exe ./bin/billow-old.exe ./bin/mihomo.exe `
    --sing-box ./bin/sing-box.exe --concord ./bin/FlClashCore.exe `
    --profiles loopback --protocols shadowsocks --rules 20000 --rounds 10 `
    --direction $direction --steady-loopback | Set-Content -Encoding utf8 "steady-$direction.json"
  if ($LASTEXITCODE -ne 0) { throw "测量失败 $direction" }
}
python tool/kernel-performance/tls_stats.py steady-download.json steady-upload.json `
  --flclash v0.9.8-pre.1+2 --out ./tool/kernel-performance/.cache/steady
```

- 每次选一个协议。例中使用 Shadowsocks AES-256-GCM，载入 2 万个域名，sing-box 合并为一个数组。目标为 IP，走默认出口。测试需要能够绑定 127.0.0.2，不做网络整形、并发短请求或资源采样。
- 每轮每个客户端启动一次，先预热 8 MiB，再串行传输 5 次 64 MiB，每次新建连接。全部请求都校验，预热不计入统计。每两轮为一组，组内顺序相反，组间轮换起始位置。建议以客户端数量的两倍为轮数单位，五个构建测十轮可使各位置和两两先后次数均衡。
- 每轮前后各做一组同样的 HTTPS 直连，观察环境变化。保留全部慢样本，直连结果不参与分数修正。单次失败、缺轮或两份数据的构建和负载不一致时，统计脚本拒绝生成新报告。
- 每轮取 5 次吞吐的中位数，跨轮报告中位数、P25–P75 和中位绝对偏差。相对波动为四分位距除以中位数。总吞吐另按所有正式请求总字节和总耗时计算。以同轮 Billow 对照版为基准，先逐轮计算相对变化，再取中位数。10 轮的统计样本量为 10。
- 配对变化区间由二项分布和排序后的轮次变化值计算，假设各轮独立、分布连续且中位数相同。少于 6 轮不展示区间。10 轮取第 2 和第 9 小的值，单项覆盖率约 97.85%。区间包含零时，无法确认快慢。多项比较、时间相关性和同机负载会限制结论。
- 逐轮留一范围展示每次去掉一轮后配对变化的最小值与最大值，用于判断单轮能否改变结果的方向。轮内波动来自同一进程的 5 笔，轮间波动分别使用各轮首次、各轮中位数和各轮总吞吐计算。
- 可只传一个方向的 JSON 给 [tls_stats.py](tls_stats.py)。输出包括 `report.md`、`summary.json`、`rounds.csv`。CSV 保留每轮执行顺序、吞吐、分段耗时、轮内波动、配对变化和前后直连对照。原始 JSON 保留每笔耗时、内容摘要、端点收据和每批代理转发计数。运行 `python -B tool/kernel-performance/test_tls_wan.py` 可执行离线测试。

### CPU 分组对照复测

[tls_affinity.py](tls_affinity.py) 在 Windows 或 Linux 上对比默认调度与 CPU 分组。需要 Python 3.11 以上版本、PATH 中的 OpenSSL、能够绑定 127.0.0.2 的回环接口和五个独立可执行文件。请按照本机可用的逻辑 CPU 编号修改示例。三组编号依次用于 Python 测速程序与 HTTPS 端点、Mihomo 服务端、当轮被测客户端。各组不能重叠，启动时会检查可用范围。测试只设置本次进程及子进程的 CPU 亲和性。

```powershell
python tool/kernel-performance/tls_affinity.py --collect `
  ./bin/billow-new.exe ./bin/billow-old.exe ./bin/mihomo.exe ./bin/sing-box.exe ./bin/FlClashCore.exe `
  --cpu-groups 6,7 2,3 4,5 --rounds 10 --flclash v0.9.8-pre.1+2 `
  --out ./tool/kernel-performance/.cache/affinity
```

每轮先上传后下载，每个方向都跑两组。奇数轮先跑默认组，偶数轮先跑 CPU 分组。每组独立启动测速进程和代理服务端，组内五个客户端的顺序由 `--steady-offset` 指定的轮换位置决定。同轮两组顺序相同。每 10 轮完成一个均衡周期。测试固定使用 Shadowsocks AES-256-GCM 和 2 万域名，sing-box 使用单个域名数组，目标为 IP。传输规格和校验方式与上述稳定吞吐测试相同。使用新的输出目录，避免混用不同批次的数据。

离线重建报告只需 Python 标准库和 `raw` 目录中的单轮 JSON。轮数须与采集时一致。

```powershell
python tool/kernel-performance/tls_affinity.py --raw ./tool/kernel-performance/.cache/affinity/raw `
  --rounds 10 --flclash v0.9.8-pre.1+2 --out ./tool/kernel-performance/.cache/recomputed
```

- `report.md` 对比两组吞吐和波动。`changes.json` 保留每轮的波动差，单位为百分点。先算同轮分组减默认组的差值，再取各轮中位数。
- 在浏览器中打开生成的 `rounds.html` 查看逐笔速度和轮间波动。可切换构建、方向、每轮中位数和每轮总吞吐。页面完全离线，重建时需要将模板 `tls_affinity.html` 和两个 Python 统计脚本放在同一目录。
- `default/` 和 `grouped/` 各含独立报告、逐轮 CSV、汇总和双向原始数据。Billow 的版本配对仅在同组内计算。主指标使用每轮吞吐中位数，另以每轮 320 MiB 总字节除以 5 次耗时之和复核，保留慢请求的耗时影响。标准差按单笔请求计算，区间仍按轮计算。
- CPU 分组影响进程可使用的核心数量。其他应用仍可使用这些核心，Python 客户端、HTTPS 端点和哈希校验也仍共享进程。不能把两组差异单独归因于线程迁移或内核实现。仅需固定分组时可以直接在 `tls-wan.py --steady-loopback` 的命令中加 `--cpu-groups 6,7 2,3 4,5`。不传该参数时保持默认调度。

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
