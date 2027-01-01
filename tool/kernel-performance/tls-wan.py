"""Compare long TLS-proxied transfers and simultaneous short HTTPS requests.

Run in a fresh Linux network namespace with only lo, for example with
sudo unshare -n python3 tls-wan.py CURRENT BASELINE MIHOMO > results.json.
The kernel arguments are standalone release binaries for the same host.
For unshaped local TLS only, use --profiles loopback (no namespace or tc).
"""

import argparse
import base64
import ctypes
import errno
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import itertools
import json
import os
from pathlib import Path
import platform
import random
import re
import socket
import ssl
import subprocess
import sys
import tempfile
from threading import Event, Thread
import time
import uuid

MIB = 1024 * 1024
BULK = 8 * MIB
LONG_BULK = 64 * MIB
STEADY_REPEATS = 5
SHORT = 1024
SHORT_WAVE_OFFSETS = (0, 0.7, 1.4, 2.1)
LOOPBACK_OFFSETS = (0, 0.01, 0.02, 0.03)
SHORT_REQUESTS_PER_WAVE = 2
UPLOAD_RESPONSE_TIMEOUT = 60
PEER_ADDRESS = "127.0.0.2"
PASSWORD = "local-anytls"
VLESS_ID = "9d0cb9d0-964f-4ef6-897d-6c6b3ccf9e68"
SHORT_ID = "0123456789abcdef"
PROFILES = {
    "local": ["delay", "1ms"],
    "high-rtt": ["delay", "100ms"],
    "loss": ["delay", "100ms", "20ms", "loss", "random", "0.2%"],
    "outage": ["delay", "100ms"],
}


class KernelExited(RuntimeError):
    pass


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def tcp_udp_port(address, reserved):
    # Mihomo binds both transports on mixed and SS ports, even for TCP tests.
    # Windows may issue consecutive UDP ports inside a whole range
    # excluded from TCP. Try distinct dynamic ports across that range.
    candidates = random.sample(range(49152, 65536), 32) if sys.platform == "win32" else [0] * 32
    for candidate in candidates:
        with socket.socket(type=socket.SOCK_DGRAM) as udp, socket.socket() as tcp:
            try:
                udp.bind((address, candidate))
                number = udp.getsockname()[1]
                if number in reserved:
                    continue
                tcp.bind((address, number))
            except OSError as error:
                if error.errno not in (errno.EADDRINUSE, errno.EACCES):
                    raise
                continue
            return number
    raise RuntimeError(f"unable to select a TCP and UDP port on {address}")


def mixed_ports(reserved):
    peer = tcp_udp_port("127.0.0.1", reserved)
    client = tcp_udp_port("127.0.0.1", reserved | {peer})
    return peer, client


def netem(band, condition):
    run("tc", "qdisc", "replace", "dev", "lo", "parent", f"1:{band}",
        "handle", f"{band}0:", "netem", "limit", "4096", *condition, "rate", "24mbit")


def shape(peer, profile):
    run("tc", "qdisc", "replace", "dev", "lo", "root", "handle", "1:",
        "prio", "bands", "3", "priomap", *(["0"] * 16))
    for band, port_field, address_field in [(2, "dst_port", "dst_ip"), (3, "src_port", "src_ip")]:
        netem(band, PROFILES[profile])
        run("tc", "filter", "add", "dev", "lo", "protocol", "ip",
            "parent", "1:", "pref", str(band), "flower", "ip_proto", "tcp",
            address_field, PEER_ADDRESS, port_field, str(peer), "flowid", f"1:{band}")


def counters():
    return [
        {key: row[key] for key in ("handle", "bytes", "packets", "drops", "backlog", "qlen")}
        for row in json.loads(run("tc", "-j", "-s", "qdisc", "show", "dev", "lo"))
        if row["kind"] == "netem"
    ]


def windows_affinity(mask=None):
    # Apply only to the benchmark process. A child inherits the mask at launch.
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    handle = ctypes.c_void_p(-1)
    if mask is not None and not kernel.SetProcessAffinityMask(handle, ctypes.c_size_t(mask)):
        raise ctypes.WinError(ctypes.get_last_error())
    actual, system = ctypes.c_size_t(), ctypes.c_size_t()
    if not kernel.GetProcessAffinityMask(handle, ctypes.byref(actual), ctypes.byref(system)):
        raise ctypes.WinError(ctypes.get_last_error())
    return actual.value


