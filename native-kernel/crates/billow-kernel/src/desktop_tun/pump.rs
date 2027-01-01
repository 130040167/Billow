//! Bidirectional IP packet pump between a TUN device and the userspace stack.
//!
//! A reader thread polls the device, hands each IP packet to
//! [`Tunnel::ingest`] and counts what it dropped. Single replies can go
//! directly to an idle device. A writer thread drains a
//! **bounded** queue fed by [`PacketSink::emit`], so a slow device drops
//! packets (counted) instead of growing memory (R3/R4). This is the same shape
//! Android's inherited-fd pump uses; both entries share it.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::device::{TunDevice, MAX_PACKET};
use crate::tunnel::{PacketSink, Tunnel};

/// Polling period for custom devices without a readiness event.
pub const POLL_TIMEOUT: Duration = Duration::from_millis(200);

/// Device-side counters in addition to the tunnel counters.
#[derive(Debug, Default)]
pub struct PumpCounters {
    reads: AtomicU64,
    written: AtomicU64,
    dropped: AtomicU64,
    read_errors: AtomicU64,
    write_errors: AtomicU64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PumpStats {
    pub reads: u64,
    pub written: u64,
    pub dropped: u64,
    pub read_errors: u64,
    pub write_errors: u64,
}

struct EgressQueue {
    packets: Mutex<EgressBuffer>,
    ready: Condvar,
    capacity: usize,
    data_limit: usize,
    low_water: usize,
    /// Total packets either queued, being written by the writer thread, or in
    /// flight on a direct single-packet write.
    queued: AtomicUsize,
    space_available: Arc<tokio::sync::Notify>,
}

struct EgressBuffer {
    ring: VecDeque<Vec<u8>>,
    closed: bool,
}

impl EgressQueue {
    fn new(capacity: usize, space_available: Arc<tokio::sync::Notify>) -> Self {
        let capacity = capacity.max(1);
        let (data_limit, low_water) = egress_watermarks(capacity);
        Self {
            packets: Mutex::new(EgressBuffer {
                ring: VecDeque::new(),
                closed: false,
            }),
            ready: Condvar::new(),
            capacity,
            data_limit,
            low_water,
            queued: AtomicUsize::new(0),
            space_available,
        }
    }

    fn close(&self) {
        let mut buffer = self.packets.lock().unwrap_or_else(|e| e.into_inner());
        if !buffer.closed {
            buffer.closed = true;
            self.ready.notify_one();
        }
    }

    fn push_one(&self, packet: Vec<u8>) -> bool {
        let mut buffer = self.packets.lock().unwrap_or_else(|e| e.into_inner());
        if buffer.closed || buffer.ring.len() >= self.capacity {
            return false;
        }
        let was_empty = buffer.ring.is_empty();
        buffer.ring.push_back(packet);
        if was_empty {
            self.ready.notify_one();
        }
        true
    }

    fn push_batch(&self, packets: &mut [Vec<u8>]) -> (usize, usize, usize) {
        let mut buffer = self.packets.lock().unwrap_or_else(|e| e.into_inner());
        if buffer.closed {
            return (0, 0, packets.len());
        }
        let was_empty = buffer.ring.is_empty();
        let mut accepted = 0;
        let mut bytes = 0;
        let mut dropped = 0;
        for packet in packets {
            if packet.is_empty() {
                continue;
            }
            if buffer.ring.len() < self.capacity {
                bytes += packet.len();
                buffer.ring.push_back(std::mem::take(packet));
                accepted += 1;
            } else {
                dropped += 1;
            }
        }
        if accepted > 0 {
            self.queued.fetch_add(accepted, Ordering::AcqRel);
            if was_empty {
                self.ready.notify_one();
            }
        }
        (accepted, bytes, dropped)
    }

