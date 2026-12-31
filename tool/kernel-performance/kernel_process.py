"""Loopback process measurements for two or more macOS Billow Rust CLIs."""
import argparse
import asyncio
from contextlib import ExitStack
import ctypes as c
import hashlib
import json
import math
import os
from pathlib import Path
import secrets
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time

IP = '127.0.0.1'
MIB = 1 << 20


def addresses(count):
    # Reserve all ports together so the OS cannot return the same port twice.
    with ExitStack() as stack:
        ports = []
        for _ in range(count):
            for attempt in range(20):
                tcp = stack.enter_context(socket.socket())
                udp = stack.enter_context(socket.socket(type=socket.SOCK_DGRAM))
                tcp.bind((IP, 0))
                try:
                    udp.bind(tcp.getsockname())
                except OSError:
                    if attempt == 19:
                        raise
                    continue
                ports.append(tcp.getsockname()[1])
                break
        return ports


class Echo(asyncio.DatagramProtocol):
    def connection_made(self, transport):
        self.transport = transport

    def datagram_received(self, data, addr):
        self.transport.sendto(data, addr)


def sample(pid):
    # macOS SDK sys/resource.h, struct rusage_info_v6 starts with a 16-byte UUID.
    lib = c.CDLL('/usr/lib/libproc.dylib', use_errno=True)
    fields = (c.c_uint64 * 128)()
    if lib.proc_pid_rusage(pid, 6, c.byref(fields)):
        raise OSError(c.get_errno(), 'proc_pid_rusage')
    scale = (c.c_uint32 * 2)()
    if c.CDLL(None).mach_timebase_info(c.byref(scale)):
        raise RuntimeError('mach_timebase_info failed')
    return {
        'cpu_ms': (fields[2] + fields[3]) * scale[0] / scale[1] / 1e6,
        'idle_wakeups': fields[4], 'interrupt_wakeups': fields[5],
        'rss_mib': fields[8] / MIB, 'footprint_mib': fields[9] / MIB,
        'peak_mib': fields[30] / MIB, 'instructions': fields[31],
        'energy_mj': fields[42] / 1e6,
    }


async def close(writer):
    writer.close()
    await writer.wait_closed()


async def echo(reader, writer):
    try:
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
    finally:
        await close(writer)


async def request(port, method, path, secret, obj=None):
    reader, writer = await asyncio.open_connection(IP, port)
    body = json.dumps(obj).encode() if obj else b''
    try:
        writer.write((f'{method} {path} HTTP/1.1\r\nHost: localhost\r\n'
                      f'Authorization: Bearer {secret}\r\nConnection: close\r\n'
                      f'Content-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n').encode() + body)
        response = await reader.read()
    finally:
        await close(writer)
    if response.split(None, 2)[1:2] not in ([b'200'], [b'204']):
        raise RuntimeError(response[:120])
    return response.split(b'\r\n\r\n', 1)[1]


async def measure(pid, op, seconds):
    before = sample(pid)
    start = time.monotonic()
    extra = await asyncio.wait_for(op(), max(120, seconds + 20))
    elapsed = time.monotonic() - start
    after = sample(pid)
    change = {k: round(v if k.endswith('_mib') else v - before[k], 4)
              for k, v in after.items()}
    return dict(seconds=round(elapsed, 5), **change, **(extra or {}))


async def connect_tunnel(proxy, target):
    reader, writer = await asyncio.open_connection(IP, proxy)
    try:
        writer.write(f'CONNECT {IP}:{target} HTTP/1.1\r\nHost: {IP}:{target}\r\n\r\n'.encode())
        header = await reader.readuntil(b'\r\n\r\n')
        if not header.startswith(b'HTTP/1.1 200'):
            raise RuntimeError(header)
        return reader, writer
    except BaseException:
        await close(writer)
        raise


async def exchange(pair, data):
    reader, writer = pair
    writer.write(data)
    await writer.drain()
    if await reader.readexactly(len(data)) != data:
        raise ValueError('echo mismatch')


def stop(proc):
    if proc.poll() is None:
        proc.send_signal(signal.SIGINT)
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