def allowed_cpus():
    if sys.platform == "win32":
        mask = windows_affinity()
        return {i for i in range(mask.bit_length()) if mask & (1 << i)}
    if sys.platform == "linux":
        return os.sched_getaffinity(0)
    raise ValueError("CPU groups require Windows or Linux")


def cpu_groups(groups, available):
    result = {}
    used = set()
    for role, group in zip(("harness", "peer", "client"), groups, strict=True):
        ids = [int(i) for i in group.split(",")]
        if len(set(ids)) != len(ids) or used.intersection(ids) or not available.issuperset(ids):
            raise ValueError("CPU groups must be disjoint subsets of available CPUs")
        used.update(ids)
        result[role] = sorted(ids)
    return result


@contextmanager
def affinity(cpus):
    if not cpus:
        yield
        return
    previous = allowed_cpus()

    def apply(ids):
        if sys.platform == "win32":
            windows_affinity(sum(1 << i for i in ids))
        else:
            os.sched_setaffinity(0, ids)
        if allowed_cpus() != set(ids):
            raise RuntimeError("could not apply CPU affinity")

    try:
        apply(cpus)
        yield
    finally:
        apply(previous)


@contextmanager
def child(command, directory, name, ready_port, cpus=None):
    with (directory / (name + ".log")).open("w+") as log:
        with affinity(cpus):
            proc = subprocess.Popen(command, cwd=directory, stdout=log, stderr=log,
                                    stdin=subprocess.DEVNULL)
        try:
            for _ in range(60):
                if proc.poll() is not None:
                    break
                try:
                    with socket.create_connection(("127.0.0.1", ready_port), 0.2):
                        break
                except OSError:
                    time.sleep(0.05)
            else:
                raise RuntimeError(f"{name}: timed out waiting for {ready_port}")
            # Mihomo can bind the mixed port before resuming its tunnel.
            time.sleep(0.3)
            if proc.poll() is not None:
                log.seek(0)
                raise KernelExited(f"{name} exited {proc.returncode}: {log.read().strip()}")
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(3)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def write_config(work, config):
    path = work / "config.yaml"
    path.write_text(json.dumps(config))
    return str(path)


class Origin(BaseHTTPRequestHandler):
    def do_GET(self):
        size_text, token = self.path.strip("/").split("/")
        size = int(size_text)
        self.server.receipts.add(token)
        self.send_response(200)
        self.send_header("Content-Length", str(size))
        self.end_headers()
        try:
            self.wfile.write(memoryview(self.server.payload)[:size])
        except (ConnectionError, ssl.SSLError):
            pass

    def do_POST(self):
        size_text, token = self.path.strip("/").split("/")
        size = int(size_text)
        upload = self.server.uploads.get(token)
        if upload is None or self.headers.get("Content-Length") != size_text:
            self.send_error(400)
            return
        self.server.receipts.add(token)
        received = hashlib.sha256()
        last = time.monotonic()
        count = 0
        gap = 0
        try:
            while count < size:
                block = self.rfile.read(min(65536, size - count))
                if not block:
                    return
                now = time.monotonic()
                if count == 0:
                    upload["firstRead"] = now
                    upload["started"].set()
                gap = max(gap, now - last)
                last = now
                received.update(block)
                count += len(block)
                upload.update(receivedBytes=count, lastRead=now, maxBodyReadGapMs=gap * 1000)
            response = received.hexdigest().encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)
        except (ConnectionError, ssl.SSLError):
            pass

    def setup(self):
        self.request = self.server.tls.wrap_socket(self.request, server_side=True)
        self.connection = self.request
        super().setup()

    def log_message(self, *_args):
        pass


