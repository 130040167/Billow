"""Offline paired summaries for the steady loopback mode of tls-wan.py (Python 3.11+)."""

import argparse
import csv
import json
import math
from pathlib import Path
import re
from statistics import median, quantiles, stdev

MIB = 1024 * 1024
REPEATS = 5
NAMES = {"candidate": "Billow 候选版", "baseline": "Billow 对照版", "mihomo": "Mihomo",
         "sing_box": "sing-box", "concord": "Concord"}
DIRECTIONS = {"download": "下载", "upload": "上传"}
METADATA = ("versions", "enginesSha256", "domainCount", "platform", "arch", "rounds",
            "expectedPayloadSha256", "cpuGroups", "steadyOffset")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_run(path):
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    # Files from before CPU affinity was introduced always used the default scheduler.
    data.setdefault("cpuGroups", {})
    data.setdefault("steadyOffset", 0)
    return data


def cpu_description(groups):
    if groups == {}:
        return "默认 CPU 调度"
    roles = {"harness": "测速与 HTTPS 端点", "peer": "代理服务端", "client": "被测客户端"}
    require(groups.keys() == roles.keys(), "CPU 组不完整")
    used = set()
    descriptions = []
    for key, label in roles.items():
        ids = groups[key]
        require(isinstance(ids, list) and ids and all(type(i) is int and i >= 0 for i in ids)
                and len(ids) == len(set(ids)) and used.isdisjoint(ids), "CPU 组无效或重叠")
        used.update(ids)
        descriptions.append(label + " " + ",".join(map(str, ids)))
    return "逻辑 CPU 分组（" + "，".join(descriptions) + "）"


def spread(values):
    center = median(values)
    if len(values) > 1:
        q1, _, q3 = quantiles(values, n=4, method="inclusive")
    else:
        q1 = q3 = center
    return {"n": len(values), "median": center, "q1": q1, "q3": q3,
            "mad": median(abs(x - center) for x in values),
            "relativeIqrPct": 100 * (q3 - q1) / center if center else None}