async def test(binary, opts, directory, record):
    proxy, controller, dns = addresses(3)
    secret = secrets.token_hex()
    rules = [f'DOMAIN,unused-{n}.invalid,REJECT' for n in range(opts.rules)]
    config = {
        'mixed-port': proxy, 'log-level': 'silent', 'find-process-mode': 'off',
        'external-controller': f'{IP}:{controller}', 'secret': secret,
        'hosts': {'sink.test': IP}, 'ipv6': False,
        'dns': {'enable': True, 'listen': f'{IP}:{dns}', 'use-hosts': True,
                'nameserver': ['127.0.0.1:1'], 'enhanced-mode': 'redir-host'},
        'rules': [*rules, 'MATCH,DIRECT'],
    }

    def profile():
        if not opts.yaml:
            return json.dumps(config)
        # Keep the nested settings identical and exercise the block sequence
        # used by YAML subscriptions. The generated rule strings are plain scalars.
        prefix = ''.join(f'{key}: {json.dumps(value)}\n'
                         for key, value in config.items() if key != 'rules')
        return prefix + 'rules:\n' + ''.join(f'- {rule}\n' for rule in config['rules'])

    config_path = directory / 'bench.yaml'
    config_path.write_text(profile())
    server = await asyncio.start_server(echo, IP, 0, backlog=512)
    target = server.sockets[0].getsockname()[1]
    proc = subprocess.Popen([str(binary), str(config_path)], cwd=directory,
                            stdout=subprocess.DEVNULL)
    results = {}

    async def phase(name, op):
        results[name] = await measure(proc.pid, op, opts.seconds)

    async def connect():
        return await connect_tunnel(proxy, target)

    async def short():
        async def once():
            start = time.monotonic()
            pair = await connect()
            try:
                await exchange(pair, b'checked echo')
                return (time.monotonic() - start) * 1000
            finally:
                await close(pair[1])
        times = []
        for _ in range(12):
            times.extend(await asyncio.gather(*(once() for _ in range(24))))
        return {'count': len(times), 'p50_ms': statistics.median(times),
                'p95_ms': sorted(times)[math.ceil(.95 * len(times)) - 1]}

    async def transfer():
        data = os.urandom(256 * 1024)
        for _ in range(opts.mib * 4):
            await exchange(held[0], data)
        return {'echo_mib': opts.mib}

    async def reloads():
        for n in range(opts.reloads):
            i = cycle * opts.reloads + n
            config['rules'][0] = f'DOMAIN,revision-{i}.invalid,REJECT'
            await request(controller, 'PUT', '/configs', secret, {'payload': profile()})
            await exchange(held[0], i.to_bytes(4, 'big'))
            if opts.hold_each_reload:
                held.append(await connect())
                await exchange(held[-1], i.to_bytes(4, 'big'))
        return {'count': opts.reloads, 'held': len(held)}

    async def resume():
        async def timed(pair):
            start = time.monotonic()
            await exchange(pair, b'idle resume')
            return (time.monotonic() - start) * 1000

        times = []
        for i in range(0, len(held), 16):
            times.extend(await asyncio.gather(*(timed(p) for p in held[i:i + 16])))
        return {'count': len(times), 'p50_ms': statistics.median(times),
                'p95_ms': sorted(times)[math.ceil(.95 * len(times)) - 1], 'max_ms': max(times)}

    async def datagrams():
        loop = asyncio.get_running_loop()
        transport, _ = await loop.create_datagram_endpoint(Echo, local_addr=(IP, 0))
        port = transport.get_extra_info('sockname')[1]
        header = bytes.fromhex('00000001') + socket.inet_aton(IP) + port.to_bytes(2, 'big')

        async def association(index):
            reader, writer = await asyncio.open_connection(IP, proxy)
            try:
                writer.write(bytes.fromhex('050100'))
                if await reader.readexactly(2) != bytes.fromhex('0500'):
                    raise RuntimeError('unexpected SOCKS authentication')
                writer.write(bytes.fromhex('05030001000000000000'))
                result = await reader.readexactly(10)
                if result[:4] != bytes.fromhex('05000001'):
                    raise RuntimeError('UDP association failed')
                relay = (socket.inet_ntoa(result[4:8]), int.from_bytes(result[8:], 'big'))
                if relay[0] != IP:
                    raise RuntimeError('expected a loopback relay')
                with socket.socket(type=socket.SOCK_DGRAM) as udp:
                    udp.setblocking(False)
                    udp.connect(relay)
                    for n in range(64):
                        packet = header + bytes([index, n]) + bytes(1198)
                        await loop.sock_sendall(udp, packet)
                        if await asyncio.wait_for(loop.sock_recv(udp, 4096), 3) != packet:
                            raise ValueError('SOCKS UDP echo mismatch')
            finally:
                await close(writer)

        try:
            await asyncio.gather(*(association(i) for i in range(16)))
        finally:
            transport.close()
        return {'count': 1024, 'payload': 1200}

    async def queries():
        loop = asyncio.get_running_loop()
        with socket.socket(type=socket.SOCK_DGRAM) as udp:
            udp.setblocking(False)
            udp.connect((IP, dns))
            for n in range(500):
                seq = n.to_bytes(2, 'big')
                packet = seq + bytes.fromhex('01000001000000000000') + b'\x04sink\x04test\0\0\x01\0\x01'
                await loop.sock_sendall(udp, packet)
                answer = await asyncio.wait_for(loop.sock_recv(udp, 4096), 2)
                if answer[:2] != seq or socket.inet_aton(IP) not in answer:
                    raise ValueError(f'DNS mismatch {answer.hex()}')
        return {'count': 500}

    async def check_connections(expected):
        for _ in range(40):
            snapshot = json.loads(await request(controller, 'GET', '/connections', secret))
            actual = len(snapshot['connections'] or [])
            if actual == expected:
                return
            await asyncio.sleep(.05)
        raise RuntimeError(f'expected {expected} connections, found {actual}')

    held = []
    try:
        for _ in range(200):
            if proc.poll() is not None:
                raise RuntimeError(f'kernel exited {proc.returncode}')
            try:
                await request(controller, 'GET', '/version', secret)
                break
            except ConnectionRefusedError:
                await asyncio.sleep(.05)
        else:
            raise TimeoutError('controller not ready')
        await asyncio.sleep(.6)
        await phase('empty', lambda: asyncio.sleep(opts.seconds))
        for n in range(opts.connections):
            pair = await asyncio.wait_for(connect(), 5)
            await exchange(pair, n.to_bytes(4, 'big'))
            held.append(pair)
        for cycle in range(opts.cycles):
            await check_connections(len(held))
            await asyncio.sleep(1)
            await phase('idle', lambda: asyncio.sleep(opts.seconds))
            await phase('resume', resume)
            await phase('bulk', transfer)
            if not opts.skip_short:
                await phase('short', short)
            await phase('udp', datagrams)
            await phase('dns', queries)
            await phase('reload', reloads)
            await check_connections(len(held))
            if cycle + 1 < opts.cycles:
                print(json.dumps(dict(record, cycle=cycle + 1, phases=results)), flush=True)
                results.clear()
        for n, pair in enumerate(held):
            await exchange(pair, n.to_bytes(4, 'big'))
            await close(pair[1])
        held.clear()
        await asyncio.sleep(1)
        await phase('settled', lambda: asyncio.sleep(opts.seconds))
        await check_connections(0)
        return results
    finally:
        for _, writer in held:
            writer.close()
        stop(proc)
        server.close()
        await server.wait_closed()


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binaries', type=Path, nargs='+')
    for key, default in [('seconds', 20), ('connections', 256), ('mib', 64), ('rules', 2000),
                         ('reloads', 10), ('rounds', 3), ('cycles', 1)]:
        parser.add_argument('--' + key, type=int, default=default)
    parser.add_argument('--hold-each-reload', action='store_true',
                        help='keep one more TCP connection open after every reload')
    parser.add_argument('--yaml', action='store_true',
                        help='use a YAML rule sequence instead of a JSON object')
    parser.add_argument('--skip-short', action='store_true',
                        help='omit the short-lived connection burst during rapid reload tests')
    args = parser.parse_args()
    if sys.platform != 'darwin' or sys.version_info < (3, 11) or any(
            v < 1 for v in vars(args).values() if type(v) is int):
        parser.error('requires macOS, Python 3.11+ and positive settings')
    for n in range(args.rounds):
        for path in args.binaries[::1 if n % 2 == 0 else -1]:
            with tempfile.TemporaryDirectory() as directory:
                binary = path.resolve()
                record = {'round': n + 1, 'binary': str(binary),
                          'sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
                          'settings': {k: v for k, v in vars(args).items() if k != 'binaries'}}
                timeout = args.seconds * (args.cycles + 2) + args.cycles * 300
                phases = await asyncio.wait_for(test(binary, args, Path(directory), record), timeout)
                print(json.dumps(dict(record, cycle=args.cycles, phases=phases)), flush=True)


if __name__ == '__main__':
    asyncio.run(main())