def request(origin, context, proxy, size, digest, started=None, upload=False):
    token = uuid.uuid4().hex
    address = f"127.0.0.1:{origin.server_port}"
    start = last = time.monotonic()
    count = 0
    received = hashlib.sha256()
    result = {"ttfbMs": None, "maxBodyReadGapMs": None, "status": None, "error": None}
    if upload:
        origin.uploads[token] = {"started": started, "receivedBytes": 0}
    try:
        port = origin.server_port if proxy is None else proxy
        with socket.create_connection(("127.0.0.1", port), timeout=12) as raw:
            if proxy is not None:
                result["proxyTcpReadyMs"] = (time.monotonic() - start) * 1000
                raw.sendall(f"CONNECT {address} HTTP/1.1\r\nHost: {address}\r\n\r\n".encode())
                with http.client.HTTPResponse(raw, method="CONNECT") as reply:
                    reply.begin()
                    if reply.status != 200:
                        raise OSError(f"HTTP CONNECT status {reply.status}")
                result["tunnelReadyMs"] = (time.monotonic() - start) * 1000
            with context.wrap_socket(raw, server_hostname="127.0.0.1") as tls:
                result["originTlsReadyMs"] = (time.monotonic() - start) * 1000
                method = "POST" if upload else "GET"
                length = f"Content-Length: {size}\r\n" if upload else ""
                tls.sendall(f"{method} /{size}/{token} HTTP/1.1\r\nHost: {address}\r\n"
                            f"{length}Connection: close\r\n\r\n".encode())
                if upload:
                    payload = memoryview(origin.payload)[:size]
                    for offset in range(0, size, 65536):
                        tls.sendall(payload[offset:offset + 65536])
                    result["uploadWrittenMs"] = (time.monotonic() - start) * 1000
                    # The proxy can still have queued bytes when the client
                    # finishes sending. The response waits for the origin hash.
                    tls.settimeout(UPLOAD_RESPONSE_TIMEOUT)
                with http.client.HTTPResponse(tls) as response:
                    response.begin()
                    last = time.monotonic()
                    result.update(ttfbMs=(last - start) * 1000, status=response.status)
                    if upload:
                        result["sha256"] = response.read(64).decode("ascii", errors="replace")
                    else:
                        max_gap = 0
                        while block := response.read(65536):
                            now = time.monotonic()
                            max_gap = max(max_gap, now - last)
                            last = now
                            received.update(block)
                            count += len(block)
                            if started:
                                started.set()
                        result["maxBodyReadGapMs"] = max_gap * 1000
    except (OSError, http.client.HTTPException) as exc:
        result["error"] = type(exc).__name__
        if not upload and result["status"] == 200 and isinstance(exc, http.client.IncompleteRead):
            received.update(exc.partial)
            count += len(exc.partial)
    if upload:
        receipt = origin.uploads.pop(token)
        count = receipt["receivedBytes"]
        delivered = result.get("sha256")
        result["maxBodyReadGapMs"] = receipt.get("maxBodyReadGapMs")
        first = receipt.get("firstRead")
        result["originFirstReadMs"] = (first - start) * 1000 if first is not None else None
        last_read = receipt.get("lastRead")
        result["originLastReadMs"] = (last_read - start) * 1000 if last_read is not None else None
    else:
        delivered = received.hexdigest()
    result.update(seconds=time.monotonic() - start, requestedBytes=size, receivedBytes=count,
                  sha256=delivered, originReceived=token in origin.receipts)
    result["verified"] = (result["error"] is None and result["status"] == 200 and size == count
                          and delivered == digest and result["originReceived"])
    return result


