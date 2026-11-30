# awsdeck

A terminal cockpit for AWS: a dashboard for one project (server, containers, deployments, backups, health) on top of
a k9s-style resource browser.

**Status:** early development (v0.2). The project dashboard works for an EC2 server running Docker Compose: status,
container logs, shells, health checks, backups and redeploys. The resource browser comes later; see
[docs/PLAN.md](docs/PLAN.md).

## Try it

Needs [Rust](https://rustup.rs) 1.88 or newer.

```sh
cargo run -- --demo        # a made-up project, no AWS account needed
cargo run                  # in a folder with .awsdeck.toml: its dashboard; elsewhere: your profiles
cargo run -- -p prod -r eu-west-1 --read-only
```

Logging in to SSO profiles runs `aws sso login`, and shells run `aws ssm start-session`, so both need the
[AWS CLI v2](https://aws.amazon.com/cli/); shells also need the
[Session Manager plugin](https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager-working-with-install-plugin.html).

## The project file

awsdeck looks for `.awsdeck.toml` in the current folder and the folders above it (or `--project <file>`). Only
`[project]` is required; each other section adds a part of the dashboard.

```toml
[project]
name = "Acme Shop"
profile = "acme-prod"        # optional, the command line wins
region = "eu-central-1"

[server]
instance = "tag:Name=acme-shop"   # or an instance ID, i-…
compose_project = "acme-shop"     # optional: only the containers of this Compose project
run_as = "ec2-user"               # optional: the server shell switches to this user

[deploy]
ssm_document = "acme-shop-deploy" # an SSM document that deploys a release
parameter = "ReleaseId"           # its parameter for the release (an image tag)
ecr_repositories = ["shop-api", "shop-web"]
ignore_tags = ["latest", "buildcache"]  # the default

[health]
url = "https://shop.example.com/api/health"
expect = "UP"                     # optional: text the response must contain
check_dns = true                  # optional: the host must resolve to the server's public IP

[backups]
s3 = { bucket = "acme-shop-data", prefix = "backups/db/daily/", max_age_hours = 26 }
aws_backup_vault = "acme-shop"
```

## The dashboard

| Tile | Where it comes from |
|---|---|
| Server | EC2 `DescribeInstances`, SSM `DescribeInstanceInformation`; memory, disk, uptime and pending reboot from a status script on the server |
| Containers | the same status script: `docker ps` and `docker stats` |
| Health | an HTTP request to `[health] url`: status, expected text, TLS certificate, DNS |
| Backups | the newest object under the S3 prefix; AWS Backup jobs of the last 3 days |
| Deployment | the running image tag; ECR images; runs of the deploy document |
| Warnings | everything above that needs attention: stopped server, unhealthy container, full disk, pending reboot, failed health check, expiring certificate, wrong DNS, old or missing backup, failed snapshot or deployment |

The status script and the logs run on the server with SSM Run Command (`AWS-RunShellScript`), read-only, every
60 s for the status and every 5 s while a log is open. They show up in the Run Command history with the comment
`awsdeck: status` or `awsdeck: logs`.

| Key | |
|---|---|
| `tab` | move the focus between the tiles (or click one) |
| `j`/`k` | choose a container |
| `enter` | logs of the container (`G` follows new lines, `w` wraps) |
| `s` | shell in the container, or on the server when another tile has the focus |
| `d` | releases and redeploy |
| `r` | check the credentials and read everything again |
| `P` / `R` | choose a profile / region (or click it in the header) |
| `l` | log in (SSO profiles) |
| `T` | next theme |
| `?` | all keys |
| `q` | quit (`Ctrl+C` anywhere) |

## Safety

- **Redeploy** asks first. On a protected profile, the release tag has to be typed.
- **Protected profiles** (settings, below) show a red badge.
- **Read-only mode** (`--read-only`, `AWSDECK_READ_ONLY=1` or `read_only = true`) blocks redeploys and shells.
- **Action log:** every action that changes something in AWS is written to `~/.local/state/awsdeck/actions.log`, one
  JSON line each.

## Settings

Optional, in `~/.config/awsdeck/config.toml` (or `--config <file>`, `AWSDECK_CONFIG`):

```toml
theme = "catppuccin"                     # terminal (default), catppuccin, nord, gruvbox, dracula
default_profile = "prod"                 # without a project: else AWS_PROFILE, else default
default_region = "eu-central-1"          # for profiles without a region
protected_profiles = ["prod", "*-live"]  # * matches any text
read_only = false
```

## Development

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The screen tests compare against snapshots in `crates/awsdeck/src/ui/snapshots/`. After an intended change to the
UI, update them with `INSTA_UPDATE=always cargo test` (or `cargo insta review` with
[cargo-insta](https://insta.rs/docs/cli/)).

The code is split in two crates: `awsdeck-core` (settings, project file, AWS access, warnings; no terminal) and
`awsdeck` (the TUI). Everything that talks to AWS goes through the `Backend` trait; `DemoBackend` implements it with
made-up data for `--demo`. The app is a state machine: `App::update` takes a message and returns effects, which the
runtime carries out, so it is tested without AWS or a terminal.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT) at your option.

awsdeck is not affiliated with or endorsed by Amazon Web Services.
