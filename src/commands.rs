//! What `share`, `get` and `seed` do.
//!
//! A file is shared as the only one in a [`Hyperdrive`].

use std::{
    collections::BTreeMap,
    convert::Infallible,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    net::SocketAddr,
    path::{Component, Path},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use futures::{StreamExt, io::AllowStdIo};
use hyperblobs::{GetOptions, Hyperblobs, PutBlob};
use hypercore::{Hypercore, replication::UpdateOptions};
use hyperdrive::{Entry, Hyperdrive, PutOptions};
use tempfile::NamedTempFile;

use crate::{
    file_key::FileKey,
    network::{Network, Role},
    storage::{KeptFor, Storage},
    terminal::{Progress, Terminal, human_bytes, percent},
};

/// How often to look at the progress of downloads, ours and our peers'.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// How long a download stays connected once it is complete. Peers see how far we are by the blocks
/// we say we have, and nothing tells us when they have heard of the last ones.
const FAREWELL: Duration = Duration::from_secs(1);

pub(crate) async fn share(
    storage: &Storage,
    bootstrap: Option<SocketAddr>,
    path: &Path,
) -> Result<()> {
    let terminal = Terminal::new();
    let file = File::open(path).with_context(|| format!("could not open {path:?}"))?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "{path:?} is not a file");
    let name = path.file_name().and_then(|name| name.to_str());
    let name = name.with_context(|| format!("the name of {path:?} is not valid Unicode"))?;
    check_file_name(name)?;

    let open_store = storage.open_temporary().await?;
    let writable_drive = Hyperdrive::open_writable(&open_store.store).await?;
    let contents = AllowStdIo::new(ShowReadProgress {
        file,
        bytes_read: 0,
        progress: Progress::new(metadata.len()),
        last_shown: None,
        terminal: &terminal,
    });
    let options = PutOptions {
        executable: is_executable(&metadata),
        metadata: None,
    };
    writable_drive.put_reader(name, contents, &options).await?;
    // So that the same file always has the same key, which no one can then change.
    let drive = writable_drive.immutable_copy(&open_store.store).await?;
    let shared_file = SharedFile::find(&drive).await?;

    terminal.show_state("Connecting to the network...");
    let key = FileKey(drive.key());
    let network = Network::join(&key, Role::Share, bootstrap).await?;
    let sharing = async {
        network.joined().await?;
        terminal.print(&format!("Sharing {shared_file}. To get it, run:\n"));
        terminal.print(&format!("  sower get {key}\n"));
        // For a program that runs this. A person has just been shown it.
        if !io::stdout().is_terminal() {
            println!("{key}");
        }
        terminal.print("Press Ctrl-C to stop sharing.");
        match show_peers(&drive, &shared_file, &terminal).await? {}
    };
    network.replicate_during(&open_store.store, sharing).await
}

pub(crate) async fn get(
    storage: &Storage,
    bootstrap: Option<SocketAddr>,
    key: &FileKey,
    output_dir: &Path,
    keep_seeding: bool,
) -> Result<()> {
    ensure!(output_dir.is_dir(), "{output_dir:?} is not a folder");
    download(storage, bootstrap, key, Some(output_dir), keep_seeding).await
}

pub(crate) async fn seed(
    storage: &Storage,
    bootstrap: Option<SocketAddr>,
    key: &FileKey,
) -> Result<()> {
    download(storage, bootstrap, key, None, true).await
}

