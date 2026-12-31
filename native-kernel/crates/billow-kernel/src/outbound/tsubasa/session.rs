// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! A single task owns both directions of a Tsubasa mux. The retransmission
//! queue retains plaintext stream records, never sealed packets. Every retry
//! gets a fresh path counter from Wire.
use super::{
    codec::{self, var, Frame, Packet},
    flow::{self, Flow, Input, Received, Tcp, CONN_WINDOW, STREAM_WINDOW},
    path::{Incoming, Link, Path},
    receive::Receiver,
    wire, Accepted, Stream, Target,
};
use crate::proxies::tsubasa::{Packets, Windows};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{self, Instant},
};

const MAX_STREAMS: usize = 1024;
const MAX_IN_FLIGHT: usize = 192;
const RETRY: Duration = Duration::from_millis(180);

const TICK: Duration = Duration::from_millis(20);

/// The quiet timer still observes dropped stream receivers, expired
/// fragments and vanished pool owners. New traffic restores the fast
/// cadence without extending a deadline already in progress.
struct Maintenance {
    timer: time::Interval,
    quiet_until: Option<Instant>,
}

impl Maintenance {
    fn new() -> Self {
        let mut timer = time::interval(TICK);
        timer.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        Self {
            timer,
            quiet_until: None,
        }
    }

    fn idle(&mut self, remaining: Duration, keep: Option<Duration>) {
        let delay = remaining
            .min(keep.unwrap_or(Duration::MAX))
            .min(Duration::from_secs(1));
        if delay > TICK {
            let deadline = Instant::now() + delay;
            self.timer.reset_at(deadline);
            self.quiet_until = Some(deadline);
        }
    }

    fn active(&mut self) {
        if let Some(deadline) = self.quiet_until.take() {
            self.timer.reset_at(deadline.min(Instant::now() + TICK));
        }
    }
}

struct Pending {
    frame: Vec<u8>,
    at: Instant,
    retries: u32,
}

struct Sender {
    number: u64,
    flight: BTreeMap<u64, Pending>,
    queue: VecDeque<Frame>,
    packets: Packets,
    stripe: Vec<Vec<u8>>,
    first: u64,
    since: Instant,
    path: usize,
    rate: u64,
    ready: Instant,
    line: Option<Arc<Mutex<Instant>>>,
}

impl Sender {
    fn new(packets: Packets, windows: Windows, line: Option<Arc<Mutex<Instant>>>) -> Self {
        let mut queue = VecDeque::new();
        if windows.connection != CONN_WINDOW || windows.stream != STREAM_WINDOW {
            queue.push_back(Frame::Windows(windows.stream, windows.connection));
        }
        Self {
            number: 0,
            flight: BTreeMap::new(),
            queue,
            packets,
            rate: windows.rate,
            line,
            ready: Instant::now(),
            stripe: Vec::new(),
            first: 0,
            since: Instant::now(),
            path: 0,
        }
    }

    fn ack(&mut self, next: u64) {
        if next <= self.number + 1 {
            while self
                .flight
                .first_key_value()
                .is_some_and(|(&n, _)| n < next)
            {
                self.flight.pop_first();
            }
        }
    }

    fn packet(&mut self, token: u32) -> Option<Vec<u8>> {
        let expired = !self.stripe.is_empty() && self.since.elapsed() >= Duration::from_millis(25);
        if expired && !self.packets.tail_repair && self.stripe.len() < 8 {
            self.stripe.clear();
        }
        let repair = !self.stripe.is_empty() && (self.stripe.len() == 8 || expired);
        if !repair && self.queue.is_empty() {
            return None;
        }
        self.number += 1;
        let mut body = Vec::new();
        var(&mut body, self.number);
        let mut base = self
            .flight
            .first_key_value()
            .map_or(self.number, |(&n, _)| n);
        if !self.stripe.is_empty() {
            base = base.min(self.first);
        }
        var(&mut body, self.number - base);
        if repair {
            let seed = rand::random();
            let data = wire::encode_repair(&self.stripe, seed, false);
            body.push(20);
            var(&mut body, self.first);
            var(&mut body, self.number - self.first - 1);
            var(&mut body, self.stripe.len() as u64);
            body.extend_from_slice(&seed.to_be_bytes());
            var(&mut body, data.len() as u64);
            body.extend(data);
            self.stripe.clear();
        } else {
            self.queue.pop_front()?.encode(&mut body);
            if self.packets.fec {
                if self.stripe.is_empty() {
                    self.since = Instant::now();
                    self.first = self.number;
                }
                body.push(11);
                var(&mut body, self.stripe.len() as u64);
                var(&mut body, self.number - self.first);
                self.stripe.push(body.clone());
            }
        }
        let frame = codec::stream(token, &body);
        self.flight.insert(
            self.number,
            Pending {
                frame: frame.clone(),
                at: Instant::now(),
                retries: 0,
            },
        );
        Some(frame)
    }

