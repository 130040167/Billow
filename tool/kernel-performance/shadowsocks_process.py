"""Compare macOS Rust kernels through an isolated Mihomo Shadowsocks listener."""
import argparse
import asyncio
from contextlib import ExitStack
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

from kernel_process import IP, addresses, close, connect_tunnel, echo, exchange, measure, request, stop


def profiles(proxy, controller, port):
    # Use fresh loopback credentials. The probe never reads a subscription.
    shared = {'cipher': 'aes-128-gcm', 'password': secrets.token_hex(), 'udp': False}
    listener = dict(shared, name='in', type='shadowsocks', listen=IP, port=port,
                    **{'simple-obfs': {'enable': True, 'mode': 'http'}})
    origin = {'listeners': [listener], 'rules': ['MATCH,DIRECT'], 'log-level': 'silent', 'ipv6': False}
    proxies = [dict(shared, name=f'node-{n}', type='ss', server=IP, port=port,
                    plugin='obfs', **{'plugin-opts': {'mode': 'http', 'host': 'cover.invalid'}})
               for n in range(90)]
    groups = [{'name': 'route', 'type': 'select', 'proxies': [p['name'] for p in proxies]}]
    groups.extend({'name': f'select-{n}', 'type': 'select', 'proxies': ['route', 'REJECT']}
                  for n in range(20))
    rules = [f'DOMAIN-SUFFIX,unused-{n}.invalid,select-{n % 20}' for n in range(2876)]
    rules += [f'IP-CIDR,10.{n // 256}.{n % 256}.0/24,REJECT,no-resolve' for n in range(1188)]
    rules += [f'DOMAIN,extra-{n}.invalid,REJECT' for n in range(231)]
    rules.append('MATCH,select-0')
    client = {'mixed-port': proxy, 'log-level': 'silent', 'find-process-mode': 'off',
              'external-controller': f'{IP}:{controller}', 'secret': secrets.token_hex(),
              'ipv6': False, 'proxies': proxies, 'proxy-groups': groups, 'rules': rules}
    return client, origin


