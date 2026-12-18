//! Runs `sower` as a user would, with a DHT of its own on this computer.

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use futures::StreamExt;
use hyperdht::adht::Dht;
use hyperswarm::DhtConfig;
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStderr, ChildStdout, Command},
};

/// How long any one wait may take before the test fails instead of hanging.
const PATIENCE: Duration = Duration::from_secs(30);

/// A DHT of one node, and a folder for the test's files.
struct Setup {
    bootstrap: SocketAddr,
    dir: TempDir,
}

impl Setup {
    async fn new() -> Result<Self> {
        let mut dht = Dht::with_config(
            DhtConfig::default()
                .empty_bootstrap_nodes()
                .set_address("127.0.0.1:0".parse()?)
                .bind("127.0.0.1:0")?,
        )
        .await?;
        let bootstrap = dht.local_addr()?;
        // Ends with the test's runtime.
        tokio::spawn(async move { while dht.next().await.is_some() {} });
        Ok(Self {
            bootstrap,
            dir: TempDir::new()?,
        })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn new_folder(&self, name: &str) -> Result<PathBuf> {
        let path = self.path(name);
        fs::create_dir(&path)?;
        Ok(path)
    }

    /// Run `sower` as the user called `user`, who has storage of their own.
    fn sower(&self, user: &str, arguments: &[&str]) -> Result<Sower> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sower"))
            .args(arguments)
            .arg("--storage")
            .arg(self.path(user))
            .arg("--bootstrap")
            .arg(self.bootstrap.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        Ok(Sower {
            stdout: BufReader::new(child.stdout.take().unwrap()).lines(),
            stderr: BufReader::new(child.stderr.take().unwrap()).lines(),
            child,
        })
    }

    /// Share a file, returning its key once peers can find it.
    async fn share(&self, user: &str, file: &Path) -> Result<(Sower, String)> {
        let mut sharer = self.sower(user, &["share", file.to_str().unwrap()])?;
        let key = tokio::time::timeout(PATIENCE, sharer.stdout.next_line()).await??;
        let key = key.context("share ended without printing a key")?;
        Ok((sharer, key))
    }
}

struct Sower {
    child: Child,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr: Lines<BufReader<ChildStderr>>,
}

impl Sower {
    /// Wait for a line with `text` in it, and return it.
    async fn says(&mut self, text: &str) -> Result<String> {
        let mut said = vec![];
        let saying = async {
            while let Some(line) = self.stderr.next_line().await? {
                if line.contains(text) {
                    return Ok(line);
                }
                said.push(line);
            }
            bail!("it ended")
        };
        let result = tokio::time::timeout(PATIENCE, saying).await;
        result
            .context("timed out")
            .flatten()
            .with_context(|| format!("waiting for {text:?} after {said:?}"))
    }

    /// Wait for it to end by itself, returning what else it said.
    async fn ends(mut self, successfully: bool) -> Result<String> {
        let mut said = String::new();
        let ending = async {
            while let Some(line) = self.stderr.next_line().await? {
                said += &line;
                said += "\n";
            }
            let status = self.child.wait().await?;
            ensure!(status.success() == successfully, "{status}: {said}");
            Ok(said.clone())
        };
        let result = tokio::time::timeout(PATIENCE, ending).await;
        result
            .context("timed out")
            .flatten()
            .with_context(|| format!("waiting for it to end after {said:?}"))
    }

    /// As Ctrl-C does.
    #[cfg(unix)]
    async fn interrupt(&mut self) -> Result<()> {
        let pid = self.child.id().context("it ended already")?;
        let mut kill = Command::new("kill");
        kill.args(["-INT", &pid.to_string()]);
        ensure!(kill.status().await?.success());
        tokio::time::timeout(PATIENCE, self.child.wait()).await??;
        Ok(())
    }
}

/// Bytes that do not repeat from one block to the next.
fn contents(length: usize) -> Vec<u8> {
    let words = (0u32..).flat_map(|word| word.wrapping_mul(2_654_435_761).to_le_bytes());
    words.take(length).collect()
}

fn files_in(dir: &Path) -> Result<Vec<String>> {
    let names = fs::read_dir(dir)?.map(|entry| Ok(entry?.file_name().into_string().unwrap()));
    names.collect()
}

/// How many bytes the files in `dir` and its folders have, or 0 if it is not there.
fn bytes_under(dir: &Path) -> Result<u64> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut total = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        total += match entry.file_type()?.is_dir() {
            true => bytes_under(&entry.path())?,
            false => entry.metadata()?.len(),
        };
    }
    Ok(total)
}