    fn next_path(&mut self, link: &Link) -> u8 {
        let path = self.path % link.carrier.count();
        self.path = self.path.wrapping_add(1);
        path as u8
    }

    fn charge(&mut self, size: usize) {
        if self.rate > 0 {
            let cost = Duration::from_secs_f64((size + 28) as f64 * 8.0 / self.rate as f64);
            let now = Instant::now();
            // One rate budget per listener. Each session reserves its next
            // send time under a short lock and waits outside the lock so
            // feedback and other sessions keep making progress.
            let advance = |ready: Instant| ready.max(now - Duration::from_millis(2)) + cost;
            if let Some(line) = &self.line {
                let mut next = line.lock().unwrap();
                *next = advance(*next);
                self.ready = *next;
            } else {
                self.ready = advance(self.ready);
            }
        }
    }

    async fn flush(&mut self, token: u32, link: &mut Link) -> io::Result<()> {
        while self.flight.len() < MAX_IN_FLIGHT && self.ready <= Instant::now() {
            let Some(data) = self.packet(token) else {
                break;
            };
            self.charge(data.len() + link.wire.overhead());
            link.send(self.next_path(link), data, false).await?;
        }
        Ok(())
    }

    async fn retry(&mut self, link: &mut Link) -> io::Result<()> {
        // Peers without the extended ACK bitmap only acknowledge a prefix.
        // Give a repaired gap time to advance that prefix before replaying
        // the rest of a full flight.
        let mut frames = Vec::new();
        for pending in self.flight.values_mut().take(12) {
            if pending.at.elapsed() < RETRY * (1 << pending.retries.min(3)) {
                continue;
            }
            if pending.retries >= 8 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "tsubasa stream ACK timeout",
                ));
            }
            pending.retries += 1;
            pending.at = Instant::now();
            frames.push(pending.frame.clone());
        }
        for data in frames {
            self.charge(data.len() + link.wire.overhead());
            link.send(self.next_path(link), data, false).await?;
        }
        Ok(())
    }
}

pub(super) struct Listener {
    pub sender: mpsc::Sender<Accepted>,
    pub line: Arc<Mutex<Instant>>,
    pub user: Option<String>,
}

pub(super) struct Session {
    link: Link,
    token: Option<u32>,
    listener: Option<Listener>,
    input: mpsc::Sender<Input>,
    flows: HashMap<u64, Flow>,
    retired: std::collections::BTreeSet<u64>,
    low_id: u64,
    early: HashMap<u64, Vec<Frame>>,
    early_count: usize,
    tx: Sender,
    windows: Windows,
    pub(super) send_budget: flow::SendBudget,
    rx: Receiver,
    encoder: super::datagram::Encoder,
    decoder: super::datagram::Decoder,
    early_packets: VecDeque<(u32, Frame)>,
    blocked: std::collections::BTreeSet<u64>,
    sent: u64,
    send_max: u64,
    peer_window: u64,
    received: u64,
    consumed: u64,
    advertised: u64,
    last_rx: Instant,
    last_live: Instant,
    keepalive: Duration,
    idle: Duration,
}

impl Session {
    pub fn new(
        link: Link,
        listener: Option<Listener>,
        input: mpsc::Sender<Input>,
        keepalive: Duration,
        idle: Duration,
        packets: Packets,
        windows: Windows,
    ) -> Self {
        let line = listener.as_ref().map(|l| l.line.clone());
        Self {
            token: listener.is_none().then(rand::random),
            link,
            listener,
            input,
            flows: HashMap::new(),
            retired: Default::default(),
            low_id: 0,
            early: HashMap::new(),
            early_count: 0,
            tx: Sender::new(packets, windows, line),
            windows,
            send_budget: flow::SendBudget::new(windows.send_buffer),
            rx: Receiver::default(),
            encoder: super::datagram::Encoder::new(packets),
            decoder: super::datagram::Decoder::new(packets),
            early_packets: VecDeque::new(),
            blocked: Default::default(),
            sent: 0,
            send_max: CONN_WINDOW,
            peer_window: STREAM_WINDOW,
            received: 0,
            consumed: 0,
            advertised: 0,
            last_rx: Instant::now(),
            last_live: Instant::now(),
            keepalive,
            idle,
        }
    }