async def benchmark(binary, opts, directory, turn=None):
    proxy, controller, port = addresses(3)
    config, origin = profiles(proxy, controller, port)
    client_file = directory / 'bench.json'
    client_file.write_text(json.dumps(config))
    peer_dir = directory / 'peer'
    peer_dir.mkdir()
    peer_file = peer_dir / 'config.yaml'
    peer_file.write_text(json.dumps(origin))
    held = []
    phases = {}
    secret = config['secret']

    async def check(expected, node='node-0'):
        for _ in range(60):
            snapshot = json.loads(await request(controller, 'GET', '/connections', secret))
            entries = snapshot['connections'] or []
            if len(entries) == expected:
                if any(node not in entry['chains'] for entry in entries):
                    raise RuntimeError('traffic bypassed the expected Shadowsocks node')
                return
            await asyncio.sleep(.05)
        raise RuntimeError(f'expected {expected} connections, found {len(entries)}')

    async def short():
        async def one():
            start = time.monotonic()
            pair = await connect_tunnel(proxy, target)
            try:
                await exchange(pair, b'echo')
                return (time.monotonic() - start) * 1000
            finally:
                await close(pair[1])
        times = []
        for _ in range(12):
            times.extend(await asyncio.gather(*(one() for _ in range(24))))
        return {'count': len(times), 'p50_ms': statistics.median(times),
                'p95_ms': sorted(times)[math.ceil(len(times) * .95) - 1]}

    async def resume():
        async def timed(pair):
            start = time.monotonic()
            await exchange(pair, b'resume')
            return (time.monotonic() - start) * 1000
        times = []
        for i in range(0, len(held), 16):
            times.extend(await asyncio.gather(*(timed(p) for p in held[i:i + 16])))
        return {'count': len(times), 'p50_ms': statistics.median(times),
                'p95_ms': sorted(times)[math.ceil(len(times) * .95) - 1]}

    async def verify_nodes():
        for node in config['proxies']:
            await request(controller, 'PUT', '/proxies/route', secret, {'name': node['name']})
            pair = await connect_tunnel(proxy, target)
            try:
                await exchange(pair, node['name'].encode())
                await check(1, node['name'])
            finally:
                await close(pair[1])
            await check(0)
        return {'count': len(config['proxies'])}

    async def transfer():
        data = os.urandom(256 * 1024)
        for _ in range(4 * opts.mib):
            await exchange(held[0], data)
        return {'echo_mib': opts.mib}

    async def burst():
        data = os.urandom(65536)
        for n in range(0, len(held), 16):
            await asyncio.gather(*(exchange(pair, data) for pair in held[n:n + 16]))
        return {'count': len(held), 'bytes_each': len(data)}

    async def reloads():
        for n in range(opts.reloads):
            config['rules'][0] = f'DOMAIN,revision-{n}.invalid,REJECT'
            await request(controller, 'PUT', '/configs', secret, {'payload': json.dumps(config)})
            await exchange(held[0], n.to_bytes(4, 'big'))
        return {'count': opts.reloads}

    async def phase(name, op):
        phases[name] = await measure(proc.pid, op, opts.seconds)

    server = await asyncio.start_server(echo, IP, 0, backlog=512)
    async with server:
        target = server.sockets[0].getsockname()[1]
        with ExitStack() as stack:
            peer = subprocess.Popen([str(opts.peer), '-d', str(peer_dir), '-f', str(peer_file)],
                                    cwd=peer_dir, stdout=subprocess.DEVNULL)
            stack.callback(stop, peer)
            proc = subprocess.Popen([str(binary), str(client_file)], cwd=directory,
                                    stdout=subprocess.DEVNULL)
            stack.callback(stop, proc)
            for _ in range(200):
                if proc.poll() is not None or peer.poll() is not None:
                    raise RuntimeError('kernel or peer exited unexpectedly')
                try:
                    await request(controller, 'GET', '/version', secret)
                    _, writer = await asyncio.open_connection(IP, port)
                    await close(writer)
                    break
                except ConnectionRefusedError:
                    await asyncio.sleep(.05)
            else:
                raise TimeoutError('controller or Shadowsocks listener not ready')

            for i in range(opts.connections):
                pair = await connect_tunnel(proxy, target)
                held.append(pair)
                stack.callback(pair[1].close)
                await exchange(pair, i.to_bytes(4, 'big'))
            await check(len(held))
            await asyncio.sleep(1)
            if turn is None:
                await phase('idle', lambda: asyncio.sleep(opts.seconds))
                await phase('resume', resume)
                await phase('bulk', transfer)
                await phase('short', short)
                await phase('burst', burst)
                await phase('quiet', lambda: asyncio.sleep(opts.seconds))
                await phase('again', resume)
                await phase('reload', reloads)
            else:
                # Both kernels keep warm sessions. Only one at a time transfers
                # data. Reverse their order for every successive pair.
                index, barrier = turn
                samples = []
                for trial in range(opts.paired_transfers):
                    for side in (trial % 2, 1 - trial % 2):
                        await barrier.wait()
                        if side == index:
                            samples.append(await measure(proc.pid, transfer, opts.seconds))
                await barrier.wait()
                phases['paired_bulk'] = samples
            await check(len(held))
            for i, pair in enumerate(held):
                await exchange(pair, i.to_bytes(4, 'big'))
                await close(pair[1])
            await check(0)
            await phase('settled', lambda: asyncio.sleep(2))
            if opts.verify_nodes:
                await phase('verify_nodes', verify_nodes)
            return phases


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binaries', nargs='+', type=Path)
    parser.add_argument('--peer', required=True, type=Path)
    parser.add_argument('--verify-nodes', action='store_true',
                        help='individually select and verify all 90 nodes after measuring recovery')
    parser.add_argument('--paired-transfers', type=int,
                        help='only compare bulk transfers, alternating this many times per binary and round')
    for key, default in [('connections', 256), ('seconds', 12), ('mib', 64), ('reloads', 6), ('rounds', 6)]:
        parser.add_argument('--' + key, type=int, default=default)
    args = parser.parse_args()
    settings = {k: v for k, v in vars(args).items() if type(v) is int}
    if sys.platform != 'darwin' or sys.version_info < (3, 11) or min(settings.values()) < 1:
        parser.error('requires macOS, Python 3.11+ and positive settings')
    if args.paired_transfers and len(args.binaries) != 2:
        parser.error('--paired-transfers requires exactly two binaries')
    args.peer = args.peer.resolve()
    peer_hash = hashlib.sha256(args.peer.read_bytes()).hexdigest()

    async def run(path, number, turn=None):
        binary = path.resolve()
        with tempfile.TemporaryDirectory() as directory:
            phases = await asyncio.wait_for(benchmark(binary, args, Path(directory), turn),
                                            300 + 2 * args.seconds + 240 * (args.paired_transfers or 0))
            print(json.dumps({'binary': str(binary), 'round': number, 'settings': settings,
                              'verify_nodes': args.verify_nodes,
                              'sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
                              'peer_sha256': peer_hash, 'phases': phases}), flush=True)

    for n in range(args.rounds):
        paths = args.binaries[::1 if n % 2 == 0 else -1]
        if args.paired_transfers:
            barrier = asyncio.Barrier(2)
            async with asyncio.TaskGroup() as group:
                for index, path in enumerate(paths):
                    group.create_task(run(path, n + 1, (index, barrier)))
        else:
            for path in paths:
                await run(path, n + 1)


if __name__ == '__main__':
    asyncio.run(main())