def resources(pid):
    if sys.platform == "win32":
        script = (f"$p = Get-Process -Id {pid} -ErrorAction Stop; "
                  "@{rssBytes=$p.WorkingSet64; peakRssBytes=$p.PeakWorkingSet64; "
                  "cpuSeconds=$p.TotalProcessorTime.TotalSeconds} | ConvertTo-Json -Compress")
        return json.loads(run("powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script))
    if sys.platform == "darwin":
        rss, cpu = run("ps", "-p", str(pid), "-o", "rss=", "-o", "time=").split()
        parts = reversed(cpu.replace("-", ":").split(":"))
        return {"rssBytes": int(rss) * 1024,
                "cpuSeconds": sum(float(part) * scale for part, scale in zip(parts, (1, 60, 3600, 86400)))}
    status = dict(line.split(":", 1) for line in Path(f"/proc/{pid}/status").read_text().splitlines())
    stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return {
        "rssBytes": int(status["VmRSS"].split()[0]) * 1024,
        "peakRssBytes": int(status["VmHWM"].split()[0]) * 1024,
        "cpuSeconds": (int(stat[11]) + int(stat[12])) / os.sysconf("SC_CLK_TCK"),
        "openFds": len(list(Path(f"/proc/{pid}/fd").iterdir())),
    }


def measure(origin, context, mixed_port, profile, digest, pid, direction, *, size=BULK, concurrent=True):
    first_body_read = Event()
    initial = resources(pid) if pid is not None else None
    shaped = profile != "loopback"
    offsets = (SHORT_WAVE_OFFSETS if shaped else LOOPBACK_OFFSETS) if concurrent else ()
    workers = 1 + len(offsets) * SHORT_REQUESTS_PER_WAVE
    with ThreadPoolExecutor(max_workers=workers) as pool:
        bulk = pool.submit(request, origin, context, mixed_port, size, digest[size],
                           first_body_read, upload=direction == "upload")
        while not bulk.done() and not first_body_read.wait(0.05):
            pass
        overlap = first_body_read.is_set() and not bulk.done()
        interrupted = profile == "outage" and overlap
        if interrupted:
            for band in (2, 3):
                netem(band, ["loss", "random", "100%"])
            time.sleep(1.2)
            for band in (2, 3):
                netem(band, PROFILES[profile])
        resumed = time.monotonic()
        launched = []
        short_queues = []
        # Keep the offered load on the same schedule when a request stalls.
        for offset in offsets:
            time.sleep(max(0, resumed + offset - time.monotonic()))
            if shaped:
                short_queues.append(counters())
            during_bulk = not bulk.done()
            elapsed = time.monotonic() - resumed
            for _ in range(SHORT_REQUESTS_PER_WAVE):
                future = pool.submit(request, origin, context, mixed_port, SHORT, digest[SHORT])
                launched.append((future, during_bulk, elapsed))
        short = [dict(future.result(), duringBulk=during_bulk, secondsFromRestore=elapsed)
                 for future, during_bulk, elapsed in launched]
        bulk_result = bulk.result()
    recovery = [row["secondsFromRestore"] + row["seconds"] for row in short if row["verified"]]
    for row in short:
        del row["secondsFromRestore"]
    time.sleep(0.5 if pid is not None else 0.1)
    return {"before": initial, "after": resources(pid) if pid is not None else None,
            "bulk": bulk_result, "short": short,
            "outageApplied": interrupted,
            "secondsToFirstSuccessAfterRestore": min(recovery) if interrupted and recovery else None,
            "shortWaveQueues": short_queues, "shapedTraffic": counters() if shaped else []}


def diagnostic_cases(round_no):
    # Balanced order across four rounds. Each case uses a fresh connection
    # to the same running client, after the standard 8 MiB measurement.
    cases = [(BULK, False), (BULK, True), (LONG_BULK, False), (LONG_BULK, True)]
    return [cases[(round_no + i) % 4] for i in (0, 1, 3, 2)]


def verify_transfer(outcome, forwarded):
    outcome["peerForwardedConnections"] = forwarded
    outcome["verified"] = (outcome["bulk"]["verified"]
                           and all(row["verified"] for row in outcome["short"])
                           and forwarded >= 1 + len(outcome["short"]))


def steady_order(engines, round_no):
    # Every adjacent pair of rounds uses opposite orders. Across 2*N
    # rounds every client occupies every slot twice.
    start = (round_no // 2) % len(engines)
    order = engines[start:] + engines[:start]
    return order[::-1] if round_no % 2 else order


def steady_batch(origin, context, mixed, digest, direction):
    def transfer(size):
        return request(origin, context, mixed, size, digest[size], Event(), upload=direction == "upload")

    # One warmup per client process. All timed requests have their own
    # CONNECT and TLS sessions and run sequentially without sample polling.
    warmup = transfer(BULK)
    transfers = [transfer(LONG_BULK) for _ in range(STEADY_REPEATS)]
    return {"warmup": warmup, "transfers": transfers,
            "verified": warmup["verified"] and all(t["verified"] for t in transfers)}


def direct_controls(origin, context, digest, direction, rounds):
    # Repeat the same schedule without CONNECT, the kernel or the encrypted peer.
    # Keep the origin TLS handshake, Python workers and content verification.
    controls = []
    for round_no in range(rounds):
        for size, concurrent in diagnostic_cases(round_no):
            case = measure(origin, context, None, "loopback", digest, None, direction,
                           size=size, concurrent=concurrent)
            case["verified"] = case["bulk"]["verified"] and all(row["verified"] for row in case["short"])
            controls.append(dict(case, round=round_no + 1))
    return controls


def endpoint_configs(peer_ports, cover, certificate, key):
    private = bytes([0x29]) * 32
    prefix = bytes.fromhex("302e020100300506032b656e04220420")
    public = subprocess.check_output(
        ["openssl", "pkey", "-inform", "DER", "-pubout", "-outform", "DER"],
        input=prefix + private)[-32:]

    def encode(raw):
        return base64.urlsafe_b64encode(raw).decode().rstrip("=")

    reality, anytls = (peer_ports[name] for name in ("reality-vision", "anytls"))
    server_reality = {"dest": f"127.0.0.1:{cover}", "private-key": encode(private),
                      "server-names": ["cover.test"], "short-id": [SHORT_ID]}
    client_reality = {"public-key": encode(public), "short-id": SHORT_ID}
    listeners = [
        {"name": "reality-peer", "type": "vless", "listen": PEER_ADDRESS, "port": reality,
         "users": [{"username": "test", "uuid": VLESS_ID, "flow": "xtls-rprx-vision"}],
         "reality-config": server_reality},
        {"name": "anytls-peer", "type": "anytls", "listen": PEER_ADDRESS, "port": anytls,
         "users": {"test": PASSWORD}, "certificate": certificate.read_text(),
         "private-key": key.read_text()},
    ]
    nodes = {
        "reality-vision": {"name": "node", "type": "vless", "server": PEER_ADDRESS, "port": reality,
                           "uuid": VLESS_ID, "flow": "xtls-rprx-vision", "tls": True,
                           "servername": "cover.test", "client-fingerprint": "chrome",
                           "reality-opts": client_reality},
        "anytls": {"name": "node", "type": "anytls", "server": PEER_ADDRESS, "port": anytls,
                   "password": PASSWORD, "sni": "localhost", "skip-cert-verify": True},
    }
    if "trojan-reality" in peer_ports:
        trojan = peer_ports["trojan-reality"]
        listeners.append({"name": "trojan-peer", "type": "trojan", "listen": PEER_ADDRESS, "port": trojan,
                          "users": [{"password": PASSWORD}], "reality-config": server_reality})
        nodes["trojan-reality"] = {"name": "node", "type": "trojan", "server": PEER_ADDRESS, "port": trojan,
                                  "password": PASSWORD, "sni": "cover.test", "client-fingerprint": "chrome",
                                  "reality-opts": client_reality}
    if "shadowsocks" in peer_ports:
        shadowsocks = peer_ports["shadowsocks"]
        cipher = {"cipher": "aes-256-gcm", "password": PASSWORD}
        listeners.append({"name": "shadowsocks-peer", "type": "shadowsocks", "listen": PEER_ADDRESS,
                          "port": shadowsocks, **cipher})
        nodes["shadowsocks"] = {"name": "node", "type": "ss", "server": PEER_ADDRESS,
                                 "port": shadowsocks, **cipher}
    return listeners, nodes


def sing_box_config(mixed, node, domains):
    outbound = {"tag": "node", "server": node["server"], "server_port": node["port"]}
    if node["type"] == "ss":
        outbound.update(type="shadowsocks", method=node["cipher"], password=node["password"])
    elif node["type"] == "anytls":
        outbound.update(type="anytls", password=node["password"],
                        tls={"enabled": True, "server_name": "localhost", "insecure": True})
    else:
        reality = node["reality-opts"]
        outbound.update(type=node["type"], tls={
            "enabled": True, "server_name": "cover.test",
            "utls": {"enabled": True, "fingerprint": "chrome"},
            "reality": {"enabled": True, "public_key": reality["public-key"], "short_id": SHORT_ID},
        })
        if node["type"] == "vless":
            outbound.update(uuid=node["uuid"], flow=node["flow"])
        else:
            outbound.update(password=node["password"])
    rules = [{"domain": domains, "action": "reject"}] if domains else []
    return {"inbounds": [{"type": "mixed", "listen": "127.0.0.1", "listen_port": mixed}],
            "outbounds": [outbound], "route": {"rules": rules, "final": "node"}}


def version(name, binary):
    flag = {"mihomo": "-v", "sing_box": "version"}.get(name, "--version")
    banner = run(binary, flag)
    match = re.search(r"\b[vV]?(\d+\.\d+\.\d+[\w.+-]*)", banner)
    if not match:
        raise RuntimeError(f"cannot identify {name} version")
    return match[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("candidate", "baseline", "mihomo"):
        parser.add_argument(name, type=lambda path: Path(path).resolve(strict=True))
    for name in ("--sing-box", "--concord"):
        parser.add_argument(name, type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--rules", type=int, default=0, help="exact domains before the final IP fallback")
    parser.add_argument("--outage-rounds", type=int, default=1)
    parser.add_argument("--profiles", nargs="+", choices=[*PROFILES, "loopback"], default=list(PROFILES))
    parser.add_argument("--protocols", nargs="+", choices=("reality-vision", "anytls", "trojan-reality", "shadowsocks"),
                        default=["reality-vision", "anytls"])
    parser.add_argument("--direction", choices=("download", "upload"), default="download")
    parser.add_argument("--diagnose-loopback", action="store_true",
                        help="repeat 8 and 64 MiB transfers with and without concurrent short requests")
    parser.add_argument("--steady-loopback", action="store_true",
                        help="warm up, then run five sequential 64 MiB transfers per client and round")
    parser.add_argument("--cpu-groups", nargs=3, metavar=("HARNESS", "PEER", "CLIENT"),
                        help="disjoint logical CPU lists for steady loopback, e.g. 6,7 2,3 4,5")
    parser.add_argument("--steady-offset", type=int, default=0, help="start at this zero-based rotation index")
    args = parser.parse_args()
    shaped = "loopback" not in args.profiles
    if args.diagnose_loopback and shaped:
        parser.error("--diagnose-loopback requires --profiles loopback")
    if args.steady_loopback and (shaped or args.diagnose_loopback or len(args.protocols) != 1):
        parser.error("--steady-loopback requires --profiles loopback and one --protocols value, without diagnostics")
    if args.steady_offset < 0 or ((args.cpu_groups or args.steady_offset) and not args.steady_loopback):
        parser.error("CPU groups and nonnegative rotation offsets require --steady-loopback")
    try:
        args.cpu_groups = cpu_groups(args.cpu_groups, allowed_cpus()) if args.cpu_groups else {}
    except ValueError as exc:
        parser.error(str(exc))
    if not shaped and args.profiles != ["loopback"]:
        parser.error("run loopback separately from Linux tc profiles")
    if shaped and (sys.platform != "linux"
            or [link["ifname"] for link in json.loads(run("ip", "-j", "link", "show"))] != ["lo"]
            or any(row["kind"] != "noqueue"
                   for row in json.loads(run("tc", "-j", "qdisc", "show", "dev", "lo")))):
        parser.error("use a fresh Linux network namespace with only an unshaped loopback interface")
    if args.rounds < 1 or args.outage_rounds < 1:
        parser.error("--rounds and --outage-rounds must be positive")
    if not 0 <= args.rules <= 100000:
        parser.error("--rules must be between 0 and 100000")
    if shaped:
        run("ip", "link", "set", "dev", "lo", "mtu", "1500", "up")
        # Separate the carrier and the origin for Mihomo's loopback detector.
        run("ip", "address", "add", f"{PEER_ADDRESS}/32", "dev", "lo")
        run("ethtool", "-K", "lo", "tso", "off", "gso", "off", "gro", "off")
    sizes = (SHORT, BULK, LONG_BULK) if args.diagnose_loopback or args.steady_loopback else (SHORT, BULK)
    payload = hashlib.shake_256(b"billow-wan-2026-12-04").digest(max(sizes))
    digest = {size: hashlib.sha256(payload[:size]).hexdigest() for size in sizes}
    engines = {name: getattr(args, name) for name in ("candidate", "baseline", "mihomo", "sing_box", "concord")
               if getattr(args, name)}
    versions = {name: version(name, binary) for name, binary in engines.items()}
    identity = {}
    for name, binary in engines.items():
        with binary.open("rb") as stream:
            identity[name] = hashlib.file_digest(stream, "sha256").hexdigest()
    rows, unsupported, controls = [], {}, []
    with tempfile.TemporaryDirectory(prefix="billow-tls-wan-") as tmp, ThreadingHTTPServer(
        ("127.0.0.1", 0), Origin
    ) as origin:
        work = Path(tmp)
        cert, key = work / "cert.pem", work / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                        "ec_paramgen_curve:P-256", "-keyout", str(key), "-out", str(cert),
                        "-nodes", "-days", "1", "-subj", "/CN=cover.test", "-addext",
                        "subjectAltName=DNS:localhost,DNS:cover.test,IP:127.0.0.1"],
                       stderr=subprocess.DEVNULL, check=True)
        origin.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        origin.tls.minimum_version = ssl.TLSVersion.TLSv1_3
        origin.tls.load_cert_chain(cert, key)
        origin.payload, origin.receipts, origin.uploads = payload, set(), {}
        context = ssl.create_default_context(cafile=str(cert))
        context.minimum_version = ssl.TLSVersion.TLSv1_3
        thread = Thread(target=origin.serve_forever, daemon=True)
        with affinity(args.cpu_groups.get("harness")):
            thread.start()
            try:
                measure_all(args, work, cert, key, origin, context, engines, digest, rows, unsupported, controls)
                if args.diagnose_loopback:
                    controls = direct_controls(origin, context, digest, args.direction, args.rounds)
            finally:
                origin.shutdown()
                thread.join()
    ok = all(row["verified"] and all(case["verified"] for case in row.get("diagnostics", [])) for row in rows)
    ok = ok and all(case["verified"] for case in controls)
    if args.steady_loopback:
        ok = ok and len(rows) == args.rounds * len(engines) and len(controls) == 2 * args.rounds
    print(json.dumps({"platform": sys.platform, "arch": platform.machine(), "enginesSha256": identity,
                      "cpuGroups": args.cpu_groups, "steadyOffset": args.steady_offset,
                      "rounds": args.rounds, "steadyRepeats": STEADY_REPEATS if args.steady_loopback else 0,
                      "versions": versions, "ok": ok, "domainCount": args.rules,
                      "expectedPayloadSha256": digest, "profiles": PROFILES if shaped else {"loopback": []},
                      "direction": args.direction, "resetTcpMetricsBetweenTrials": shaped,
                      "unsupportedByBaseline": unsupported, "directControls": controls, "samples": rows}, indent=2))
    if not ok:
        raise SystemExit(1)


def measure_all(args, work, cert, key, origin, context, engines, digest, rows, unsupported, controls):
    def config(mixed, level, rules, **extra):
        return {"mixed-port": mixed, "log-level": level, "rules": rules, **extra}

    ports = {name: port() for name in dict.fromkeys(("reality-vision", "anytls", *args.protocols))
             if name != "shadowsocks"}
    domains = [f"benchmark-{i}.invalid" for i in range(args.rules)]
    client_rules = [f"DOMAIN,{domain},REJECT" for domain in domains] + ["MATCH,node"]
    cover = port()
    reserved = {*ports.values(), cover, origin.server_port}
    peer_mixed, mixed = mixed_ports(reserved)
    if "shadowsocks" in args.protocols:
        ports["shadowsocks"] = tcp_udp_port(PEER_ADDRESS, reserved | {peer_mixed, mixed})
    endpoints, nodes = endpoint_configs(ports, cover, cert, key)
    peer_home = work / "peer"
    peer_home.mkdir()
    peer_config = write_config(peer_home, config(peer_mixed, "info", ["MATCH,DIRECT"],
                                                  listeners=endpoints))
    receipt = re.compile(rb"\[TCP\].* --> 127\.0\.0\.1:" + str(origin.server_port).encode() + rb"\b")
    with child(["openssl", "s_server", "-accept", f"127.0.0.1:{cover}", "-tls1_3",
                "-alpn", "h2,http/1.1", "-quiet", "-cert", cert, "-key", key],
               work, "cover", cover), child(
        [args.mihomo, "-d", peer_home, "-f", peer_config], peer_home, "peer", peer_mixed, args.cpu_groups.get("peer")
    ):
        if b"shadowsocks-peer listen err" in (peer_home / "peer.log").read_bytes():
            raise RuntimeError("Mihomo could not start its Shadowsocks listener")
        cases = ((profile, protocol, round_no)
                 for profile, protocol in itertools.product(args.profiles, args.protocols)
                 for round_no in range(args.outage_rounds if profile == "outage" else args.rounds))
        for profile, protocol, round_no in cases:
            order = [engine for engine in engines if engine != "baseline" or protocol not in unsupported]
            if args.steady_loopback:
                order = steady_order(order, round_no + args.steady_offset)
                controls.append(dict(steady_batch(origin, context, None, digest, args.direction),
                                     round=round_no + 1, position="before"))
            else:
                order = order[round_no % len(order):] + order[:round_no % len(order)]
            for engine in order:
                if engine == "baseline" and protocol in unsupported:
                    continue
                shaped = profile != "loopback"
                if shaped:
                    shape(ports[protocol], profile)
                try:
                    # All engines use the same peer addresses. Do not let the
                    # previous trial's TCP metrics seed the next engine's sockets.
                    if shaped:
                        run("ip", "tcp_metrics", "flush", "all")
                    with tempfile.TemporaryDirectory(dir=work) as temp:
                        home = Path(temp)
                        node = nodes[protocol]
                        settings = (sing_box_config(mixed, node, domains) if engine == "sing_box" else
                                    config(mixed, "silent", client_rules, proxies=[node]))
                        client_config = write_config(home, settings)
                        command = [engines[engine], *{
                            "mihomo": ["-d", home, "-f", client_config],
                            "sing_box": ["run", "-D", home, "-c", client_config],
                            "concord": ["run", "-d", home, "-c", client_config],
                        }.get(engine, [client_config])]
                        with (peer_home / "peer.log").open("rb") as log:
                            log.seek(0, os.SEEK_END)
                            with child(command, home, "client", mixed, args.cpu_groups.get("client")) as proc:
                                if args.steady_loopback:
                                    outcome = steady_batch(origin, context, mixed, digest, args.direction)
                                    forwarded = len(receipt.findall(log.read()))
                                    outcome["peerForwardedConnections"] = forwarded
                                    outcome["verified"] &= forwarded >= 1 + STEADY_REPEATS
                                    rows.append(dict(outcome, network=profile, protocol=protocol,
                                                     round=round_no + 1, engine=engine))
                                    print(profile, protocol, round_no + 1, engine, outcome["verified"],
                                          file=sys.stderr, flush=True)
                                    continue
                                outcome = measure(origin, context, mixed, profile, digest, proc.pid, args.direction)
                                verify_transfer(outcome, len(receipt.findall(log.read())))
                                if args.diagnose_loopback:
                                    outcome["diagnostics"] = []
                                    for size, concurrent in diagnostic_cases(round_no):
                                        extra = measure(origin, context, mixed, profile, digest, None, args.direction,
                                                        size=size, concurrent=concurrent)
                                        verify_transfer(extra, len(receipt.findall(log.read())))
                                        outcome["diagnostics"].append(extra)
                except KernelExited as error:
                    if engine != "baseline" or "[unsupported]" not in str(error):
                        raise
                    unsupported[protocol] = "unsupported"
                    print(protocol, engine, error, file=sys.stderr, flush=True)
                    continue
                finally:
                    if shaped:
                        run("tc", "qdisc", "del", "dev", "lo", "root")
                if shaped and (len(outcome["shapedTraffic"]) != 2 or not all(row["packets"] for row in outcome["shapedTraffic"])):
                    raise RuntimeError(f"{profile} {protocol} {engine}: no shaped traffic: "
                                       f"{outcome['shapedTraffic']}, {outcome['bulk']}")
                rows.append(dict(outcome, network=profile, protocol=protocol,
                                 round=round_no + 1, engine=engine))
                print(profile, protocol, round_no + 1, engine, outcome["bulk"]["verified"],
                      sum(row["verified"] for row in outcome["short"]), file=sys.stderr, flush=True)
            if args.steady_loopback:
                controls.append(dict(steady_batch(origin, context, None, digest, args.direction),
                                     round=round_no + 1, position="after"))


if __name__ == "__main__":
    main()