    async fn input(&mut self, cmd: Input) -> io::Result<()> {
        match cmd {
            Input::Open(id, target, pipe) => {
                if self.flows.len() >= MAX_STREAMS {
                    return Ok(());
                }
                self.flows
                    .insert(id, Flow::new(pipe, self.peer_window, self.windows.stream));
                self.tx.queue.push_back(Frame::Open(id, target));
            }
            Input::Data(id, data, fin, permit) => {
                if let Some(flow) = self.flows.get_mut(&id) {
                    flow.pending.push_back((data, fin, permit));
                    self.blocked.insert(id);
                    self.resume();
                }
            }
            Input::Datagram(id, data) => {
                if self.flows.contains_key(&id) {
                    if self.link.wire.datagram_packets() {
                        let budget = self.link.mtu - self.link.wire.overhead();
                        let token = self.token.expect("UDP flow opened after token");
                        for packet in self.encoder.encode(token, id, &data, budget) {
                            let path = self.tx.next_path(&self.link);
                            self.link.send(path, packet, false).await?;
                        }
                    } else {
                        self.tx.queue.push_back(Frame::Datagram(id, data));
                    }
                }
            }
        }
        Ok(())
    }

    fn resume(&mut self) {
        self.blocked.retain(|id| {
            let Some(flow) = self.flows.get_mut(id) else {
                return false;
            };
            while self.tx.queue.len() < 128 {
                let Some(frame) = flow.send(*id, self.send_max.saturating_sub(self.sent)) else {
                    break;
                };
                if let Frame::Data(_, _, ref bytes, _) = frame {
                    self.sent += bytes.len() as u64;
                }
                self.tx.queue.push_back(frame);
            }
            !flow.pending.is_empty()
        });
        // Only streams with unsent data compete for space. Idle, read-only
        // and UDP associations do not reduce the TCP write allowance.
        self.send_budget.update(self.blocked.len());
    }

    fn forget(&mut self, id: u64, reset: bool) {
        if let Some(flow) = self.flows.remove(&id) {
            self.consumed += flow.high - flow.accounted;
            if reset {
                self.tx.queue.push_back(Frame::Reset(id, 1));
            }
        }
        if let Some(frames) = self.early.remove(&id) {
            self.early_count -= frames.len();
        }
        if self.listener.is_some() {
            self.retired.insert(id);
            if self.retired.len() > 4096 {
                self.low_id = self.retired.pop_first().unwrap();
            }
        }
        self.resume();
    }

    fn accept(&mut self, id: u64, address: &str, peer: SocketAddr) -> bool {
        let Some(listener) = &self.listener else {
            return false;
        };
        let destination = address.strip_prefix("udp:");
        if self.flows.len() >= MAX_STREAMS
            || destination.is_some() && !self.link.wire.supports_udp()
        {
            return false;
        }
        let Ok((host, port)) = crate::inbound::parse_authority(destination.unwrap_or(address))
        else {
            return false;
        };
        let target = Target { host, port };
        let max = super::payload_limit(self.link.mtu);
        let (stream, pipe) = if destination.is_some() {
            let limit = if self.link.wire.datagram_packets() {
                super::datagram::MAX_DATAGRAM
            } else {
                max
            };
            let (rx, tx, pipe) = flow::datagrams(id, target.clone(), self.input.clone(), limit);
            (Stream::Udp(rx, tx), pipe)
        } else {
            let (tcp, pipe) = Tcp::pair(id, self.input.clone(), max, &self.send_budget);
            (Stream::Tcp(Box::new(tcp)), pipe)
        };
        if listener
            .sender
            .try_send(Accepted {
                stream,
                target,
                peer,
                user: listener.user.clone(),
            })
            .is_err()
        {
            return false;
        }
        self.flows
            .insert(id, Flow::new(pipe, self.peer_window, self.windows.stream));
        true
    }

