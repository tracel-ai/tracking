# Changelog

The notable changes to the `tracking` crates. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crates follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- `tracking-jsonl` works with `serde_json` 1.0.107 and later, where it required 1.0.157.

## [0.2.0] - 2026-12-22

The first release.

### Added

- `tracking`: reports a program's work as a tree of tasks with attributes, progress, metrics,
  events, outputs and outcomes, across threads, futures and child processes.
- `tracking-macros`: `#[tracking::instrument]`, which runs a function inside a task.
- `tracking-core`: the `Subscriber` trait and the records it receives, for writing subscribers.
- `tracking-term`: `TerminalSubscriber` shows the tree in the terminal, and `LiveTree` shows the
  tasks of other processes from their reports.
- `tracking-jsonl`: `JsonlSubscriber` writes the tree to a JSON Lines file, and `Report` reads it
  back. The file follows version 1 of the
  [report format](https://github.com/tracel-ai/tracking/blob/v0.2.0/FORMAT.md).

[Unreleased]: https://github.com/tracel-ai/tracking/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/tracel-ai/tracking/releases/tag/v0.2.0
