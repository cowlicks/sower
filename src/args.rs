//! The command line.

use std::{ffi::OsString, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result, bail};

use crate::file_key::FileKey;

pub(crate) const USAGE: &str = "\
Send a file straight to another computer, with nothing but a key.

Usage:
  sower share <file>            Share a file, and print the key to get it with
  sower get <key>               Download a file into the current folder
  sower seed <key>              Keep a copy of a file, and help share it

Options:
  --seed                        With get: keep a copy too, and help share it afterwards
  --output-dir <dir>            With get: where to put the file
  --storage <dir>               Where sower keeps its data (default: ~/.sower)
  --bootstrap <ip:port>         Find peers through this DHT node, not the public ones
  -h, --help                    Print this

Sharing lasts until you press Ctrl-C. Anyone with the key can get the file.";

#[derive(Debug, PartialEq)]
pub(crate) struct Arguments {
    pub(crate) command: Command,
    pub(crate) storage_dir: Option<PathBuf>,
    pub(crate) bootstrap: Option<SocketAddr>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Command {
    Share {
        file: PathBuf,
    },
    Get {
        key: FileKey,
        output_dir: PathBuf,
        keep_seeding: bool,
    },
    Seed {
        key: FileKey,
    },
}

impl Arguments {
    /// `None` if asked for help.
    pub(crate) fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Option<Self>> {
        let mut positional = vec![];
        let mut keep_seeding = false;
        let mut output_dir = None;
        let mut storage_dir = None;
        let mut bootstrap = None;

        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let mut value_of = |option: &str| {
                let value = arguments.next();
                value.with_context(|| format!("{option} needs a value"))
            };
            match argument.to_str() {
                Some("-h" | "--help") => return Ok(None),
                Some("--seed") => keep_seeding = true,
                Some("--output-dir") => output_dir = Some(PathBuf::from(value_of("--output-dir")?)),
                Some("--storage") => storage_dir = Some(PathBuf::from(value_of("--storage")?)),
                Some("--bootstrap") => {
                    let address = value_of("--bootstrap")?;
                    let parsed = address.to_str().and_then(|address| address.parse().ok());
                    bootstrap =
                        Some(parsed.with_context(|| format!("{address:?} is not an ip:port"))?);
                }
                // A file whose name starts with '-' can be given as `./-name`.
                Some(option) if option.starts_with('-') => bail!("unknown option {option}"),
                _ => positional.push(argument),
            }
        }

        let mut positional = positional.into_iter();
        let name = positional.next().context("no command given")?;
        let operand = positional.next();
        if let Some(extra) = positional.next() {
            bail!("unexpected argument {extra:?}");
        }
        let key = |operand: Option<OsString>| -> Result<FileKey> {
            let key = operand.context("no key given")?;
            key.to_str().context("that is not a key")?.parse()
        };
        let command = match name.to_str() {
            Some("share") => Command::Share {
                file: operand.context("no file given")?.into(),
            },
            Some("get") => Command::Get {
                key: key(operand)?,
                output_dir: output_dir.take().unwrap_or_else(|| ".".into()),
                keep_seeding: std::mem::take(&mut keep_seeding),
            },
            Some("seed") => Command::Seed { key: key(operand)? },
            _ => bail!("unknown command {name:?}"),
        };
        if keep_seeding || output_dir.is_some() {
            bail!("--seed and --output-dir are only for get");
        }
        Ok(Some(Self {
            command,
            storage_dir,
            bootstrap,
        }))
    }
}

#[cfg(test)]
mod test {
    use super::*;

    const KEY: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn parse(line: &str) -> Result<Option<Arguments>> {
        Arguments::parse(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn options_can_go_anywhere() {
        let expected = Arguments {
            command: Command::Get {
                key: KEY.parse().unwrap(),
                output_dir: "out".into(),
                keep_seeding: true,
            },
            storage_dir: Some("data".into()),
            bootstrap: Some("127.0.0.1:4000".parse().unwrap()),
        };
        for line in [
            format!("get {KEY} --seed --output-dir out --storage data --bootstrap 127.0.0.1:4000"),
            format!("--bootstrap 127.0.0.1:4000 --storage data get --output-dir out --seed {KEY}"),
        ] {
            assert_eq!(parse(&line).unwrap().unwrap(), expected, "{line}");
        }
    }

    #[test]
    fn help_is_not_an_error() {
        assert_eq!(parse("--help").unwrap(), None);
        assert_eq!(parse("share -h").unwrap(), None);
    }

    #[test]
    fn mistakes_are_errors() {
        for line in [
            "",
            "share",
            "share a b",
            "share a --seed",
            "share a --sede",
            "get",
            "get nonsense",
            "frobnicate a",
            "share a --bootstrap localhost",
            "share a --storage",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
        assert!(parse(&format!("seed {KEY} --output-dir x")).is_err());
    }
}
