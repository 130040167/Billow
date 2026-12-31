// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Carrier I/O is independent of the stream state machine. A dialer-proxy
//! uses the same PacketTransport as QUIC, including platform socket binding.
use super::{udp::PacketTransport, wire::Wire};
use std::{io, net::SocketAddr, time::Duration};
use tokio::{sync::mpsc, task::JoinSet, time::Instant};

pub(super) type Incoming = (SocketAddr, Vec<u8>);

pub(super) enum Carrier {
    Client {
        writers: Vec<mpsc::Sender<Vec<u8>>>,
        _tasks: JoinSet<()>,
    },
    Server(mpsc::Sender<Incoming>),
}

impl Carrier {
    pub fn connect(
        sockets: Vec<(PacketTransport, SocketAddr)>,
    ) -> (Self, mpsc::Receiver<Incoming>) {
        let (input, rx) = mpsc::channel(512);
        let mut writers = Vec::new();
        let mut tasks = JoinSet::new();
        for (mut socket, address) in sockets {
            let (tx, mut output) = mpsc::channel::<Vec<u8>>(256);
            writers.push(tx);
            let input = input.clone();
            tasks.spawn(async move {
                let mut scratch = vec![0; 65536];
                loop {
                    tokio::select! {
                        result = socket.recv(&mut scratch) => {
                            let Ok(n) = result else { break };
                            if let Ok(slot) = input.try_reserve() {
                                slot.send((address, scratch[..n].to_vec()));
                            }
                        }
                        packet = output.recv() => {
                            let Some(data) = packet else { break };
                            if socket.send(&data).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
        (
            Self::Client {
                writers,
                _tasks: tasks,
            },
            rx,
        )
    }

    pub fn count(&self) -> usize {
        match self {
            Self::Client { writers, .. } => writers.len(),
            Self::Server(_) => 1,
        }
    }

    pub async fn send(&self, path: u8, to: SocketAddr, data: Vec<u8>) -> io::Result<()> {
        match self {
            Self::Client { writers, .. } => {
                let tx = writers
                    .get(path as usize)
                    .ok_or_else(|| io::Error::other("unknown tsubasa path"))?;
                tx.send(data)
                    .await
                    .map_err(|_| io::Error::other("tsubasa carrier closed"))
            }
            Self::Server(socket) => socket
                .send((to, data))
                .await
                .map_err(|_| io::Error::other("tsubasa listener closed")),
        }
    }
}

pub(super) struct Path {
    pub peer: SocketAddr,
    pub last: Instant,
    high: u64,
    packets: u64,
    bytes: u64,
    seen: Vec<u8>,
}

impl Path {
    pub fn new(peer: SocketAddr) -> Self {
        Self {
            peer,
            last: Instant::now(),
            high: 0,
            packets: 0,
            bytes: 0,
            seen: Vec::new(),
        }
    }

    pub fn observe(&mut self, from: SocketAddr, number: u64, size: usize, mut fields: &[u8]) {
        if self.packets == 0 || number > self.high {
            self.last = Instant::now();
            self.high = number;
            self.peer = from;
        }
        self.packets += 1;
        self.bytes += size as u64;
        while let [tag, len, tail @ ..] = fields {
            let Some((data, rest)) = tail.split_at_checked(*len as usize) else {
                break;
            };
            if (16..=25).contains(tag) && data.len() >= 2 && self.seen.len() < 60 {
                self.seen.extend([*tag, data[0], data[1]]);
            }
            fields = rest;
        }
    }

    pub fn report(&mut self, path: u8, epoch: Instant, data: &mut Vec<u8>) {
        if self.packets == 0 {
            return;
        }
        data[0] |= 0x80;
        let start = data.len();
        data.extend([1, 37, path]);
        let counter = (u64::from(path | 128) << 56) | self.high;
        for v in [
            counter,
            self.packets,
            self.bytes,
            self.last.duration_since(epoch).as_micros() as u64,
        ] {
            data.extend_from_slice(&v.to_be_bytes());
        }
        let hold = self
            .last
            .elapsed()
            .min(Duration::from_secs(3600))
            .as_micros() as u32;
        data.extend_from_slice(&hold.to_be_bytes());
        if !self.seen.is_empty() {
            data.extend([2, self.seen.len() as u8]);
            data.append(&mut self.seen);
        }
        data.extend_from_slice(&((data.len() - start) as u16).to_be_bytes());
    }
}

pub(super) struct Link {
    pub wire: Wire,
    pub carrier: Carrier,
    pub paths: [Option<Path>; 16],
    pub mtu: usize,
    pub epoch: Instant,
}

impl Link {
    pub fn new(wire: Wire, carrier: Carrier, peer: SocketAddr, mtu: usize) -> Self {
        let mut paths = std::array::from_fn(|_| None);
        for item in &mut paths[..carrier.count()] {
            *item = Some(Path::new(peer));
        }
        Self {
            wire,
            carrier,
            paths,
            mtu,
            epoch: Instant::now(),
        }
    }

    pub async fn send(&mut self, path: u8, mut data: Vec<u8>, report: bool) -> io::Result<()> {
        let p = self.paths[path as usize]
            .as_mut()
            .ok_or_else(|| io::Error::other("missing tsubasa path"))?;
        if report && data.len() + self.wire.overhead() + 108 <= self.mtu {
            p.report(path, self.epoch, &mut data);
        }
        let packet = self.wire.seal(path, &data)?;
        self.carrier.send(path, p.peer, packet).await
    }

    pub async fn probes(&mut self, path: u8, request: &[u8]) -> io::Result<()> {
        let Some(header) = request.get(..5) else {
            return Ok(());
        };
        let mut budget = 64;
        for item in request[5..].chunks_exact(3).take(header[4] as usize) {
            let size = u16::from_be_bytes([item[0], item[1]]) as usize;
            if size > self.mtu || size < self.wire.overhead() + 7 {
                continue;
            }
            for _ in 0..item[2].min(budget) {
                let mut frame = vec![0; size - self.wire.overhead()];
                frame[0] = 5;
                frame[1..5].copy_from_slice(&header[..4]);
                frame[5..7].copy_from_slice(&item[..2]);
                self.send(path, frame, false).await?;
                budget -= 1;
            }
        }
        Ok(())
    }
}