    fn take_batch(&self, out: &mut Vec<Vec<u8>>, limit: usize) -> bool {
        let mut buffer = self.packets.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if !buffer.ring.is_empty() {
                let count = buffer.ring.len().min(limit);
                out.extend(buffer.ring.drain(..count));
                return true;
            }
            if buffer.closed {
                return false;
            }
            buffer = self.ready.wait(buffer).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn release_slot(&self) {
        let prev = self.queued.fetch_sub(1, Ordering::AcqRel);
        if prev == self.data_limit || prev == self.low_water + 1 {
            self.space_available.notify_waiters();
        }
    }
}

struct DeviceSink {
    stop: std::sync::Weak<Shutdown>,
    egress: Arc<EgressQueue>,
    counters: Arc<PumpCounters>,
}

fn egress_watermarks(capacity: usize) -> (usize, usize) {
    let capacity = capacity.max(1);
    let data_limit = if capacity <= 1 {
        1
    } else {
        capacity.saturating_sub((capacity / 8).clamp(1, 64)).max(1)
    };
    let low_water = data_limit / 2;
    (data_limit, low_water)
}

impl PacketSink for DeviceSink {
    fn emit_batch(&self, packets: &mut [Vec<u8>]) -> (usize, usize) {
        if let [single] = packets {
            let len = single.len();
            return if self.send_single(std::mem::take(single)) {
                (1, len)
            } else {
                (0, 0)
            };
        }
        // Keep bulk writes on the writer thread under one queue lock,
        // parallel with packet assembly.
        let (accepted, bytes, dropped) = self.egress.push_batch(packets);
        if dropped > 0 {
            self.counters.dropped.fetch_add(dropped as u64, Ordering::Relaxed);
        }
        (accepted, bytes)
    }

    fn emit(&self, packet: &[u8]) -> bool {
        if packet.is_empty() {
            return false;
        }
        let previous = self.egress.queued.fetch_add(1, Ordering::AcqRel);
        if previous == 0 {
            if let Some(stop) = self.stop.upgrade().filter(|stop| !stop.requested()) {
                match stop.device.try_write_packet(packet) {
                    Ok(true) => {
                        self.counters.written.fetch_add(1, Ordering::Relaxed);
                        self.release_single_slot();
                        return true;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        self.counters.write_errors.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(%error, "desktop TUN write failed; stopping the pump");
                        stop.signal(true);
                        self.release_single_slot();
                        return false;
                    }
                }
            }
        }
        if self.egress.push_one(packet.to_vec()) {
            true
        } else {
            self.release_single_slot();
            self.counters.dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
    }

    fn emit_owned(&self, packet: Vec<u8>) -> bool {
        self.send_single(packet)
    }

    fn available_data_slots(&self) -> usize {
        self.egress
            .data_limit
            .saturating_sub(self.egress.queued.load(Ordering::Acquire))
    }

    fn capacity_notify(&self) -> Option<Arc<tokio::sync::Notify>> {
        Some(self.egress.space_available.clone())
    }
}

impl DeviceSink {
    fn send_single(&self, packet: Vec<u8>) -> bool {
        if packet.is_empty() {
            return false;
        }
        let previous = self.egress.queued.fetch_add(1, Ordering::AcqRel);
        if previous == 0 {
            if let Some(stop) = self.stop.upgrade().filter(|stop| !stop.requested()) {
                match stop.device.try_write_packet(&packet) {
                    Ok(true) => {
                        self.counters.written.fetch_add(1, Ordering::Relaxed);
                        self.release_single_slot();
                        return true;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        self.counters.write_errors.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(%error, "desktop TUN write failed; stopping the pump");
                        stop.signal(true);
                        self.release_single_slot();
                        return false;
                    }
                }
            }
        }
        if self.egress.push_one(packet) {
            true
        } else {
            self.release_single_slot();
            self.counters.dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
    }

    fn release_single_slot(&self) {
        if self.egress.queued.fetch_sub(1, Ordering::AcqRel) == self.egress.data_limit {
            self.egress.space_available.notify_waiters();
        }
    }
}

/// A running reader/writer pair.
pub struct Pump {
    stop: Option<Arc<Shutdown>>,
    counters: Arc<PumpCounters>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
}

struct Shutdown {
    requested: AtomicBool,
    egress: Arc<EgressQueue>,
    space_available: Arc<tokio::sync::Notify>,
    device: Arc<dyn TunDevice>,
    on_failure: Option<Arc<tokio::sync::Notify>>,
}

impl Shutdown {
    fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    fn request(&self) {
        self.signal(false);
    }

