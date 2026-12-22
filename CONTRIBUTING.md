# Contributing

Repository tasks run through `cargo xtask`, built on
[tracel-xtask](https://crates.io/crates/tracel-xtask). `cargo xtask --help` lists them.

```sh
cargo xtask validate             # audit, format, lint, typos and every test, as CI runs them
cargo xtask fix all              # apply what format and lint can fix
cargo xtask check lint           # clippy with warnings denied
cargo xtask test all             # unit and integration tests
cargo xtask doc tests            # documentation tests
```

Options such as `--features serde` go before the subcommand:
`cargo xtask test --features serde all`.

`audit` needs `cargo-audit` and `typos` needs the `typos` CLI; xtask installs `cargo-audit` when
it is missing.

## Continuous integration

Every pull request and every push to `main` runs:

- the checks: audit, format, lint with the default features, with `serde` and without the
  macros, typos, and the docs with warnings denied;
- the unit, integration and documentation tests, with and without `serde`;
- `cargo check` on Rust 1.85, the minimum supported version;
- `cargo check` for Windows, macOS and `wasm32-unknown-unknown`;
- `cargo publish --workspace --dry-run`, which packages every crate and builds it against the
  others as packaged.

## Versions

The global subscriber and the current task live in `tracking-core`. Cargo builds two minor
versions of it into one program as two crates, each with its own subscriber and its own current
task: a library on one reports to nobody when the program installed its subscriber on the other,
and neither sees the tasks of the other.

From the first release on, the minor version of `tracking-core` therefore rises only when
`tracking-core` itself breaks, whatever the other crates do. A breaking change to another crate
raises the minor version of that crate, and of the crates that expose its types, and leaves
`tracking-core` where it is. Every other crate but `tracking-macros` exposes types of
`tracking-core`, so when the core breaks, they all do.

All crates share one version today, set in the workspace `Cargo.toml`. That holds until a crate
other than the core breaks. Before their versions may differ, the release process needs:

- a `version` of its own in the `Cargo.toml` of each crate, and the same versions in
  `[workspace.dependencies]`. `cargo xtask bump` raises every crate at once, so the versions are
  then set by hand or with `cargo set-version -p`;
- a release workflow that doesn't compare each crate to the tag: every job fails today if the
  crate's version isn't the tag's. The `publish-crate` workflow takes `tag-validation: false` for
  this. It already skips a crate whose version is on crates.io;
- a tag that names the release and not the version of every crate, such as the version of
  `tracking`, and the version of each crate in the changelog entry.

## Releasing

1. On a branch, bump the version with `cargo xtask bump patch` (or `minor`, `major`), add the
   release and its date to [CHANGELOG.md](CHANGELOG.md), and merge the pull request once CI
   passes.
2. Tag the merge commit and push the tag:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

The release workflow publishes `tracking-core` and `tracking-macros`, then `tracking`, then
`tracking-jsonl`, then `tracking-term`, and creates the GitHub release with generated notes. Each
job checks that the tag matches the crate's version and skips a crate already published at
it, so a failed run can be rerun from GitHub.

Publishing needs the `CRATES_IO_API_TOKEN` repository secret, a crates.io token allowed to
publish these crates.