    fn frame(&mut self, frame: Frame, peer: SocketAddr) {
        match frame {
            Frame::Windows(stream, connection) if stream > 0 && connection > 0 => {
                for flow in self.flows.values_mut() {
                    if flow.send_limit == self.peer_window {
                        flow.send_limit = stream;
                    }
                }
                self.peer_window = stream;
                self.send_max = connection.max(self.sent);
                self.resume();
            }
            Frame::Credit(id, max) => {
                if id == 0 {
                    self.send_max = self.send_max.max(max);
                } else if let Some(flow) = self.flows.get_mut(&id) {
                    flow.send_limit = flow.send_limit.max(max);
                }
                self.resume();
            }
            Frame::Open(id, address) => {
                if self.listener.is_none()
                    || id & 1 == 0
                    || id >= 1 << 56
                    || id <= self.low_id
                    || self.retired.contains(&id)
                    || self.flows.contains_key(&id)
                {
                    return;
                }
                if self.accept(id, &address, peer) {
                    if let Some(frames) = self.early.remove(&id) {
                        self.early_count -= frames.len();
                        for f in frames {
                            self.frame(f, peer);
                        }
                    }
                } else {
                    self.tx.queue.push_back(Frame::Reset(id, 1));
                    self.forget(id, false);
                }
            }
            Frame::Reset(id, _) => self.forget(id, false),
            Frame::Data(id, ..) | Frame::Datagram(id, ..) if !self.flows.contains_key(&id) => {
                if self.listener.is_some()
                    && id > self.low_id
                    && !self.retired.contains(&id)
                    && self.early_count < 256
                {
                    self.early.entry(id).or_default().push(frame);
                    self.early_count += 1;
                }
            }
            Frame::Data(id, offset, data, fin) => {
                let remaining = (self.advertised + self.windows.connection.max(CONN_WINDOW))
                    .saturating_sub(self.received);
                let flow = self.flows.get_mut(&id).unwrap();
                match flow.receive(offset, data, fin, remaining) {
                    Ok(n) => self.received += n,
                    Err(_) => self.forget(id, true),
                }
            }
            Frame::Datagram(id, data) => {
                let flow = &self.flows[&id];
                if flow.pipe.udp {
                    let _ = flow.pipe.tx.try_send(Received::Data(data));
                }
            }
            _ => {}
        }
    }

    async fn stream(
        &mut self,
        token: u32,
        packet: Packet,
        path: u8,
        peer: SocketAddr,
    ) -> io::Result<()> {
        if self.token.is_none() && packet.base == 1 {
            self.token = Some(token);
            while let Some((to, frame)) = self.early_packets.pop_front() {
                if to == token {
                    self.frame(frame, peer);
                }
            }
        }
        if self.token != Some(token) {
            return Ok(());
        }
        if packet.gone {
            return Err(io::Error::other("tsubasa session retired"));
        }
        if let Some(next) = packet.ack {
            self.tx.ack(next);
        }
        if packet.number != 0 {
            for frame in self.rx.accept_on(packet, path).await? {
                self.frame(frame, peer);
            }
            self.link
                .send(path, codec::stream(token, &self.rx.report()), true)
                .await?;
        }
        Ok(())
    }

    fn datagrams(&mut self, peer: SocketAddr) {
        for (token, frame) in self.decoder.release() {
            if self.token == Some(token) {
                self.frame(frame, peer);
            } else if self.token.is_none() && self.early_packets.len() < 64 {
                self.early_packets.push_back((token, frame));
            }
        }
    }

    async fn receive(&mut self, (peer, data): Incoming) -> io::Result<()> {
        let Some((path, number, plain)) = self.link.wire.open(&data) else {
            return Ok(());
        };
        let Some((body, fields)) = codec::split(&plain) else {
            return Ok(());
        };
        self.last_rx = Instant::now();
        self.link.paths[path as usize]
            .get_or_insert_with(|| Path::new(peer))
            .observe(peer, number, data.len(), fields);
        let kind = plain[0] & 0x3f;
        match kind {
            codec::STREAM => {
                if let Some((token, packet)) = codec::read_stream(body) {
                    let answered = packet.number != 0;
                    self.stream(token, packet, path, peer).await?;
                    if answered {
                        return Ok(());
                    }
                }
            }
            1 | 2 | 7 | 8 if self.link.wire.datagram_packets() => {
                self.decoder.receive(kind, body);
                self.datagrams(peer);
            }
            3 if body.len() >= 2 && body[0] == 2 => {
                return Err(io::Error::other("tsubasa peer closed"))
            }
            4 => self.link.probes(path, body).await?,
            _ => {}
        }
        if plain[0] & 0x40 != 0 || kind == 3 || fields.first().is_some_and(|v| *v >= 16) {
            self.link.send(path, vec![0], true).await?;
        }
        Ok(())
    }