    fn signal(&self, failed: bool) {
        if !self.requested.swap(true, Ordering::AcqRel) {
            self.egress.close();
            self.space_available.notify_waiters();
            self.device.interrupt_read();
            if failed {
                if let Some(notify) = &self.on_failure {
                    notify.notify_one();
                }
            }
        }
    }
}

impl Pump {
    /// Start the pump around `tunnel`. The device must stay alive for the
    /// returned pump (the caller owns the `Arc`).
    pub fn start(
        tunnel: Arc<Tunnel>,
        device: Arc<dyn TunDevice>,
        egress_queue: usize,
    ) -> Result<Pump, String> {
        Self::start_with_notification(tunnel, device, egress_queue, None)
    }

    pub(super) fn start_with_notification(
        tunnel: Arc<Tunnel>,
        device: Arc<dyn TunDevice>,
        egress_queue: usize,
        on_failure: Option<Arc<tokio::sync::Notify>>,
    ) -> Result<Pump, String> {
        let counters = Arc::new(PumpCounters::default());
        let space_available = Arc::new(tokio::sync::Notify::new());
        let egress = Arc::new(EgressQueue::new(egress_queue, space_available.clone()));
        let stop = Arc::new(Shutdown {
            requested: AtomicBool::new(false),
            egress: egress.clone(),
            space_available,
            device,
            on_failure,
        });
        let (start_reader, ready) = sync_channel(0);

        let reader = {
            let stop = stop.clone();
            let counters = counters.clone();
            let tunnel = tunnel.clone();
            std::thread::Builder::new()
                .name("billow-tun-read".to_string())
                .spawn(move || {
                    if ready.recv().is_ok() {
                        reader_loop(stop, counters, tunnel);
                    }
                })
        };
        let reader = match reader {
            Ok(handle) => handle,
            Err(error) => return Err(format!("desktop-tun: reader thread: {error}")),
        };
        let writer = {
            let stop = stop.clone();
            let counters = counters.clone();
            let egress = egress.clone();
            std::thread::Builder::new()
                .name("billow-tun-write".to_string())
                .spawn(move || writer_loop(stop, counters, egress))
        };
        let writer = match writer {
            Ok(handle) => handle,
            Err(error) => {
                drop(start_reader);
                let _ = reader.join();
                return Err(format!("desktop-tun: writer thread: {error}"));
            }
        };
        tunnel.set_sink(Arc::new(DeviceSink {
            stop: Arc::downgrade(&stop),
            egress,
            counters: counters.clone(),
        }));
        let _ = start_reader.send(());
        Ok(Pump {
            stop: Some(stop),
            counters,
            reader: Some(reader),
            writer: Some(writer),
        })
    }

    pub fn stats(&self) -> PumpStats {
        let counters = &self.counters;
        PumpStats {
            reads: counters.reads.load(Ordering::Relaxed),
            written: counters.written.load(Ordering::Relaxed),
            dropped: counters.dropped.load(Ordering::Relaxed),
            read_errors: counters.read_errors.load(Ordering::Relaxed),
            write_errors: counters.write_errors.load(Ordering::Relaxed),
        }
    }

    /// False when a device read/write failed and the pump stopped itself.
    pub fn running(&self) -> bool {
        self.stop.as_ref().is_some_and(|stop| !stop.requested())
    }

