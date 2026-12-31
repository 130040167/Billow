"""Measure VMess over Mekya or direct mKCP against a loopback-only Mihomo peer."""
import argparse
import asyncio
from contextlib import ExitStack, nullcontext
import hashlib
import json
import math
import os
from pathlib import Path
import secrets
import statistics
import subprocess
import sys
import tempfile
import time
import uuid

from kernel_process import IP, addresses, close, connect_tunnel, echo, exchange, measure, request, stop

PREFACE = b'PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n'


class FrameCounter:
    """Count requests on a transparent h2c relay, without parsing header values."""

    def __init__(self, port):
        self.port = port
        self.empty = 0
        self.upload = 0

    async def relay(self, reader, writer):
        try:
            upstream, sender = await asyncio.open_connection(IP, self.port)
        except ConnectionError:
            # A redial during shutdown can race with the peer exiting.
            # Pass the failure to the kernel instead of leaving a half-open relay.
            writer.close()
            return

        async def forward_requests():
            preface = await reader.readexactly(len(PREFACE))
            if preface != PREFACE:
                raise ValueError('expected cleartext HTTP/2')
            sender.write(preface)
            while True:
                header = await reader.readexactly(9)
                size = int.from_bytes(header[:3], 'big')
                if header[3] == 1:  # HEADERS. Empty polls also set END_STREAM.
                    if header[4] & 1:
                        self.empty += 1
                    else:
                        self.upload += 1
                sender.write(header)
                sender.write(await reader.readexactly(size))
                await sender.drain()

        async def forward_responses():
            while chunk := await upstream.read(65536):
                writer.write(chunk)
                await writer.drain()

        tasks = [asyncio.create_task(forward_requests()), asyncio.create_task(forward_responses())]
        try:
            await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for task in tasks:
                task.cancel()
            results = await asyncio.gather(*tasks, return_exceptions=True)
            sender.close()
            writer.close()
            for result in results:
                if isinstance(result, Exception) and not isinstance(result, (EOFError, ConnectionError)):
                    raise result


