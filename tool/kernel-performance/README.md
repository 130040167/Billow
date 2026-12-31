# Billow Rust 性能测试

对照版本、候选版和同平台 Mihomo 使用相同配置、节点和负载。比较有效吞吐、并行短请求首字节、失败恢复、CPU 与内存。每次完整校验端点收到的载荷，记录版本与构建摘要。结果保存在本地临时目录。

## 回环与受控网络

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
