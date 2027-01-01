"""Collect or reanalyze alternating default and CPU-grouped SS loopback rounds."""

import argparse
import json
from pathlib import Path
from statistics import median
import subprocess
import sys

import tls_stats as stats

ARMS = ("default", "grouped")


def schedule(rounds):
    for offset in range(rounds):
        for direction in ("upload", "download"):
            for arm in (ARMS if offset % 2 == 0 else ARMS[::-1]):
                yield offset, direction, arm


def filename(offset, direction, arm):
    return f"{direction}-{arm}-{offset}.json"


def collect(args):
    raw = args.out / "raw"
    raw.mkdir(parents=True, exist_ok=False)
    candidate, baseline, mihomo, sing_box, concord = args.collect
    command = [sys.executable, "-B", str(Path(__file__).with_name("tls-wan.py")),
               candidate, baseline, mihomo, "--sing-box", sing_box, "--concord", concord,
               "--profiles", "loopback", "--protocols", "shadowsocks", "--rules", "20000",
               "--rounds", "1", "--steady-loopback"]
    for offset, direction, arm in schedule(args.rounds):
        print(f"{offset + 1}/{args.rounds} {direction} {arm}", file=sys.stderr, flush=True)
        extra = ["--cpu-groups", *args.cpu_groups] if arm == "grouped" else []
        result = subprocess.run([*command, "--direction", direction, "--steady-offset", str(offset),
                                 *extra], stdout=subprocess.PIPE, check=True)
        (raw / filename(offset, direction, arm)).write_bytes(result.stdout)
    return raw