async fn download(
    storage: &Storage,
    bootstrap: Option<SocketAddr>,
    key: &FileKey,
    output_dir: Option<&Path>,
    keep_seeding: bool,
) -> Result<()> {
    let terminal = Terminal::new();
    let kept_for = if keep_seeding {
        KeptFor::Seeding
    } else {
        KeptFor::Resuming
    };
    let open_store = storage.open_kept(key, kept_for).await?;
    let drive = Hyperdrive::open(&open_store.store, &key.0).await?;

    terminal.show_state("Connecting to the network...");
    let role = if keep_seeding {
        Role::Seed
    } else {
        Role::Download
    };
    let network = Network::join(key, role, bootstrap).await?;
    let downloading = async {
        terminal.show_state("Looking for someone who shares this file...");
        if drive.db().core().info().length == 0 {
            let core = drive.db().core();
            core.update(UpdateOptions::default()).await?;
        }
        let shared_file = SharedFile::find(&drive).await?;
        let output_path = output_dir.map(|dir| dir.join(&shared_file.name));
        if let Some(path) = &output_path {
            // Saving checks again, but by then the file would have been downloaded for nothing.
            ensure!(!path.exists(), "{path:?} already exists");
        }

        terminal.print(&format!("Downloading {shared_file}"));
        let bytes_here = shared_file.bytes_here(drive.blobs().await?.core());
        if bytes_here > 0 {
            terminal.print(&format!("Already have {} of it", human_bytes(bytes_here)));
        }
        tokio::select! {
            result = drive.download(&shared_file.path) => result?,
            never = show_download(&drive, &shared_file, &terminal) => match never? {},
        }
        match &output_path {
            Some(path) => {
                save(&drive, &shared_file, path).await?;
                terminal.print(&format!("Saved {path:?}"));
            }
            None => terminal.print("Downloaded"),
        }

        if keep_seeding {
            terminal.print("Seeding. Press Ctrl-C to stop.");
            match show_peers(&drive, &shared_file, &terminal).await? {}
        }
        tokio::time::sleep(FAREWELL).await;
        Ok(())
    };
    network
        .replicate_during(&open_store.store, downloading)
        .await?;
    if let KeptFor::Resuming = kept_for {
        drop((drive, open_store));
        storage.delete_kept(key, kept_for)?;
    }
    Ok(())
}

/// The one file in a drive.
struct SharedFile {
    path: String,
    /// Checked by [`check_file_name`].
    name: String,
    executable: bool,
    blob: PutBlob,
}

impl std::fmt::Display for SharedFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // With `?`, as whoever shares the file chose its name, and it may have characters that do
        // things to the terminal.
        let size = human_bytes(self.blob.byte_length);
        write!(formatter, "{:?} ({size})", self.name)
    }
}

impl SharedFile {
    async fn find(drive: &Hyperdrive) -> Result<Self> {
        let mut entries = std::pin::pin!(drive.list("/").await?);
        let entry = entries.next().await.context("nothing is shared there")??;
        ensure!(
            entries.next().await.is_none(),
            "that is the key of a drive with several files, and sower only gets single ones"
        );
        Self::from_entry(entry)
    }

    fn from_entry(entry: Entry) -> Result<Self> {
        let blob = entry.blob.context("what is shared there is not a file")?;
        // Its size and blocks are not known without reading the map.
        ensure!(
            !blob.block_map,
            "that file is stored deduplicated, which sower does not support"
        );
        let name = entry.path.rsplit('/').next().unwrap_or_default().to_owned();
        check_file_name(&name)?;
        Ok(Self {
            path: entry.path,
            name,
            executable: entry.executable,
            blob,
        })
    }

    fn blocks(&self) -> std::ops::Range<u64> {
        self.blob.block_offset..self.blob.block_offset + self.blob.block_length
    }

    /// About how many of its bytes `blobs_core` has. All but its last block are the same size.
    fn bytes_here(&self, blobs_core: &Hypercore) -> u64 {
        let blocks_here = self.blocks().filter(|index| blobs_core.has(*index)).count();
        let total = self.blob.block_length.max(1);
        (u128::from(self.blob.byte_length) * blocks_here as u128 / u128::from(total)) as u64
    }
}

/// Whether `name` names a file in whichever folder it is put, rather than somewhere else. It may
/// come from someone else.
fn check_file_name(name: &str) -> Result<()> {
    let mut components = Path::new(name).components();
    let is_one_name = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(only)), None) if only == name
    );
    // A drive takes '\' for a '/', as does Windows.
    ensure!(
        is_one_name && !name.contains(['/', '\\', '\0']),
        "{name:?} cannot be the name of a shared file"
    );
    Ok(())
}

#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o100 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// A file in `dir` to write to, which is deleted unless given its name.
fn new_output_file(dir: &Path, executable: bool) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".sower-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // What any new file gets, less what the umask takes away. By default only the user can read
        // a temporary file.
        let mode = if executable { 0o777 } else { 0o666 };
        builder.permissions(std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = executable;
    builder.tempfile_in(dir)
}

