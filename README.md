# sower: one who plants *seeds*

Share files without a server with anyone:
* `sower share <file>` shares the file and prints its `<key>`
* `sower get <key>` downloads the file with the given `<key>`
* `sower seed <key>` **seed** the file with the given `<key>`
* `sower --help` helps you

`sower` shares a file with [`hypercore`][(https://github.com/datrs/hypercore) - anyone with the key can download the file as long as anyone else is seeding it.

## Things to know 

- **Anyone with the key can get the file**, and peers see each other's IP addresses.
- Rerunning `sower share` for the same file again gives the same key, it is derived from the hash of the file's data.
- Rerunning `sower seed <key>` and `sower get <key>` pick up where they left off. The data is kept in `~/.sower/seeds/<key>/`, or for `get` in `~/.sower/downloads/<key>/` until the file is saved.
