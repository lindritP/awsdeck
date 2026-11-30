# awsdeck

A terminal cockpit for AWS: a dashboard for one project (server, containers, deployments, backups, costs) on top of a
k9s-style resource browser.

**Status:** early development (v0.1 in progress). awsdeck picks a profile, logs in with SSO and shows whose credentials
it uses. The dashboard comes next; see [docs/PLAN.md](docs/PLAN.md) for the roadmap.

## Try it

Needs [Rust](https://rustup.rs) 1.88 or newer.

```sh
cargo run -- --demo        # made-up profiles and accounts, no AWS account needed
cargo run                  # your profiles from ~/.aws/config
cargo run -- -p prod -r eu-west-1 --read-only
```

Logging in to SSO profiles runs `aws sso login`, so it needs the [AWS CLI v2](https://aws.amazon.com/cli/).

| Key | |
|---|---|
| `P` | choose a profile (or click it in the header) |
| `R` | choose a region (or click it in the header) |
| `r` | check the credentials again |
| `l` | log in (SSO profiles) |
| `T` | next theme |
| `?` | all keys |
| `q` | quit (`Ctrl+C` anywhere) |

In lists: `j`/`k` or the arrow keys (or the mouse wheel), `/` to filter, `Enter` to choose.

## Settings

Optional, in `~/.config/awsdeck/config.toml` (or `--config <file>`, `AWSDECK_CONFIG`):

```toml
theme = "catppuccin"                     # terminal (default), catppuccin, nord, gruvbox, dracula
default_profile = "prod"                 # else AWS_PROFILE, else default
default_region = "eu-central-1"          # for profiles without a region
protected_profiles = ["prod", "*-live"]  # changes need the resource name typed; * matches any text
read_only = false                        # true blocks every change (also --read-only, AWSDECK_READ_ONLY=1)
```

Actions that change something in AWS are written to `~/.local/state/awsdeck/actions.log`, one JSON line each.

## Development

```sh
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
```

The screen tests compare against snapshots in `crates/awsdeck/src/snapshots/`. After an intended change to the UI,
update them with `INSTA_UPDATE=always cargo test` (or `cargo insta review` with
[cargo-insta](https://insta.rs/docs/cli/)).

The code is split in two crates: `awsdeck-core` (settings, profiles, AWS access, no terminal) and `awsdeck` (the
TUI). Everything that talks to AWS goes through the `Backend` trait; `DemoBackend` implements it with made-up data for
`--demo` and the tests.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT) at your option.

awsdeck is not affiliated with or endorsed by Amazon Web Services.
