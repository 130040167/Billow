"""Offline regression checks for the encrypted transfer benchmark."""

from contextlib import redirect_stderr, redirect_stdout
import importlib.util
import io
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import tls_affinity
import tls_stats


spec = importlib.util.spec_from_file_location("tls_wan", Path(__file__).with_name("tls-wan.py"))
wan = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wan)


class TlsWanTests(unittest.TestCase):
    def test_ss_port_must_be_available_for_both_udp_and_tcp(self):
        with patch.object(sys, "platform", "linux"), patch.object(wan.socket, "socket") as create:
            sock = create.return_value.__enter__.return_value
            sock.getsockname.side_effect = [(wan.PEER_ADDRESS, p) for p in (1234, 2345, 3456)]
            sock.bind.side_effect = [None, None, PermissionError(wan.errno.EACCES, "excluded"), None, None]
            self.assertEqual(wan.tcp_udp_port(wan.PEER_ADDRESS, {1234}), 3456)
            self.assertEqual([call.args[0] for call in sock.bind.call_args_list],
                             [(wan.PEER_ADDRESS, p) for p in (0, 0, 2345, 0, 3456)])

    def test_windows_ss_port_skips_excluded_udp_and_tcp_ranges(self):
        ports = [52000, 60800, 50000]
        with patch.object(sys, "platform", "win32"), patch.object(wan.random, "sample", return_value=ports), \
                patch.object(wan.socket, "socket") as create:
            sock = create.return_value.__enter__.return_value
            sock.getsockname.side_effect = [(wan.PEER_ADDRESS, p) for p in ports[1:]]
            sock.bind.side_effect = [PermissionError(wan.errno.EACCES, "excluded"), None,
                                     OSError(wan.errno.EADDRINUSE, "busy"), None, None]
            self.assertEqual(wan.tcp_udp_port(wan.PEER_ADDRESS, set()), 50000)
            self.assertEqual([call.args[0][1] for call in sock.bind.call_args_list],
                             [52000, 60800, 60800, 50000, 50000])

    def test_mixed_ports_skip_udp_exclusions_and_each_other(self):
        address = "127.0.0.1"
        with patch.object(sys, "platform", "win32"), \
                patch.object(wan.random, "sample", return_value=[51000, 52000, 53000]), \
                patch.object(wan.socket, "socket") as create:
            sock = create.return_value.__enter__.return_value
            sock.getsockname.side_effect = [(address, p) for p in (52000, 52000, 53000)]
            denied = PermissionError(wan.errno.EACCES, "excluded")
            sock.bind.side_effect = [denied, None, None, denied, None, None, None]
            self.assertEqual(wan.mixed_ports({54000}), (52000, 53000))
            self.assertEqual([call.args[0] for call in sock.bind.call_args_list],
                             [(address, p) for p in (51000, 52000, 52000, 51000, 52000, 53000, 53000)])

    def test_steady_order_balances_position_and_precedence(self):
        engines = list(tls_stats.NAMES)
        orders = [wan.steady_order(engines, r) for r in range(10)]
        for column in zip(*orders):
            for e in engines:
                self.assertEqual(column.count(e), 2)
        for first in engines:
            for second in engines:
                if first != second:
                    self.assertEqual(sum(o.index(first) < o.index(second) for o in orders), 5)

    def test_steady_batch_warmup_is_verified_but_excluded(self):
        results = [{"verified": False}] + [{"verified": True} for _ in range(5)]
        with patch.object(wan, "request", side_effect=results) as requests:
            batch = wan.steady_batch(None, None, 1234, {wan.BULK: "", wan.LONG_BULK: ""}, "download")
        self.assertFalse(batch["verified"])
        self.assertEqual(len(batch["transfers"]), 5)
        self.assertEqual([call.args[3] for call in requests.call_args_list], [wan.BULK] + [wan.LONG_BULK] * 5)

    def test_pair_by_round_and_reject_incomplete_pairs(self):
        controls = {1: 10, 2: 100, 3: 1000}
        result = tls_stats.paired({2: 80, 1: 12, 3: 900}, controls)
        self.assertAlmostEqual(result["changePct"], -10)
        self.assertEqual(result["wins"], 1)
        self.assertIsNone(result["intervalPct"])
        with self.assertRaises(ValueError):
            tls_stats.paired({1: 10}, controls)

    def test_exact_median_interval_and_outlier_resistance(self):
        self.assertIsNone(tls_stats.median_interval([1] * 5))
        interval = tls_stats.median_interval(list(range(10, 0, -1)))
        self.assertEqual((interval["low"], interval["high"]), (2, 9))
        self.assertAlmostEqual(interval["coverage"], 1 - 22 / 1024)
        spread = tls_stats.spread([1, 100, 100, 101, 102])
        self.assertEqual(spread["median"], 100)
        self.assertEqual(spread["mad"], 1)
        self.assertEqual(spread["relativeIqrPct"], 1)

    def test_leave_one_out_reports_sign_flip_including_even_round_counts(self):
        result = tls_stats.paired({1: 70, 2: 110, 3: 90, 4: 150}, dict.fromkeys(range(1, 5), 100))
        self.assertAlmostEqual(result["leaveOneOutPct"]["low"], -10)
        self.assertAlmostEqual(result["leaveOneOutPct"]["high"], 10)
        self.assertIsNone(tls_stats.paired({1: 1}, {1: 1})["leaveOneOutPct"])

    @staticmethod
    def run_data(names=("candidate", "baseline"), rounds=2):
        def transfer(size, seconds):
            return {"seconds": seconds, "verified": True, "originReceived": True, "status": 200,
                    "error": None, "requestedBytes": size, "receivedBytes": size, "sha256": "a" * 64,
                    "tunnelReadyMs": 2, "originTlsReadyMs": 4, "ttfbMs": 5, "originFirstReadMs": 6,
                    "maxBodyReadGapMs": 2}

        batch = {"verified": True, "peerForwardedConnections": 6, "warmup": transfer(wan.BULK, 2),
                 "transfers": [transfer(wan.LONG_BULK, t) for t in (10, 1, 1, 1, 1)]}
        numbers = range(1, rounds + 1)
        return {"ok": True, "steadyRepeats": 5, "profiles": {"loopback": []}, "direction": "download",
                "rounds": rounds, "domainCount": 20000, "versions": dict.fromkeys(names, "1.0.0"),
                "platform": "win32", "arch": "AMD64",
                "enginesSha256": dict.fromkeys(names, "b" * 64),
                "expectedPayloadSha256": {str(n): "a" * 64 for n in (wan.BULK, wan.LONG_BULK)},
                "samples": [dict(batch, protocol="shadowsocks", network="loopback", round=r, engine=e)
                            for r in numbers for e in names],
                "directControls": [dict(batch, round=r, position=p) for r in numbers for p in ("before", "after")]}

    def test_summary_does_not_treat_repeats_as_independent_rounds(self):
        data = self.run_data()
        stats = tls_stats.summarize(data)["engines"]["candidate"]
        self.assertEqual(stats["mbps"]["n"], 2)
        self.assertAlmostEqual(stats["mbps"]["median"], 536.870912)
        self.assertAlmostEqual(stats["aggregateMbps"], 536.870912 * 5 / 14)
        self.assertAlmostEqual(stats["batchMbps"]["median"], stats["aggregateMbps"])
        self.assertAlmostEqual(stats["batchVsBaseline"]["changePct"], 0)
        self.assertEqual(stats["transferStdDevMs"]["firstMs"], 0)
        self.assertGreater(stats["transferStdDevMs"]["remainingMs"], 0)
        self.assertEqual(stats["withinIqrPct"]["median"], 0)
        self.assertIsNone(stats["vsBaseline"]["intervalPct"])
        with TemporaryDirectory() as temp:
            out = Path(temp)
            source = out / "download.json"
            source.write_text(json.dumps(data), encoding="utf-8-sig")
            tls_stats.make_report([source], out)
            self.assertIn("Billow 候选版 v1.0.0", (out / "report.md").read_text(encoding="utf-8"))
            csv = (out / "rounds.csv").read_text(encoding="utf-8-sig").splitlines()
            self.assertEqual(len(csv), 5)
            self.assertTrue(csv[2].startswith("download,1,2,baseline,1.0.0,"))
            with self.assertRaises(ValueError):
                tls_stats.make_report([source, source], out)
            other = out / "upload.json"
            other.write_text(json.dumps(dict(data, direction="upload", domainCount=0)), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "负载不一致"):
                tls_stats.make_report([source, other], out)
        with self.assertRaises(ValueError):
            tls_stats.summarize(dict(data, samples=data["samples"][:-1]))
        with self.assertRaises(ValueError):
            tls_stats.summarize(dict(data, samples=data["samples"] + [data["samples"][0]]))
        with self.assertRaises(ValueError):
            tls_stats.summarize(dict(data, directControls=data["directControls"][1:]))
        data["samples"][0]["transfers"][0]["sha256"] = "bad"
        with self.assertRaises(ValueError):
            tls_stats.summarize(data)

    def test_cpu_groups_disallow_overlaps_and_unavailable_cpus(self):
        for groups in (["1", "1", "2"], ["0,0", "1", "2"], ["0", "1", "3"]):
            with self.assertRaises(ValueError):
                wan.cpu_groups(groups, {0, 1, 2})
        with self.assertRaises(ValueError):
            tls_stats.cpu_description({"harness": [0], "peer": [1], "client": [1]})

    def test_affinity_restores_original_selection_even_on_failure(self):
        if sys.platform not in ("win32", "linux"):
            self.skipTest("CPU affinity unavailable")
        available = wan.allowed_cpus()
        with self.assertRaisesRegex(RuntimeError, "simulated"):
            with wan.affinity([min(available)]):
                self.assertEqual(wan.allowed_cpus(), {min(available)})
                raise RuntimeError("simulated failure")
        self.assertEqual(wan.allowed_cpus(), available)

    def test_noise_is_paired_by_round_in_percentage_points(self):
        a = {"byRound": {1: {"withinIqrPct": 30}, 2: {"withinIqrPct": 10}, 3: {"withinIqrPct": 70}}}
        b = {"byRound": {2: {"withinIqrPct": 15}, 1: {"withinIqrPct": 5}, 3: {"withinIqrPct": 50}}}
        result = tls_affinity.paired_noise(a, b)
        self.assertEqual(result["roundPoints"], [-25, 5, -20])
        self.assertEqual(result["improved"], 2)
        self.assertEqual(result["medianPoints"], -20)

    def test_collector_alternates_cpu_groups_and_preserves_previous_runs(self):
        with TemporaryDirectory() as temp:
            args = SimpleNamespace(out=Path(temp), rounds=2, cpu_groups=["6,7", "2,3", "4,5"],
                                   collect=["new", "old", "mihomo", "sing-box", "concord"])
            with patch.object(tls_affinity.subprocess, "run") as run, redirect_stderr(io.StringIO()):
                run.return_value.stdout = b"{}"
                raw = tls_affinity.collect(args)
                with self.assertRaises(FileExistsError):
                    tls_affinity.collect(args)
            self.assertEqual(len(list(raw.glob("*.json"))), 8)
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual(["--cpu-groups" in cmd for cmd in commands],
                             [False, True, False, True, True, False, True, False])
            self.assertEqual(commands[1][-3:], args.cpu_groups)
            self.assertEqual([cmd[cmd.index("--steady-offset") + 1] for cmd in commands], ["0"] * 4 + ["1"] * 4)

    def test_affinity_reports_require_complete_balanced_matching_runs(self):
        groups = wan.cpu_groups(["0", "1", "2"], {0, 1, 2})
        cases = list(tls_affinity.schedule(10))
        self.assertEqual(len(set(cases)), 40)
        self.assertEqual([arm for _, _, arm in cases[:8:2]], ["default", "default", "grouped", "grouped"])
        with TemporaryDirectory() as temp:
            raw = Path(temp)
            out = raw / "reports"
            for offset, direction, arm in cases:
                data = self.run_data(tls_stats.NAMES, 1)
                data.update(steadyOffset=offset, cpuGroups=groups if arm == "grouped" else {}, direction=direction)
                data["samples"] = wan.steady_order(data["samples"], offset)
                path = raw / tls_affinity.filename(offset, direction, arm)
                path.write_text(json.dumps(data), encoding="utf-8")
            tls_affinity.analyze(raw, out, 10, "v1.2.3")
            self.assertIn("FlClash v1.2.3", (out / "report.md").read_text(encoding="utf-8"))
            chart = (out / "rounds.html").read_text(encoding="utf-8")
            self.assertNotIn("/*MEASUREMENTS*/", chart)
            series = json.loads(chart.split("const data = ", 1)[1].splitlines()[0])
            self.assertEqual(len(series), 5)
            self.assertAlmostEqual(series["Billow 候选版 v1.0.0"]["upload"][1][9][0], 53.6870912)
            self.assertEqual(len((out / "grouped/rounds.csv").read_bytes().splitlines()), 101)
            with self.assertRaisesRegex(ValueError, "CPU 分组"):
                tls_stats.make_report([out / "default/upload.json", out / "grouped/download.json"], out)
            data["samples"].reverse()
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "顺序"):
                tls_affinity.merge(raw, 10)
            data["enginesSha256"]["candidate"] = "c" * 64
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "构建"):
                tls_affinity.merge(raw, 10)
            path.unlink()
            with self.assertRaisesRegex(ValueError, "缺失"):
                tls_affinity.merge(raw, 10)

    def test_diagnostics_balance_both_sizes_with_and_without_short_requests(self):
        expected = {(size, short) for size in (8 * wan.MIB, 64 * wan.MIB) for short in (False, True)}
        rounds = [wan.diagnostic_cases(i) for i in range(4)]
        for cases in [*rounds, *zip(*rounds)]:
            self.assertEqual(set(cases), expected)
        self.assertEqual(wan.diagnostic_cases(4), rounds[0])

    def test_peer_receipts_are_checked_per_transfer(self):
        bulk = {"verified": True}
        outcome = {"bulk": bulk, "short": []}
        wan.verify_transfer(outcome, 1)
        self.assertTrue(outcome["verified"])
        outcome["short"] = [{"verified": True} for _ in range(8)]
        wan.verify_transfer(outcome, 8)
        self.assertFalse(outcome["verified"])
        wan.verify_transfer(outcome, 9)
        self.assertTrue(outcome["verified"])
        outcome["short"][0]["verified"] = False
        wan.verify_transfer(outcome, 9)
        self.assertFalse(outcome["verified"])

    def test_direct_controls_have_no_proxy_and_require_successful_probes(self):
        def sample(*args, **kwargs):
            self.assertIsNone(args[2])
            self.assertIsNone(args[5])
            return {"bulk": {"verified": True}, "short": [{"verified": False}] if kwargs["concurrent"] else []}

        with patch.object(wan, "measure", side_effect=sample):
            controls = wan.direct_controls(None, None, {}, "upload", 2)
        self.assertEqual(len(controls), 8)
        self.assertEqual(sum(case["verified"] for case in controls), 4)
        self.assertTrue(all("peerForwardedConnections" not in case for case in controls))

    def test_diagnostics_require_unshaped_loopback(self):
        args = ["tls-wan.py", *([__file__] * 3), "--profiles", "local", "--diagnose-loopback"]
        with patch.object(sys, "argv", args), patch.object(wan, "run") as command, \
                redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
            wan.main()
        self.assertEqual(error.exception.code, 2)
        command.assert_not_called()

    def test_shaped_profiles_still_require_isolation(self):
        for profiles in (["local"], ["loopback", "loss"], ["outage"]):
            args = ["tls-wan.py", *([__file__] * 3), "--profiles", *profiles]
            with patch.object(sys, "argv", args), patch.object(sys, "platform", "win32"), \
                    patch.object(wan, "run") as command, redirect_stderr(io.StringIO()), \
                    self.assertRaises(SystemExit) as error:
                wan.main()
            self.assertEqual(error.exception.code, 2)
            command.assert_not_called()

    def test_sing_box_routes_encrypted_traffic_with_one_domain_array(self):
        node = {"server": "127.0.0.2", "port": 1234, "type": "ss",
                "cipher": "aes-256-gcm", "password": "test"}
        domains = [f"benchmark-{i}.invalid" for i in range(20000)]
        config = wan.sing_box_config(4321, node, domains)
        self.assertEqual(config["route"]["rules"], [{"domain": domains, "action": "reject"}])
        self.assertEqual(config["route"]["final"], config["outbounds"][0]["tag"])
        self.assertEqual(config["outbounds"][0]["method"], node["cipher"])
        self.assertEqual(wan.sing_box_config(4321, node, [])["route"]["rules"], [])

    def test_loopback_does_not_touch_network_settings(self):
        args = ["tls-wan.py", *([__file__] * 3), "--profiles", "loopback", "--rules", "20000"]
        with patch.object(sys, "argv", args), patch.object(wan, "run", return_value="v1.2.3") as command, \
                patch.object(wan.subprocess, "run"), patch.object(wan.ssl, "SSLContext"), \
                patch.object(wan.ssl, "create_default_context"), patch.object(wan, "measure_all"), \
                patch.object(wan, "ThreadingHTTPServer"), redirect_stdout(io.StringIO()) as result:
            wan.main()
        self.assertEqual(len(command.call_args_list), 3)
        self.assertTrue(all(args.args[1] in ("-v", "--version") for args in command.call_args_list))
        report = json.loads(result.getvalue())
        self.assertFalse(report["resetTcpMetricsBetweenTrials"])
        self.assertEqual(report["profiles"], {"loopback": []})
        self.assertEqual(report["domainCount"], 20000)
        self.assertNotIn("test_tls_wan", result.getvalue())


if __name__ == "__main__":
    unittest.main()
