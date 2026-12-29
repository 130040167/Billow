//! Stream-backed associations with one reader task per upstream. Addressed
//! UoT reuses a stream per proxy, plain VMess binds one per destination.

use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;
use tokio::sync::mpsc;

use super::{UdpConnections, UdpSlot};
use crate::outbound::udp::{spawn_uot_reader_with, UotEvent, UotKey, UotReader, UotWriter};

struct Entry {
    id: u64,
    proxy_id: u64,
    writer: UotWriter,
    abort: tokio::task::AbortHandle,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

type Event = (Arc<UotKey>, u64, UotEvent);

pub(super) struct UdpStreams {
    entries: LruCache<Arc<UotKey>, Entry>,
    next_id: u64,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
}

impl UdpStreams {
    pub(super) fn new(limit: usize) -> Box<Self> {
        let (tx, rx) = mpsc::channel(32);
        Box::new(Self {
            entries: LruCache::sparse(NonZeroUsize::new(limit).expect("validated session limit")),
            next_id: 0,
            tx,
            rx,
        })
    }

    /// A provider may replace a proxy definition without changing its name.
    pub(super) fn reusable(
        &mut self,
        key: &UotKey,
        proxy_id: u64,
        connections: &mut UdpConnections,
    ) -> bool {
        match self.entries.peek(key) {
            Some(entry) if entry.proxy_id == proxy_id => true,
            Some(_) => {
                self.remove(key, connections);
                false
            }
            None => false,
        }
    }

    pub(super) fn install(
        &mut self,
        key: UotKey,
        proxy_id: u64,
        reader: UotReader,
        writer: UotWriter,
        connections: &mut UdpConnections,
    ) {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        let key = Arc::new(key);
        let owner = key.clone();
        let abort =
            spawn_uot_reader_with(reader, (*key).clone(), id, self.tx.clone(), move |event| {
                (owner.clone(), id, event)
            });
        let entry = Entry {
            id,
            proxy_id,
            writer,
            abort,
        };
        if let Some((_, old)) = self.entries.push(key, entry) {
            connections.retire(UdpSlot::Uot(old.id));
        }
    }

    pub(super) fn writer(&mut self, key: &UotKey) -> (UdpSlot, &mut UotWriter) {
        let entry = self.entries.get_mut(key).expect("installed UDP stream");
        (UdpSlot::Uot(entry.id), &mut entry.writer)
    }

    pub(super) fn retire(&mut self, id: u64) {
        self.entries.retain(|_, entry| entry.id != id);
    }

    pub(super) fn remove(&mut self, key: &UotKey, connections: &mut UdpConnections) {
        if let Some(old) = self.entries.pop(key) {
            connections.retire(UdpSlot::Uot(old.id));
        }
    }

    pub(super) async fn recv(&mut self) -> (UdpSlot, UotEvent) {
        loop {
            let (key, id, event) = self.rx.recv().await.expect("table owns sender");
            // Aborting a reader cannot retract replies already in the queue.
            // Check its generation before refreshing or touching its successor.
            if self.entries.peek(&key).is_some_and(|entry| entry.id == id) {
                self.entries.promote(&key);
                return (UdpSlot::Uot(id), event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbound::udp::{split_addressed_uot, AddressedUotWriter};
    use crate::outbound::{BoxStream, Target};
    use std::time::Duration;
    use tokio::io::DuplexStream;

    fn key(port: u16) -> UotKey {
        UotKey {
            proxy: "relay".into(),
            target: Some(Target {
                host: "127.0.0.1".to_string(),
                port,
            }),
        }
    }

    fn open(
        table: &mut UdpStreams,
        connections: &mut UdpConnections,
        key: UotKey,
        proxy_id: u64,
    ) -> AddressedUotWriter<DuplexStream> {
        let (client, peer) = tokio::io::duplex(1024);
        let (reader, writer) = split_addressed_uot(Box::new(client) as BoxStream);
        table.install(
            key,
            proxy_id,
            UotReader::SsUot(reader),
            UotWriter::SsUot(writer),
            connections,
        );
        split_addressed_uot(peer).1
    }

    #[tokio::test]
    async fn replaced_reader_cannot_deliver_queued_data_or_close_its_successor() {
        let mut table = UdpStreams::new(2);
        let mut connections = UdpConnections::default();
        let key = key(53);
        let target = key.target.as_ref().unwrap();
        let mut first = open(&mut table, &mut connections, key.clone(), 1);
        first.send(target, b"old").await.unwrap();
        drop(first);
        tokio::time::timeout(Duration::from_secs(1), async {
            while table.rx.len() != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("old reply and EOF were queued");
        assert!(!table.reusable(&key, 2, &mut connections));
        let mut second = open(&mut table, &mut connections, key.clone(), 2);
        let expected = table.writer(&key).0;
        second.send(target, b"new").await.unwrap();
        let (slot, event) = tokio::time::timeout(Duration::from_secs(1), table.recv())
            .await
            .unwrap();
        assert_eq!(slot, expected);
        let UotEvent::Datagram { from, payload } = event else {
            panic!("unexpected EOF")
        };
        assert_eq!(from, *target);
        assert_eq!(payload, b"new");
        assert!(table.reusable(&key, 2, &mut connections));
    }

    #[tokio::test]
    async fn idle_stream_is_evicted_before_recently_read_or_written_destinations() {
        let mut table = UdpStreams::new(2);
        let mut connections = UdpConnections::default();
        let mut first = open(&mut table, &mut connections, key(1), 1);
        let _second = open(&mut table, &mut connections, key(2), 1);
        first.send(&key(1).target.unwrap(), b"reply").await.unwrap();
        let (slot, _) = tokio::time::timeout(Duration::from_secs(1), table.recv())
            .await
            .unwrap();
        let _third = open(&mut table, &mut connections, key(3), 1);
        assert_eq!(table.entries.len(), 2);
        assert!(!table.reusable(&key(2), 1, &mut connections));
        assert_eq!(table.writer(&key(1)).0, slot);
        let _fourth = open(&mut table, &mut connections, key(4), 1);
        assert!(!table.reusable(&key(3), 1, &mut connections));
        let UdpSlot::Uot(id) = slot else {
            unreachable!()
        };
        table.retire(id);
        assert!(!table.reusable(&key(1), 1, &mut connections));
        assert!(table.reusable(&key(4), 1, &mut connections));
    }
}