async def benchmark(binary, args, directory):
    proxy, controller, port, edge, target = addresses(5)
    counter = FrameCounter(port)
    accepted = asyncio.Queue()

    async def destination(reader, writer):
        accepted.put_nowait(writer)
        await echo(reader, writer)

    front = nullcontext() if args.mkcp else await asyncio.start_server(counter.relay, IP, edge)
    sink = await asyncio.start_server(destination, IP, target)
    async with front, sink:
        secret = secrets.token_hex()
        user = str(uuid.uuid4())
        peer_dir = directory / 'peer'
        peer_dir.mkdir()
        peer_file = peer_dir / 'config.yaml'
        listener = {'name': 'test', 'type': 'vmess', 'listen': IP, 'port': port,
                    'users': [{'username': 'test', 'uuid': user, 'alterId': 0}],
                    'mekya-config': {'enable': True, 'max-write-duration-ms': 20,
                                     'packet-writing-buffer': args.packet_buffer}}
        opts = {'url': f'http://{IP}/'}
        if args.interval is not None:
            opts['polling-interval-initial'] = args.interval
        node = {'name': 'local', 'type': 'vmess', 'server': IP, 'port': edge, 'uuid': user, 'alterId': 0,
                'cipher': 'auto', 'tls': False, 'network': 'mekya', 'mekya-opts': opts}
        origin = {'listeners': [listener], 'rules': ['MATCH,DIRECT'], 'log-level': 'silent', 'ipv6': False}
        if args.mkcp:
            settings = {'seed': secrets.token_hex(16), 'header': 'srtp'}
            del listener['mekya-config']
            listener['mkcp-config'] = dict(settings, enable=True)
            del node['mekya-opts']
            node.update({'network': 'mkcp', 'port': port, 'mkcp-opts': settings})
        peer_file.write_text(json.dumps(origin))
        config = directory / 'client.json'
        config.write_text(json.dumps({'proxies': [node], 'rules': ['MATCH,local'],
                                     'mixed-port': proxy, 'log-level': 'silent',
                                     'external-controller': f'{IP}:{controller}', 'secret': secret,
                                     'find-process-mode': 'off', 'ipv6': False}))
        with ExitStack() as stack:
            peer = subprocess.Popen([str(args.peer), '-d', str(peer_dir), '-f', str(peer_file)],
                                    cwd=peer_dir, stdout=subprocess.DEVNULL)
            stack.callback(stop, peer)
            proc = subprocess.Popen([str(binary), str(config)], cwd=directory, stdout=subprocess.DEVNULL)
            stack.callback(stop, proc)
            if not args.mkcp:
                stack.callback(front.close)
            for _ in range(200):
                if peer.poll() is not None or proc.poll() is not None:
                    raise RuntimeError('unexpected peer or kernel exit')
                try:
                    await request(controller, 'GET', '/version', secret)
                    if args.mkcp:
                        # A separate TCP listener can come up before the
                        # UDP listener. Verify the peer owns the actual port
                        # without sending an unauthenticated probe packet.
                        sockets = subprocess.run(
                            ['/usr/sbin/lsof', '-nP', '-a', '-p', str(peer.pid), '-iUDP', '-Fn'],
                            capture_output=True, text=True, timeout=3,
                        )
                        if f'n{IP}:{port}' not in sockets.stdout.splitlines():
                            await asyncio.sleep(.05)
                            continue
                    else:
                        _, probe = await asyncio.open_connection(IP, port)
                        await close(probe)
                    break
                except ConnectionRefusedError:
                    await asyncio.sleep(.05)
            else:
                raise TimeoutError('Mekya peer or kernel not ready')

            pair = await connect_tunnel(proxy, target)
            stack.callback(pair[1].close)
            await exchange(pair, b'ready')
            remote = await accepted.get()
            status = json.loads(await request(controller, 'GET', '/connections', secret))
            active = status['connections'] or []
            if len(active) != 1 or 'local' not in active[0]['chains'] or (not args.mkcp and not counter.upload):
                raise RuntimeError('expected one active session on the selected node')
            phases = {}

            async def phase(key, work):
                before = counter.empty, counter.upload
                result = await measure(proc.pid, work, args.seconds)
                result.update(polls=counter.empty - before[0], uploads=counter.upload - before[1])
                phases[key] = result

            async def push():
                data = os.urandom(128)
                remote.write(data)
                await remote.drain()
                if await pair[0].readexactly(len(data)) != data:
                    raise ValueError('mismatched server push')

            async def traffic():
                samples = []
                data = os.urandom(32768)
                for _ in range(args.echo_kib // 32):
                    start = time.monotonic()
                    await exchange(pair, data)
                    samples.append((time.monotonic() - start) * 1000)
                return {'echo_kib': args.echo_kib, 'p50_ms': statistics.median(samples),
                        'p95_ms': sorted(samples)[math.ceil(.95 * len(samples)) - 1],
                        'max_ms': max(samples)}

            await asyncio.sleep(.8)
            await phase('idle', lambda: asyncio.sleep(args.seconds))
            await phase('push', push)
            await phase('traffic', traffic)
            await asyncio.sleep(.8)
            await phase('quiet', lambda: asyncio.sleep(args.seconds))
            await phase('resume', lambda: exchange(pair, b'resume'))
            if args.push_trials:
                samples = []
                for i in range(args.push_trials):
                    await asyncio.sleep(.61 + .017 * (i % 13))
                    start = time.monotonic()
                    await asyncio.wait_for(push(), 10)
                    samples.append((time.monotonic() - start) * 1000)
                phases['push_trials'] = {'count': len(samples), 'p50_ms': statistics.median(samples),
                                         'p95_ms': sorted(samples)[math.ceil(.95 * len(samples)) - 1],
                                         'max_ms': max(samples)}
            await close(pair[1])
            return phases


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binaries', nargs='+', type=Path)
    parser.add_argument('--peer', type=Path, required=True)
    parser.add_argument('--seconds', type=int, default=8)
    parser.add_argument('--rounds', type=int, default=6)
    parser.add_argument('--mkcp', action='store_true', help='run direct UDP mKCP without the HTTP carrier')
    parser.add_argument('--echo-kib', type=int, default=512, help='total echo size in 32 KiB chunks')
    parser.add_argument('--push-trials', type=int, default=0, help='additional unsolicited server pushes')
    parser.add_argument('--interval', type=int, help='explicit polling-interval-initial in ms')
    parser.add_argument('--packet-buffer', type=int, default=0,
                        help='listener packet-writing-buffer, zero for an unbuffered peer')
    args = parser.parse_args()
    if sys.platform != 'darwin' or sys.version_info < (3, 11) or min(args.rounds, args.seconds) < 1:
        parser.error('requires macOS, Python 3.11+ and positive settings')
    if not 0 <= args.packet_buffer <= 65536:
        parser.error('--packet-buffer must be within 0..65536')
    if args.echo_kib <= 0 or args.echo_kib % 32:
        parser.error('--echo-kib must be a positive multiple of 32')
    if args.push_trials < 0 or (args.mkcp and (args.packet_buffer or args.interval is not None)):
        parser.error('use a nonnegative trial count and only set HTTP options for Mekya')
    args.peer = args.peer.resolve()
    peer_hash = hashlib.sha256(args.peer.read_bytes()).hexdigest()
    for n in range(args.rounds):
        for path in args.binaries[::1 if n % 2 == 0 else -1]:
            binary = path.resolve()
            with tempfile.TemporaryDirectory() as directory:
                phases = await asyncio.wait_for(benchmark(binary, args, Path(directory)),
                                                120 + 2 * args.seconds + 11 * args.push_trials)
                print(json.dumps({'binary': str(binary), 'round': n + 1, 'interval': args.interval,
                                  'packet_buffer': args.packet_buffer, 'mkcp': args.mkcp,
                                  'sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
                                  'peer_sha256': peer_hash, 'phases': phases}), flush=True)


if __name__ == '__main__':
    asyncio.run(main())