    /// Join both threads. Idempotent; `Drop` calls it.
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.request();
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reader_loop(
    stop: Arc<Shutdown>,
    counters: Arc<PumpCounters>,
    tunnel: Arc<Tunnel>,
) {
    // Room for the utun header even on raw devices.
    let mut buffer = vec![0u8; MAX_PACKET + super::framing::UTUN_HEADER];
    let mut batch = crate::tunnel::IngressBatch::default();
    while !stop.requested() {
        let packet = stop.device.read_packet(&mut buffer);
        if !matches!(packet, Ok(Some(_))) {
            batch.flush();
        }
        let ready = match packet {
            Ok(Some(read)) => {
                counters.reads.fetch_add(1, Ordering::Relaxed);
                let _ = tunnel.ingest_ready(&buffer[..read], &mut batch);
                continue;
            }
            Ok(None) => stop.device.wait_readable(POLL_TIMEOUT),
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::TimedOut =>
            {
                stop.device.wait_readable(POLL_TIMEOUT)
            }
            Err(error) => Err(error),
        };
        if let Err(error) = ready {
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            counters.read_errors.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(%error, "desktop TUN read failed; stopping the pump");
            break;
        }
    }
    // A hard read error means the device is gone; the writer must not keep
    // draining packets into it.
    stop.signal(true);
}

fn writer_loop(
    stop: Arc<Shutdown>,
    counters: Arc<PumpCounters>,
    egress: Arc<EgressQueue>,
) {
    let mut batch = Vec::with_capacity(crate::tunnel::EGRESS_BATCH);
    while egress.take_batch(&mut batch, crate::tunnel::EGRESS_BATCH) {
        let mut written = 0u64;
        let mut dropped = 0u64;
        let mut failed = false;
        for packet in batch.drain(..) {
            if stop.requested() {
                egress.release_slot();
                failed = true;
                continue;
            }
            // Keep the slot until the write completes so an immediate reply
            // cannot overtake the last queued packet.
            let result = stop.device.write_packet(&packet);
            egress.release_slot();
            match result {
                Ok(()) => written += 1,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::TimedOut =>
                {
                    // A full device ring is a counted drop, not a dead device.
                    dropped += 1;
                }
                Err(error) => {
                    counters.write_errors.fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(%error, "desktop TUN write failed; stopping the pump");
                    stop.signal(true);
                    failed = true;
                }
            }
        }
        if written > 0 {
            counters.written.fetch_add(written, Ordering::Relaxed);
        }
        if dropped > 0 {
            counters.dropped.fetch_add(dropped, Ordering::Relaxed);
        }
        if failed || stop.requested() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDevice;

    impl TunDevice for TestDevice {
        fn name(&self) -> &str {
            "test"
        }

        fn read_packet(&self, _: &mut [u8]) -> io::Result<Option<usize>> {
            Ok(None)
        }

        fn try_write_packet(&self, packet: &[u8]) -> io::Result<bool> {
            match packet[0] {
                0 => Ok(false),
                1 => Ok(true),
                _ => Err(io::ErrorKind::BrokenPipe.into()),
            }
        }

        fn write_packet(&self, _: &[u8]) -> io::Result<()> {
            panic!("only the writer thread may wait for space")
        }
    }

    #[test]
    fn immediate_writes_respect_backlog_capacity_and_device_failure() {
        let space_available = Arc::new(tokio::sync::Notify::new());
        let egress = Arc::new(EgressQueue::new(2, space_available.clone()));
        let stop = Arc::new(Shutdown {
            requested: AtomicBool::new(false),
            egress: egress.clone(),
            space_available,
            device: Arc::new(TestDevice),
            on_failure: None,
        });
        let sink = DeviceSink {
            stop: Arc::downgrade(&stop),
            egress: egress.clone(),
            counters: Arc::default(),
        };
        assert!(sink.emit(&[1]));
        assert_eq!(sink.counters.written.load(Ordering::Relaxed), 1);
        assert_eq!(sink.available_data_slots(), 1);
        assert!(egress.packets.lock().unwrap().ring.is_empty());
        assert!(sink.emit(&[0]));
        assert_eq!(sink.available_data_slots(), 0);
        assert!(sink.emit(&[1]));
        assert!(!sink.emit(&[1]));
        assert_eq!(sink.counters.dropped.load(Ordering::Relaxed), 1);
        for value in [0, 1] {
            assert_eq!(egress.packets.lock().unwrap().ring.pop_front().unwrap(), [value]);
            egress.release_slot();
        }
        assert!(!sink.emit(&[2]));
        assert_eq!(sink.counters.write_errors.load(Ordering::Relaxed), 1);
        assert!(stop.requested());
        assert_eq!(sink.available_data_slots(), 1);
    }
}