def merge(raw, rounds):
    expected = {filename(*case) for case in schedule(rounds)}
    actual = {p.name for p in raw.glob("*.json")}
    stats.require(actual == expected, "原始文件缺失或多于指定轮数")
    combined = {}
    reference = None
    groups = None
    for offset, direction, arm in schedule(rounds):
        data = stats.read_run(raw / filename(offset, direction, arm))
        stats.require(data["rounds"] == 1 and data["direction"] == direction
                      and data["steadyOffset"] == offset and data["domainCount"] == 20000
                      and data["versions"].keys() == stats.NAMES.keys(), "单轮数据与计划不符")
        common = {k: data[k] for k in stats.METADATA if k not in ("cpuGroups", "steadyOffset")}
        if reference is None:
            reference = common
        stats.require(common == reference, "不同轮次的构建、平台或负载不一致")
        if arm == "grouped" and groups is None:
            groups = data["cpuGroups"]
            stats.require(groups, "缺少 CPU 分组")
            stats.cpu_description(groups)
        stats.require(data["cpuGroups"] == (groups if arm == "grouped" else {}), "CPU 分组不一致")
        trial = stats.summarize(data)
        stats.require(trial["protocol"] == "shadowsocks", "协议不一致")
        order = list(stats.NAMES)
        start = (offset // 2) % len(order)
        order = order[start:] + order[:start]
        stats.require(trial["order"][1] == (order[::-1] if offset % 2 else order), "内核执行顺序不符")
        run = combined.setdefault((arm, direction), dict(data, rounds=rounds, samples=[], directControls=[]))
        for key in ("samples", "directControls"):
            run[key].extend(dict(row, round=offset + 1) for row in data[key])
    return combined


def paired_noise(default, grouped):
    before, after = default["byRound"], grouped["byRound"]
    stats.require(before.keys() == after.keys() and before, "配对轮次不一致")
    delta = [after[r]["withinIqrPct"] - before[r]["withinIqrPct"] for r in before]
    return {"medianPoints": median(delta), "interval": stats.median_interval(delta),
            "improved": sum(x < 0 for x in delta), "roundPoints": delta}


def comparison(reports, flclash):
    default, grouped = (reports[arm] for arm in ARMS)
    names = stats.engine_names(grouped, flclash)
    n = grouped["rounds"]
    system = {"win32": "Windows", "linux": "Linux"}.get(grouped["platform"], "其他平台")
    coverage = grouped["results"][0]["engines"]["candidate"]["vsBaseline"]["intervalPct"]["coverage"]
    lines = ["# Shadowsocks 调度对照实验", "",
             f"{system} {grouped['arch']} · AES-256-GCM · 本机 HTTPS 回环 · 2 万个域名 · IP 默认出口 · "
             f"每组每方向 {n} 轮，每轮预热 8 MiB 后测 5 次 64 MiB。", "",
             f"两组合计 {n * 100} 次正式代理传输、{n * 40} 次正式直连，预热单独校验。"
             "sing-box 使用一个域名数组。目标为 IP，未测试域名命中。", "",
             stats.cpu_description(grouped["cpuGroups"]) + "。默认组沿用系统调度。两组逐轮交替先后，"
             "同轮客户端顺序一致。每轮重新启动测速程序和代理服务端。分组同时限制可用 CPU 数量，"
             "其他程序仍可使用这些 CPU。实验不能单独识别线程迁移、核心数量和背景负载的影响。", "",
             "表中箭头从默认组指向分组。吞吐按每轮中位数再取中位数。相对波动为四分位距除以中位数。"
             "轮内波动取各轮相对波动的中位数，轮间波动分别按每轮中位数和每轮总吞吐计算。", "",
             "配对差按同轮的分组轮内波动减去默认组轮内波动，再取中位数。负值表示波动减小。"
             "括号内为基于顺序统计量的单项中位数置信区间，假定各轮独立、分布连续且中位数相同。"
             f"单项区间覆盖率为 {coverage:.2%}。时间相关和多项比较会影响结论。", ""]
    metrics = {}
    for before, after in zip(default["results"], grouped["results"], strict=True):
        direction = after["direction"]
        lines.extend(["## " + stats.DIRECTIONS[direction], "", stats.row("指标", names),
                      "|---|" + "---:|" * len(names)])
        engines = list(grouped["versions"])
        pairs = [(before["engines"][e], after["engines"][e]) for e in engines]
        for title, key, field in [
                ("吞吐 Mbps", "mbps", "median"),
                ("轮内波动 %", "withinIqrPct", "median"),
                ("轮间波动 %（中位数）", "mbps", "relativeIqrPct"),
                ("轮间波动 %（每轮总吞吐）", "batchMbps", "relativeIqrPct")]:
            lines.append(stats.row(title, [f"{a[key][field]:.1f} → {b[key][field]:.1f}" for a, b in pairs]))
        changes = {e: paired_noise(a, b) for e, (a, b) in zip(engines, pairs)}
        metrics[direction] = changes
        cells = []
        for change in changes.values():
            ci = change["interval"]
            cells.append(f"{change['medianPoints']:+.1f} [{ci['low']:+.1f}, {ci['high']:+.1f}]")
        lines.append(stats.row("轮内波动配对差（百分点）", cells))
        lines.append(stats.row("轮内波动减小的轮数", [f"{c['improved']}/{n}" for c in changes.values()]))
        for arm, report in (("默认组", before), ("分组", after)):
            lines.append(stats.row(arm + "相对同组 Billow 对照版", [
                stats.change_cell(report["engines"][e]) for e in engines
            ]))
        a, b = before["direct"], after["direct"]
        lines.extend(["", f"HTTPS 直连中位数 {a['mbps']['median']:.1f} → {b['mbps']['median']:.1f} Mbps，"
                      f"同轮前后变化绝对值的中位数 {a['medianAbsDriftPct']:.1f}% → {b['medianAbsDriftPct']:.1f}%。", ""])
    lines.extend(["分组内的 Billow 版本配对、分段耗时、直连结果及二进制摘要见"
                  " [默认调度](default/report.md) 和 [CPU 分组](grouped/report.md)。", ""])
    return "\n".join(lines), metrics


def chart(runs, grouped, flclash):
    # Embed only validated version labels and measurements. Keep paths and machine identifiers out.
    names = stats.engine_names(grouped, flclash)
    series = {}
    for name, engine in zip(names, grouped["versions"]):
        series[name] = {}
        for direction in stats.DIRECTIONS:
            series[name][direction] = [
                [[t["receivedBytes"] * 8 / t["seconds"] / 1e6 for t in row["transfers"]]
                 for row in runs[arm, direction]["samples"] if row["engine"] == engine]
                for arm in ARMS
            ]
    template = Path(__file__).with_name("tls_affinity.html").read_text(encoding="utf-8")
    payload = json.dumps(series, allow_nan=False).replace("<", "\\u003c")
    return template.replace("/*MEASUREMENTS*/{}", payload)


def analyze(raw, out, rounds, flclash):
    stats.require(rounds > 0 and rounds % (2 * len(stats.NAMES)) == 0, "轮数需为 10 的正整数倍")
    runs = merge(raw, rounds)
    reports = {}
    for arm in ARMS:
        folder = out / arm
        folder.mkdir(parents=True, exist_ok=True)
        inputs = []
        for direction in stats.DIRECTIONS:
            path = folder / f"{direction}.json"
            path.write_text(json.dumps(runs[arm, direction], indent=2, allow_nan=False), encoding="utf-8")
            inputs.append(path)
        reports[arm] = stats.make_report(inputs, folder, flclash)
    markdown, metrics = comparison(reports, flclash)
    (out / "rounds.html").write_text(chart(runs, reports["grouped"], flclash), encoding="utf-8")
    (out / "report.md").write_text(markdown, encoding="utf-8")
    (out / "changes.json").write_text(json.dumps(metrics, indent=2, allow_nan=False), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--raw", type=Path, help="reanalyze a directory of single-round JSON files")
    mode.add_argument("--collect", nargs=5, metavar=("NEW", "OLD", "MIHOMO", "SING_BOX", "CONCORD"))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--rounds", type=int, default=10)
    parser.add_argument("--cpu-groups", nargs=3, metavar=("HARNESS", "PEER", "CLIENT"))
    parser.add_argument("--flclash")
    args = parser.parse_args()
    if args.rounds <= 0 or args.rounds % 10 or bool(args.collect) != bool(args.cpu_groups):
        parser.error("use a positive multiple of 10 rounds and specify --cpu-groups only with --collect")
    try:
        analyze(collect(args) if args.collect else args.raw, args.out, args.rounds, args.flclash)
    except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))
