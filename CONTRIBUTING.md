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
- `cargo publish --workspace --dry-run`, which packages every crate and builds it against the
  others as packaged.

## Releasing

All crates share one version, set in the workspace `Cargo.toml`.

1. Bump it on a branch with `cargo xtask bump patch` (or `minor`, `major`), and merge the pull
   request once CI passes.
2. Tag the merge commit and push the tag:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

The release workflow publishes `tracking-core` and `tracking-macros`, then `tracking`,
`tracking-term` and `tracking-jsonl`, and creates the GitHub release with generated notes. Each
job checks that the tag matches the crate's version and skips a crate already published at
it, so a failed run can be rerun from GitHub.

Publishing needs the `CRATES_IO_API_TOKEN` repository secret, a crates.io token allowed to
publish these crates.