/// Write the file to `path`, where it appears once complete. Never replaces a file.
async fn save(drive: &Hyperdrive, shared_file: &SharedFile, path: &Path) -> Result<()> {
    let dir = path.parent().expect("the path is of a file in a folder");
    let could_not_save = || format!("could not save {path:?}");
    let mut output = new_output_file(dir, shared_file.executable).with_context(could_not_save)?;
    let blobs = drive.blobs().await?;
    let mut chunks = std::pin::pin!(blobs.read_stream(&shared_file.blob, &GetOptions::default()));
    while let Some(chunk) = chunks.next().await {
        output.write_all(&chunk?).with_context(could_not_save)?;
    }
    output
        .persist_noclobber(path)
        .with_context(could_not_save)?;
    Ok(())
}

async fn show_download(
    drive: &Hyperdrive,
    shared_file: &SharedFile,
    terminal: &Terminal,
) -> Result<Infallible> {
    let core = drive.blobs().await?.core();
    let mut progress = Progress::new(shared_file.blob.byte_length);
    loop {
        let done_bytes = shared_file.bytes_here(core);
        let peers = match core.peer_count() {
            1 => "1 peer".into(),
            count => format!("{count} peers"),
        };
        let progress = progress.describe(done_bytes, Instant::now());
        terminal.show_state(&format!("{progress}, from {peers}"));
        tokio::time::sleep(PROGRESS_INTERVAL).await;
    }
}

/// A peer, as last shown.
struct ShownPeer {
    /// Counts from 1, unlike the ids it has in the core.
    number: usize,
    percent: u64,
}

/// Show which peers there are, and how much of the file each has.
async fn show_peers(
    drive: &Hyperdrive,
    shared_file: &SharedFile,
    terminal: &Terminal,
) -> Result<Infallible> {
    let blobs: &Hyperblobs = drive.blobs().await?;
    let mut shown_peers: BTreeMap<u64, ShownPeer> = BTreeMap::new();
    let mut peers_seen = 0;
    loop {
        let counts = blobs.core().peer_block_counts(shared_file.blocks());
        shown_peers.retain(|id, peer| {
            let is_here = counts.iter().any(|count| count.peer_id == *id);
            if !is_here && peer.percent == 100 {
                terminal.print(&format!("Peer {} left", peer.number));
            } else if !is_here {
                let ShownPeer { number, percent } = peer;
                terminal.print(&format!("Peer {number} left with {percent}% of the file"));
            }
            is_here
        });
        for count in counts {
            let peer = shown_peers.entry(count.peer_id).or_insert_with(|| {
                peers_seen += 1;
                terminal.print(&format!("Peer {peers_seen} connected"));
                ShownPeer {
                    number: peers_seen,
                    percent: 0,
                }
            });
            let percent = percent(count.block_count, shared_file.blob.block_length);
            if percent == 100 && peer.percent != 100 {
                terminal.print(&format!("Peer {} has the whole file", peer.number));
            }
            peer.percent = percent;
        }
        let state: Vec<String> = shown_peers
            .values()
            .map(|peer| format!("peer {}: {}%", peer.number, peer.percent))
            .collect();
        if state.is_empty() {
            terminal.show_state("No peers connected");
        } else {
            terminal.show_state(&state.join(", "));
        }
        tokio::time::sleep(PROGRESS_INTERVAL).await;
    }
}

/// Reads a file, showing how far it is.
struct ShowReadProgress<'a> {
    file: File,
    bytes_read: u64,
    progress: Progress,
    last_shown: Option<Instant>,
    terminal: &'a Terminal,
}

impl Read for ShowReadProgress<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let byte_count = self.file.read(buffer)?;
        self.bytes_read += byte_count as u64;
        let now = Instant::now();
        if self
            .last_shown
            .is_none_or(|last_shown| now.duration_since(last_shown) >= PROGRESS_INTERVAL)
        {
            self.last_shown = Some(now);
            let progress = self.progress.describe(self.bytes_read, now);
            self.terminal.show_state(&format!("Reading: {progress}"));
        }
        Ok(byte_count)
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn a_shared_file_cannot_be_named_into_another_folder() {
        for name in ["a", "a b.txt", ".hidden", "..a", "ü"] {
            assert!(check_file_name(name).is_ok(), "{name:?}");
        }
        for name in [
            "", ".", "..", "/a", "a/", "a/b", "../a", "a\\b", "..\\a", "a\0",
        ] {
            assert!(check_file_name(name).is_err(), "{name:?}");
        }
    }
}