/// As Ctrl-C does, once it has stored more than `bytes` in `dir`.
#[cfg(unix)]
async fn interrupt_once_stored(sower: &mut Sower, dir: &Path, bytes: u64) -> Result<()> {
    let storing = async {
        while bytes_under(dir)? <= bytes {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        anyhow::Ok(())
    };
    tokio::time::timeout(PATIENCE, storing).await??;
    sower.interrupt().await
}

#[tokio::test]
async fn a_file_is_shared_and_both_sides_see_it_finish() -> Result<()> {
    let setup = Setup::new().await?;
    // Not a whole number of blocks.
    let contents = contents(5_000_001);
    let original = setup.path("my file.bin");
    fs::write(&original, &contents)?;
    let downloads = setup.new_folder("downloads")?;

    let (mut sharer, key) = setup.share("alice", &original).await?;
    let output_dir = downloads.to_str().unwrap();
    let getter = setup.sower("bob", &["get", &key, "--output-dir", output_dir])?;
    let said = getter.ends(true).await?;
    assert!(said.contains("\"my file.bin\" (5.0 MB)"), "{said}");

    assert_eq!(fs::read(downloads.join("my file.bin"))?, contents);
    assert_eq!(files_in(&downloads)?, ["my file.bin"]);
    sharer.says("Peer 1 connected").await?;
    sharer.says("Peer 1 has the whole file").await?;
    sharer.says("Peer 1 left").await?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn neither_side_leaves_temporary_files() -> Result<()> {
    let setup = Setup::new().await?;
    let original = setup.path("file");
    fs::write(&original, contents(100_000))?;
    let downloads = setup.new_folder("downloads")?;

    let (mut sharer, key) = setup.share("alice", &original).await?;
    assert_eq!(files_in(&setup.path("alice/temporary"))?.len(), 1);
    let output_dir = downloads.to_str().unwrap();
    let getter = setup.sower("bob", &["get", &key, "--output-dir", output_dir])?;
    getter.ends(true).await?;
    sharer.interrupt().await?;

    assert!(files_in(&setup.path("alice/temporary"))?.is_empty());
    assert!(files_in(&setup.path("bob/downloads"))?.is_empty());
    Ok(())
}

/// Big enough that a download can be interrupted at a tenth of it.
const LARGE_FILE_SIZE: usize = 20_000_000;

#[cfg(unix)]
#[tokio::test]
async fn an_interrupted_get_picks_up_where_it_stopped() -> Result<()> {
    let setup = Setup::new().await?;
    let contents = contents(LARGE_FILE_SIZE);
    let original = setup.path("file");
    fs::write(&original, &contents)?;
    let downloads = setup.new_folder("downloads")?;

    let (_sharer, key) = setup.share("alice", &original).await?;
    let kept = setup.path("bob/downloads").join(&key);
    let get = ["get", &key, "--output-dir", downloads.to_str().unwrap()];
    let mut getter = setup.sower("bob", &get)?;
    interrupt_once_stored(&mut getter, &kept, LARGE_FILE_SIZE as u64 / 10).await?;
    assert!(files_in(&downloads)?.is_empty(), "it finished already");

    let mut getter = setup.sower("bob", &get)?;
    let already_here = getter.says("Already have").await?;
    assert_ne!(already_here, "Already have 20.0 MB of it");
    getter.ends(true).await?;
    assert_eq!(fs::read(downloads.join("file"))?, contents);
    assert!(!kept.exists());
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn an_interrupted_seed_picks_up_where_it_stopped() -> Result<()> {
    let setup = Setup::new().await?;
    let original = setup.path("file");
    fs::write(&original, contents(LARGE_FILE_SIZE))?;

    let (_sharer, key) = setup.share("alice", &original).await?;
    let kept = setup.path("bob/seeds").join(&key);
    let mut seeder = setup.sower("bob", &["seed", &key])?;
    interrupt_once_stored(&mut seeder, &kept, LARGE_FILE_SIZE as u64 / 10).await?;

    let mut seeder = setup.sower("bob", &["seed", &key])?;
    let already_here = seeder.says("Already have").await?;
    assert_ne!(already_here, "Already have 20.0 MB of it");
    seeder.says("Seeding").await?;
    seeder.interrupt().await?;

    let mut seeder = setup.sower("bob", &["seed", &key])?;
    assert_eq!(
        seeder.says("Already have").await?,
        "Already have 20.0 MB of it"
    );
    seeder.says("Seeding").await?;
    Ok(())
}

/// The seeder is the only one left who has the file, and has been restarted.
#[cfg(unix)]
#[tokio::test]
async fn a_seeder_shares_the_file_once_its_sharer_is_gone() -> Result<()> {
    let setup = Setup::new().await?;
    let contents = contents(1_000_000);
    let original = setup.path("file");
    fs::write(&original, &contents)?;
    let bobs = setup.new_folder("bobs")?;
    let carols = setup.new_folder("carols")?;

    let (mut sharer, key) = setup.share("alice", &original).await?;
    let output_dir = bobs.to_str().unwrap();
    let mut seeder = setup.sower("bob", &["get", &key, "--seed", "--output-dir", output_dir])?;
    seeder.says("Seeding").await?;
    assert_eq!(fs::read(bobs.join("file"))?, contents);
    // One at a time, or they would corrupt what is kept.
    let second_seeder = setup.sower("bob", &["seed", &key])?;
    let said = second_seeder.ends(false).await?;
    assert!(said.contains("already seeding"), "{said}");
    seeder.interrupt().await?;
    sharer.says("Peer 1 left").await?;
    sharer.interrupt().await?;

    let mut seeder = setup.sower("bob", &["seed", &key])?;
    seeder.says("Seeding").await?;
    let output_dir = carols.to_str().unwrap();
    let getter = setup.sower("carol", &["get", &key, "--output-dir", output_dir])?;
    getter.ends(true).await?;
    assert_eq!(fs::read(carols.join("file"))?, contents);
    Ok(())
}

/// The key follows from the file alone: its name, contents and whether it is executable. So
/// whoever shares the same file shares the same key, and a getter gets it from them all.
#[tokio::test]
async fn the_same_file_always_has_the_same_key() -> Result<()> {
    let setup = Setup::new().await?;
    let contents = contents(1_000_000);
    let alices = setup.new_folder("alices")?;
    let bobs = setup.new_folder("bobs")?;
    fs::write(alices.join("file"), &contents)?;
    fs::write(bobs.join("file"), &contents)?;
    let downloads = setup.new_folder("downloads")?;

    let (_alice, key) = setup.share("alice", &alices.join("file")).await?;
    let (_bob, bobs_key) = setup.share("bob", &bobs.join("file")).await?;
    assert_eq!(bobs_key, key);
    let getter = setup.sower(
        "carol",
        &["get", &key, "--output-dir", downloads.to_str().unwrap()],
    )?;
    getter.ends(true).await?;
    assert_eq!(fs::read(downloads.join("file"))?, contents);

    let renamed = setup.path("renamed");
    fs::write(&renamed, &contents)?;
    let changed = setup.path("file");
    fs::write(&changed, [&contents[..], b"!"].concat())?;
    for other in [renamed, changed] {
        let (_sharer, other_key) = setup.share("dave", &other).await?;
        assert_ne!(other_key, key, "{other:?}");
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn an_empty_executable_stays_one() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let setup = Setup::new().await?;
    let original = setup.path("script");
    fs::write(&original, "")?;
    fs::set_permissions(&original, fs::Permissions::from_mode(0o755))?;
    let downloads = setup.new_folder("downloads")?;

    let (_sharer, key) = setup.share("alice", &original).await?;
    let output_dir = downloads.to_str().unwrap();
    let getter = setup.sower("bob", &["get", &key, "--output-dir", output_dir])?;
    getter.ends(true).await?;

    let metadata = fs::metadata(downloads.join("script"))?;
    assert_eq!(metadata.len(), 0);
    assert_ne!(metadata.permissions().mode() & 0o100, 0);
    Ok(())
}

#[tokio::test]
async fn a_file_is_never_replaced() -> Result<()> {
    let setup = Setup::new().await?;
    let original = setup.path("file");
    fs::write(&original, "theirs")?;
    let downloads = setup.new_folder("downloads")?;
    fs::write(downloads.join("file"), "mine")?;

    let (_sharer, key) = setup.share("alice", &original).await?;
    let output_dir = downloads.to_str().unwrap();
    let getter = setup.sower("bob", &["get", &key, "--output-dir", output_dir])?;
    let said = getter.ends(false).await?;

    assert!(said.contains("already exists"), "{said}");
    assert_eq!(fs::read_to_string(downloads.join("file"))?, "mine");
    Ok(())
}

#[tokio::test]
async fn what_is_not_a_file_is_not_shared() -> Result<()> {
    let setup = Setup::new().await?;
    let folder = setup.new_folder("folder")?;
    for path in [folder, setup.path("missing")] {
        let sharer = setup.sower("alice", &["share", path.to_str().unwrap()])?;
        sharer.ends(false).await?;
    }
    Ok(())
}
