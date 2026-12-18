# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `sower share`, `get` and `seed`, with progress on both sides.
- An interrupted `get` picks up where it stopped, as `seed` does, and both say how much they already
  have.
- The same file always has the same key, from its name, contents and whether it is executable.
  `share` shares a drive no one can change, made with `Hyperdrive::immutable_copy`.
