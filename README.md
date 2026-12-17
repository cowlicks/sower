# sower

Send a file straight to another computer, with nothing but a key.

```
$ sower share photos.zip
Sharing "photos.zip" (1.0 GB). To get it, run:

  sower get c3gpjp3uck8y81kxq3rjk6f7esgg4yw5dpus6yiu9gbwhtf5pwzo

Press Ctrl-C to stop sharing.
```

On the other computer, `sower get <key>` puts the file in the current folder, unless there is
already one with that name. Both sides see the progress.

There is no server in between: the two find each other through the public Hyperswarm network, and
the file goes directly from one to the other, encrypted. So someone has to be sharing it while you
get it.

- `sower get <key> --seed` keeps sharing the file once you have it, so that whoever shared it first
  can stop.
- `sower seed <key>` does so without saving the file to a folder. It also picks up again after a
  restart, or after a download that was interrupted.

`sower --help` lists the rest.

## Good to know

- **Anyone with the key can get the file**, and peers see each other's IP addresses.
- Sharing the same file again gives a new key, as the old one stops with `share`.
- `share` and `get` take as much extra disk space as the file while they run, in `~/.sower`. What
  `seed` keeps stays in `~/.sower/seeds`, in a folder named after its key, until you delete it.
- `get` without `--seed` starts from the beginning if interrupted.
- One file at a time. Put several in an archive.

## How it works

The file is the only one in a [Hyperdrive](../drive), and the key is the drive's. JavaScript's
hyperdrive 13 can read it too, and `sower` can get a file from a JavaScript drive that has just one.

# Development

Some crates it needs are not released yet, so `Cargo.toml` takes them from branches on GitHub, at the
commits in `Cargo.lock`. `cargo update` moves them to the latest. Building needs `protoc`.

To work on one of those crates at the same time, point at your checkout in `.cargo/config.toml`, which
git ignores here. This changes `Cargo.lock`, so don't commit that.

```toml
[patch.crates-io]
hypercore = { path = "../core" }
```

The tests run the program with a DHT of their own, and never touch the public network. To do that by
hand, run hyperrss's `bootstrap` example and give its address to `--bootstrap`. `RUST_LOG=debug`
shows what the libraries are doing.
