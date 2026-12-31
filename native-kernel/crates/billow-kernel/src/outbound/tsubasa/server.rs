// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Classify datagrams by candidate session ID. Only authenticated packets
//! can update a path, open a stream or reach the engine.
use super::{
    path::{Carrier, Incoming, Link},
    session::{Listener, Session},
    wire::{Credentials, ServerHandshake},
    Accepted,
};
use crate::config::tsubasa::Listener as Options;
use std::{collections::HashMap, io, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{sync::mpsc, task::JoinSet};

struct Identity {
    name: Option<String>,
    credentials: Credentials,
    handshake: ServerHandshake,
}

pub(crate) struct Server {
    users: Vec<Identity>,
    opts: Arc<Options>,
    sessions: HashMap<u32, mpsc::Sender<Incoming>>,
    tasks: JoinSet<u32>,
    line: Arc<std::sync::Mutex<tokio::time::Instant>>,
    output: mpsc::Sender<Incoming>,
    accepted: mpsc::Sender<Accepted>,
    limit: usize,
}

impl Server {
    pub async fn new(
        opts: Arc<Options>,
        limit: usize,
        output: mpsc::Sender<Incoming>,
        accepted: mpsc::Sender<Accepted>,
    ) -> io::Result<Self> {
        let mut users = Vec::new();
        for (name, password) in &opts.credentials {
            let credentials = Credentials::derive(password.expose().to_owned()).await?;
            users.push(Identity {
                name: name.clone(),
                handshake: ServerHandshake::new(credentials.clone()),
                credentials,
            });
        }
        Ok(Self {
            opts,
            users,
            output,
            accepted,
            sessions: HashMap::new(),
            tasks: JoinSet::new(),
            line: Arc::new(std::sync::Mutex::new(tokio::time::Instant::now())),
            limit,
        })
    }

    pub fn receive(&mut self, from: SocketAddr, packet: &[u8]) {
        while let Some(result) = self.tasks.try_join_next() {
            if let Ok(id) = result {
                self.sessions.remove(&id);
            }
        }
        let Some(header) = packet.get(..4) else {
            return;
        };
        let raw = u32::from_be_bytes(header.try_into().unwrap());
        if let Some(tx) = self.sessions.get(&raw) {
            if let Ok(slot) = tx.try_reserve() {
                slot.send((from, packet.to_vec()));
            }
            return;
        }
        for user in &mut self.users {
            if let Some(tx) = user
                .credentials
                .obfs_id(packet)
                .and_then(|id| self.sessions.get(&id))
                .or_else(|| {
                    user.credentials
                        .quic_id(packet)
                        .and_then(|id| self.sessions.get(&id))
                })
            {
                if let Ok(slot) = tx.try_reserve() {
                    slot.send((from, packet.to_vec()));
                }
                return;
            }
            let Ok(Some((reply, wire))) =
                user.handshake
                    .receive_limited(from.ip(), packet, self.sessions.len() < self.limit)
            else {
                continue;
            };
            if let Some(wire) = wire {
                let id = wire.id();
                if self.sessions.contains_key(&id) {
                    return;
                }
                let (tx, incoming) = mpsc::channel(256);
                let (input, commands) = mpsc::channel(256);
                let link = Link::new(
                    wire,
                    Carrier::Server(self.output.clone()),
                    from,
                    self.opts.mtu,
                );
                let listener = Listener {
                    sender: self.accepted.clone(),
                    line: self.line.clone(),
                    user: user.name.clone(),
                };
                let session = Session::new(
                    link,
                    Some(listener),
                    input,
                    Duration::ZERO,
                    self.opts.idle,
                    self.opts.packets,
                    self.opts.windows,
                );
                self.sessions.insert(id, tx);
                self.tasks.spawn(async move {
                    if let Err(err) = session.run(commands, incoming).await {
                        tracing::debug!(%err, "Tsubasa inbound session closed");
                    }
                    id
                });
            }
            for response in reply {
                let _ = self.output.try_send((from, response));
            }
            break;
        }
    }
}
