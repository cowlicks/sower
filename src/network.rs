//! Finding peers, and replicating with them.

use std::{convert::Infallible, net::SocketAddr, time::Duration};

use anyhow::{Context, Result, bail};
use corestore::Corestore;
use futures::{StreamExt, stream::FuturesUnordered};
use hypercore_protocol::discovery_key;
use hyperswarm::{DhtConfig, JoinOpts, Swarm, Topic};
use tracing::{debug, warn};

use crate::file_key::FileKey;

/// How often to look for peers again while there are none. The swarm itself does so only every 10
/// minutes, which is long to wait for someone who starts sharing just after we first looked.
const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// Let peers find us.
    Share,
    /// Find peers, without being found.
    Download,
    /// Both.
    Seed,
}

impl Role {
    fn join_opts(self) -> JoinOpts {
        match self {
            Role::Share => JoinOpts::Server,
            Role::Download => JoinOpts::Client,
            Role::Seed => JoinOpts::Both,
        }
    }
}

pub(crate) struct Network {
    swarm: Swarm,
    topic: Topic,
    role: Role,
}

impl Network {
    pub(crate) async fn join(
        key: &FileKey,
        role: Role,
        bootstrap: Option<SocketAddr>,
    ) -> Result<Self> {
        let config = match bootstrap {
            Some(address) => DhtConfig::default().add_bootstrap_node(address),
            None => DhtConfig::default(),
        };
        let swarm = Swarm::new(config).await?;
        let bootstrapped = swarm.bootstrap().await;
        bootstrapped.context("could not reach the network that peers are found through")?;
        // A hash of the key, so that the network does not learn the key itself.
        let topic = Topic(discovery_key(&key.0));
        swarm.join(topic, role.join_opts());
        Ok(Self { swarm, topic, role })
    }

    /// Wait until the first round of announcing ourselves and looking for peers is done.
    pub(crate) async fn joined(&self) -> Result<()> {
        Ok(self.swarm.flush().await?)
    }

    /// Do `work` while replicating `store` with every peer found. Nothing happens on the network
    /// except during this.
    pub(crate) async fn replicate_during<T>(
        &self,
        store: &Corestore,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            result = work => result,
            result = self.replicate(store) => match result? {},
            never = self.keep_looking_for_peers() => match never {},
        }
    }

    async fn replicate(&self, store: &Corestore) -> Result<Infallible> {
        let mut connections = self.swarm.connections();
        let mut replications = FuturesUnordered::new();
        loop {
            tokio::select! {
                connection = connections.next() => match connection {
                    Some(Ok(event)) => {
                        debug!(peer = ?event.remote_public_key, "connected");
                        replications.push(store.replicate(event.connection));
                    }
                    Some(Err(error)) => warn!(%error, "a connection failed"),
                    None => bail!("the network stopped"),
                },
                // One peer going away is no concern of the others.
                Some(ended) = replications.next() => debug!(?ended, "disconnected"),
            }
        }
    }

    async fn keep_looking_for_peers(&self) -> Infallible {
        loop {
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
            if self.role != Role::Share && self.swarm.connections_count() == 0 {
                debug!("no peers, looking again");
                self.swarm.join(self.topic, self.role.join_opts());
            }
        }
    }
}
