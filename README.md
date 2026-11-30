# awsdeck

A terminal cockpit for AWS: a dashboard for one project (server, containers, deployments, backups, costs) on top of a
k9s-style resource browser.

**Status:** early development. The app starts and shows an empty screen; nothing talks to AWS yet. See
[docs/PLAN.md](docs/PLAN.md) for the roadmap.

## Build from source

Needs [Rust](https://rustup.rs) 1.88 or newer.

```sh
cargo run
```

Press `q` to quit.

## Development

```sh
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
```

The screen tests compare against snapshots in `crates/awsdeck/src/snapshots/`. After an intended change to the UI,
update them with `INSTA_UPDATE=always cargo test` (or `cargo insta review` with
[cargo-insta](https://insta.rs/docs/cli/)).

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT) at your option.

awsdeck is not affiliated with or endorsed by Amazon Web Services.