    /// Return whether application reads may free more credit before the next packet.
    fn credit(&mut self) -> bool {
        let mut pending = false;
        let mut closed = Vec::new();
        for (&id, flow) in &mut self.flows {
            if flow.abandoned() {
                closed.push((id, !flow.send_done));
                continue;
            }
            flow.deliver();
            let n = flow.consumed();
            // The connection may be full even when no individual stream
            // has crossed its update threshold.
            self.consumed += n - flow.accounted;
            flow.accounted = n;
            pending |= n < flow.high;
            if n - flow.credited >= self.windows.stream.min(self.windows.connection) / 8 {
                flow.credited = n;
                self.tx
                    .queue
                    .push_back(Frame::Credit(id, n + self.windows.stream));
            }
        }
        for (id, reset) in closed {
            self.forget(id, reset);
        }
        if self.consumed - self.advertised >= self.windows.connection / 8 {
            self.advertised = self.consumed;
            self.tx
                .queue
                .push_back(Frame::Credit(0, self.advertised + self.windows.connection));
        }
        pending
    }

    pub async fn run(
        mut self,
        mut commands: mpsc::Receiver<Input>,
        mut incoming: mpsc::Receiver<Incoming>,
    ) -> io::Result<()> {
        let mut maintenance = Maintenance::new();
        let mut keep = Instant::now();
        loop {
            tokio::select! {
                _ = time::sleep_until(self.tx.ready), if self.tx.rate > 0 && self.token.is_some()
                    && !self.tx.queue.is_empty() && self.tx.flight.len() < MAX_IN_FLIGHT => {}
                Some(cmd) = commands.recv(), if self.tx.queue.len() < 128 => {
                    maintenance.active();
                    self.input(cmd).await?;
                }
                packet = incoming.recv() => match packet {
                    Some(data) => {
                        maintenance.active();
                        self.receive(data).await?;
                    }
                    None => break,
                },
                _ = maintenance.timer.tick() => {
                    maintenance.quiet_until = None;
                    let pending_read = self.credit();
                    self.decoder.expire();
                    if let Some(path) = &self.link.paths[0] {
                        self.datagrams(path.peer);
                    }
                    for packet in self.encoder.flush() {
                        let path = self.tx.next_path(&self.link);
                        self.link.send(path, packet, false).await?;
                    }
                    if !self.flows.is_empty() { self.last_live = Instant::now(); }
                    if self.last_rx.elapsed() > self.idle || self.last_live.elapsed() > self.idle
                        || self.listener.is_none() && self.input.strong_count() == 1 && self.tx.flight.is_empty() {
                        break;
                    }
                    self.tx.retry(&mut self.link).await?;
                    if !self.keepalive.is_zero() && keep.elapsed() >= self.keepalive {
                        self.link.send(0, vec![0x43], true).await?;
                        keep = Instant::now();
                    }
                    if !pending_read && self.tx.flight.is_empty()
                        && self.tx.queue.is_empty() && self.tx.stripe.is_empty()
                        && !self.encoder.pending_flush() && !self.decoder.pending_release()
                    {
                        maintenance.idle(
                            self.idle.saturating_sub(self.last_rx.elapsed().max(self.last_live.elapsed())),
                            (!self.keepalive.is_zero()).then(|| self.keepalive.saturating_sub(keep.elapsed())),
                        );
                    }
                }
            }
            if !self.blocked.is_empty() {
                self.resume();
            }
            if self.tx.queue.len() > 4096 {
                return Err(io::Error::other("tsubasa send window exceeded"));
            }
            if let Some(token) = self.token {
                self.tx.flush(token, &mut self.link).await?;
            }
        }
        let _ = self.link.send(0, vec![3, 2, 0], false).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn quiet_sessions_follow_keepalive_and_resume_fast_ticks_on_traffic() {
        let mut timer = Maintenance::new();
        let start = timer.timer.tick().await;
        timer.idle(Duration::from_secs(120), None);
        assert_eq!(timer.timer.tick().await - start, Duration::from_secs(1));

        let now = Instant::now();
        timer.idle(Duration::from_secs(120), Some(Duration::from_millis(300)));
        assert_eq!(timer.timer.tick().await - now, Duration::from_millis(300));

        let now = Instant::now();
        timer.idle(Duration::from_secs(120), None);
        timer.active();
        time::advance(TICK / 2).await;
        timer.active();
        assert_eq!(timer.timer.tick().await - now, TICK);

        let now = Instant::now();
        timer.idle(Duration::from_millis(55), None);
        time::advance(Duration::from_millis(50)).await;
        timer.active();
        assert_eq!(timer.timer.tick().await - now, Duration::from_millis(55));
    }
}