def median_interval(values):
    """Narrowest symmetric order-statistic interval with at least 95% coverage.

    Each observation is a round. Coverage assumes independent rounds with
    a common continuous median. For too few rounds no finite interval exists.
    """
    ordered = sorted(values)
    n = len(ordered)
    tail = 0
    interval = None
    for i in range(n // 2):
        tail += math.comb(n, i)
        if 40 * tail > 2 ** n:
            break
        interval = {"low": ordered[i], "high": ordered[-1-i], "coverage": 1 - 2 * tail / 2 ** n}
    return interval


def paired(candidate, baseline):
    """Pair by round, never by rank or individual transfer index."""
    require(candidate.keys() == baseline.keys() and candidate, "配对轮次不完整")
    changes = {r: 100 * (candidate[r] / baseline[r] - 1) for r in sorted(candidate)}
    values = list(changes.values())
    # Removing one value can only move the median between these two extrema.
    ordered = sorted(values)
    sensitivity = ({"low": median(ordered[:-1]), "high": median(ordered[1:])}
                   if len(ordered) > 1 else None)
    return {"changePct": median(values), "intervalPct": median_interval(values),
            "leaveOneOutPct": sensitivity,
            "wins": sum(x > 0 for x in values), "ties": values.count(0),
            "roundChangesPct": changes}


def check_transfer(t, size, hashes):
    require(t["verified"] is True and t["originReceived"] is True and t["status"] == 200
            and t["error"] is None and t["requestedBytes"] == t["receivedBytes"] == size
            and t["sha256"] == hashes[str(size)], "请求校验失败")
    require(math.isfinite(t["seconds"]) and t["seconds"] > 0, "耗时无效")


def batch_stats(batch, hashes, direction, direct=False):
    require(batch["verified"] is True and len(batch["transfers"]) == REPEATS, "批次失败或样本不足")
    if not direct:
        require(batch["peerForwardedConnections"] >= REPEATS + 1, "对端转发记录不足")
    check_transfer(batch["warmup"], 8 * MIB, hashes)
    samples = []
    for t in batch["transfers"]:
        check_transfer(t, 64 * MIB, hashes)
        ms = 1000 * t["seconds"]
        connect = 0 if direct else t["tunnelReadyMs"]
        first = t["ttfbMs"] if direction == "download" else t["originFirstReadMs"]
        require(0 <= connect <= t["originTlsReadyMs"] <= first <= ms
                and 0 <= t["maxBodyReadGapMs"] <= ms, "阶段计时无效")
        samples.append({"mbps": 8 * t["receivedBytes"] / ms / 1000, "totalMs": ms,
                        "connectMs": connect, "tlsMs": t["originTlsReadyMs"] - connect,
                        "firstMs": first, "remainingMs": ms - first,
                        "maxGapMs": t["maxBodyReadGapMs"]})
    result = {key: median(s[key] for s in samples) for key in samples[0]}
    result["withinIqrPct"] = spread([s["mbps"] for s in samples])["relativeIqrPct"]
    result["firstMbps"] = samples[0]["mbps"]
    result["allMs"] = sum(s["totalMs"] for s in samples)
    result["batchMbps"] = 64 * MIB * 8 * REPEATS / result["allMs"] / 1000
    return result, samples


def summarize(data):
    require(data["ok"] is True and data["steadyRepeats"] == REPEATS and data["profiles"] == {"loopback": []},
            "需要通过校验的 --steady-loopback 数据")
    direction = data["direction"]
    require(direction in DIRECTIONS, "未知方向")
    rounds = data["rounds"]
    require(isinstance(rounds, int) and 1 <= rounds <= 1000, "轮数无效")
    numbers = set(range(1, rounds + 1))
    engines = list(data["versions"])
    require({"candidate", "baseline"} <= set(engines) <= NAMES.keys(), "内核列表无效")
    for engine in engines:
        require(re.fullmatch(r"[0-9][\w.+-]*", data["versions"][engine]) and
                re.fullmatch(r"[a-f0-9]{64}", data["enginesSha256"][engine]), "版本或二进制摘要无效")
    protocols = {row["protocol"] for row in data["samples"]}
    require(len(protocols) == 1 and protocols <= {"shadowsocks", "reality-vision", "anytls", "trojan-reality"},
            "一次只比较同一协议")
    hashes = data["expectedPayloadSha256"]
    require(all(re.fullmatch(r"[a-f0-9]{64}", hashes[str(size)]) for size in (8 * MIB, 64 * MIB)),
            "载荷摘要无效")
    require(type(data["domainCount"]) is int and 0 <= data["domainCount"] <= 100000, "域名数量无效")
    table = {e: {} for e in engines}
    transfers = {e: [] for e in engines}
    orders = {r: [] for r in sorted(numbers)}
    controls = {}
    extra = 0
    for row in data["samples"]:
        e, r = row["engine"], row["round"]
        require(e in table and r in numbers and r not in table[e] and row["network"] == "loopback",
                "轮次重复或场景错误")
        table[e][r], samples = batch_stats(row, hashes, direction)
        transfers[e].extend(samples)
        orders[r].append(e)
        extra += row["peerForwardedConnections"] - REPEATS - 1
    require(all(rows.keys() == numbers for rows in table.values()), "某个内核缺少整轮数据")
    for row in data["directControls"]:
        key = (row["round"], row["position"])
        require(key not in controls, "直连对照重复")
        control, _ = batch_stats(row, hashes, direction, direct=True)
        controls[key] = control["mbps"]
    require(controls.keys() == {(r, p) for r in numbers for p in ("before", "after")}, "直连对照不完整")
    reference = {r: table["baseline"][r]["mbps"] for r in numbers}
    results = {}
    for e, records in table.items():
        speeds = {r: v["mbps"] for r, v in records.items()}
        summary = {k: spread([v[k] for v in records.values()]) for k in next(iter(records.values())) if k != "allMs"}
        summary["aggregateMbps"] = 64 * MIB * 8 * REPEATS * rounds / sum(v["allMs"] for v in records.values()) / 1000
        summary["transferStdDevMs"] = {
            k: stdev(t[k] for t in transfers[e]) for k in ("firstMs", "remainingMs", "totalMs")
        }
        summary["byRound"] = records
        if e != "baseline":
            summary["vsBaseline"] = paired(speeds, reference)
            summary["batchVsBaseline"] = paired({r: v["batchMbps"] for r, v in records.items()},
                                                {r: v["batchMbps"] for r, v in table["baseline"].items()})
        results[e] = summary
    drift = [100 * (controls[r, "after"] / controls[r, "before"] - 1) for r in sorted(numbers)]
    return {"direction": direction, "protocol": protocols.pop(), "domainCount": data["domainCount"],
            "rounds": rounds, "engines": results, "extraPeerConnections": extra, "order": orders,
            "direct": {"mbps": spread(list(controls.values())), "driftPct": drift,
                       "byRound": {r: {p: controls[r, p] for p in ("before", "after")} for r in orders},
                       "medianAbsDriftPct": median(map(abs, drift))}}


def row(label, values):
    return "| " + label + " | " + " | ".join(values) + " |"


def change_cell(stat, key="vsBaseline"):
    if key not in stat:
        return "基准"
    change = stat[key]
    ci = change["intervalPct"]
    bounds = f"[{ci['low']:+.1f}%, {ci['high']:+.1f}%]" if ci else "轮数不足"
    return f"{change['changePct']:+.1f}% {bounds}"


def sensitivity_cell(stat):
    limits = stat.get("vsBaseline", {}).get("leaveOneOutPct")
    return f"[{limits['low']:+.1f}%, {limits['high']:+.1f}%]" if limits else "—"


def engine_names(metadata, flclash=None):
    versions = metadata["versions"]
    names = [f"{NAMES[k]} v{v}" for k, v in versions.items()]
    if flclash:
        require("concord" in versions and re.fullmatch(r"v?\d+[\w.+-]*", flclash), "FlClash 标签无效")
        names[list(versions).index("concord")] += f"（FlClash {flclash}）"
    return names


def render(metadata, summaries, flclash=None):
    versions = metadata["versions"]
    names = engine_names(metadata, flclash)
    first = summaries[0]
    n = first["rounds"]
    ci = first["engines"]["candidate"]["vsBaseline"]["intervalPct"]
    coverage = (f"假设各轮独立、分布连续且中位数相同，单项区间覆盖率为 {ci['coverage']:.2%}。"
                if ci else "轮数不足以给出至少 95% 覆盖率的有限区间。")
    system = {"win32": "Windows", "linux": "Linux", "darwin": "macOS"}.get(metadata["platform"], "其他平台")
    arch = metadata["arch"]
    require(re.fullmatch(r"[a-zA-Z0-9_.-]+", arch), "架构字段无效")
    protocol = "Shadowsocks AES-256-GCM" if first["protocol"] == "shadowsocks" else first["protocol"]
    lines = ["# 代理内核配对复测", "",
             f"{system} {arch} · {protocol} · 本机 HTTPS 回环 · {first['domainCount']} 个域名 · 每个方向 {n} 轮", "",
             cpu_description(metadata["cpuGroups"]), "",
             "每轮重启客户端进程，预热 8 MiB 后串行传输 5 次 64 MiB，每次新建连接。预热只做校验，不计入统计。"
             "每两轮轮换起始位置，第二轮反向执行。流量走 IP 默认出口，未加入短请求、资源采样或网络整形。", "",
             "每轮先取 5 次吞吐的中位数，再汇总各轮中位数。吞吐行方括号内为 P25–P75。"
             "相对波动为四分位距除以中位数。总吞吐按所有正式请求总字节除以请求总耗时计算，包含慢样本。", "",
             "轮内波动先按同一进程的 5 次传输计算，再取各轮中位数。轮间波动分别使用每轮首次正式传输、"
             "每轮中位数和每轮总吞吐计算。每轮总吞吐为 320 MiB 除以 5 次正式传输耗时之和。", "",
             "配对变化按每轮相对 Billow 对照版的百分比取中位数。主指标使用每轮吞吐中位数，另用每轮总吞吐复核。"
             "两行括号均为配对变化中位数的非参数置信区间。"
             + coverage + "区间包含零时，数据不足以确定方向。区间未对多项比较校正，时间相关性也可能影响覆盖率。", "",
             "逐轮留一范围表示依次去掉任意一轮后重新计算的配对变化最小值和最大值，仅用于检查单轮影响。主结果保留全部轮次。", ""]
    for summary in summaries:
        direction = summary["direction"]
        lines += ["## " + DIRECTIONS[direction], "", row("指标", names), "|---|" + "---:|" * len(names)]
        stats = [summary["engines"][e] for e in versions]

        def metric(label, fn):
            lines.append(row(label, [fn(s) for s in stats]))

        metric("吞吐 Mbps", lambda s: f"{s['mbps']['median']:.1f} [{s['mbps']['q1']:.1f}–{s['mbps']['q3']:.1f}]")
        metric("总吞吐 Mbps", lambda s: f"{s['aggregateMbps']:.1f}")
        metric("中位绝对偏差 Mbps", lambda s: f"{s['mbps']['mad']:.1f}")
        metric("轮内相对波动", lambda s: f"{s['withinIqrPct']['median']:.1f}%")
        metric("轮间相对波动（首次）", lambda s: f"{s['firstMbps']['relativeIqrPct']:.1f}%")
        metric("轮间相对波动（中位数）", lambda s: f"{s['mbps']['relativeIqrPct']:.1f}%")
        metric("轮间相对波动（每轮总吞吐）", lambda s: f"{s['batchMbps']['relativeIqrPct']:.1f}%")
        metric("配对变化（主指标）", change_cell)
        metric("配对变化（每轮总吞吐）", lambda s: change_cell(s, "batchVsBaseline"))
        metric("逐轮留一范围", sensitivity_cell)
        metric("比对照版快的轮数", lambda s: f"{s['vsBaseline']['wins']}/{n}" if "vsBaseline" in s else "—")
        for key, title in [("connectMs", "CONNECT 完成"), ("tlsMs", "CONNECT 后至 TLS 就绪"),
                           ("firstMs", "收到响应头" if direction == "download" else "端点收到首块正文"),
                           ("remainingMs", "此后至校验完成"), ("maxGapMs", "最长读取间隔"), ("totalMs", "总耗时")]:
            metric(title + " ms", lambda s: f"{s[key]['median']:.2f}")
        metric("截至响应头的标准差 ms" if direction == "download" else "截至首块正文的标准差 ms",
               lambda s: f"{s['transferStdDevMs']['firstMs']:.2f}")
        metric("此后至校验完成的标准差 ms", lambda s: f"{s['transferStdDevMs']['remainingMs']:.2f}")
        direct = summary["direct"]
        lines += ["", f"每轮前后各执行一组 HTTPS 直连。直连吞吐中位数 {direct['mbps']['median']:.1f} Mbps，"
                  f"同轮前后变化绝对值的中位数 {direct['medianAbsDriftPct']:.1f}%。"
                  "此项只用于观察环境波动，不用于修正得分或筛除轮次。",
                  f"对端转发计数超出预期 {summary['extraPeerConnections']} 条。", ""]
    lines += ["阶段时间的中位数包含相互重叠的累计时间，不能直接相加。"
              "CONNECT 完成时间包含本地 TCP 建连，后续 TLS 就绪时间可能包含代理与服务端握手。"
              f"标准差按每个构建每方向的 {n * REPEATS} 次正式请求计算，仅描述耗时离散程度，不用于推断独立样本量。", "",
              "## 可执行文件 SHA-256", ""]
    for name, engine in zip(names, versions):
        lines.append(f"- {name} · " + chr(96) + metadata["enginesSha256"][engine] + chr(96))
    return "\n".join(lines) + "\n"


def make_report(inputs, output, flclash=None):
    require(1 <= len(inputs) <= 2, "请提供一个或两个方向的结果文件")
    reports = [read_run(path) for path in inputs]
    metadata = {k: reports[0][k] for k in METADATA}
    require(all(all(r[k] == metadata[k] for k in METADATA) for r in reports),
            "两份数据的版本、构建或负载不一致，或 CPU 分组、轮换位置不同")
    summaries = [summarize(r) for r in reports]
    require(len({s["direction"] for s in summaries}) == len(inputs) and
            len({s["protocol"] for s in summaries}) == 1, "方向重复或协议不同")
    markdown = render(metadata, summaries, flclash)
    output.mkdir(parents=True, exist_ok=True)
    (output / "report.md").write_text(markdown, encoding="utf-8")
    payload = {**metadata, "flclash": flclash, "results": summaries}
    (output / "summary.json").write_text(json.dumps(payload, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    with (output / "rounds.csv").open("w", encoding="utf-8-sig", newline="") as stream:
        writer = csv.writer(stream)
        keys = ["mbps", "firstMbps", "batchMbps", "connectMs", "tlsMs", "firstMs", "remainingMs", "maxGapMs", "totalMs"]
        writer.writerow(["direction", "round", "position", "engine", "version", *keys,
                         "withinIqrPct", "vsBaselinePct", "directBeforeMbps", "directAfterMbps"])
        for summary in summaries:
            for r in range(1, summary["rounds"] + 1):
                direct = summary["direct"]["byRound"][r]
                for position, e in enumerate(summary["order"][r], 1):
                    stats = summary["engines"][e]
                    values = stats["byRound"][r]
                    change = stats["vsBaseline"]["roundChangesPct"][r] if e != "baseline" else 0
                    writer.writerow([summary["direction"], r, position, e, metadata["versions"][e],
                                     *(values[k] for k in keys), values["withinIqrPct"], change,
                                     direct["before"], direct["after"]])
    return payload


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", nargs="+", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--flclash", help="optional package tag for the embedded Concord core")
    args = parser.parse_args()
    try:
        make_report(args.results, args.out, args.flclash)
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.error(f"未生成统计报告，请检查输入数据和输出目录。{error}")
