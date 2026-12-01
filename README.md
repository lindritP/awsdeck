<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg">
    <img alt="cloudeck" src="docs/logo-light.svg" width="600">
  </picture>
</p>

<p align="center">A terminal UI for AWS in the style of <a href="https://k9scli.io">k9s</a>: browse the resources of
any account, drill down into them, see their details and AWS's own JSON, and act on them, with safeguards for
production.</p>

![cloudeck with its demo data](docs/demo.gif)

It knows EC2 (instances, volumes, Elastic IPs, security groups and their rules, Docker containers on instances), S3
(buckets, folders, objects, versions), Lambda (functions, versions), CloudWatch Logs (log groups, streams, events, Live
Tail), ECR (repositories, images, scan findings), SSM (parameters, documents, Run Command history), IAM (users, roles,
policies and their documents, access keys), RDS (databases, snapshots), ECS (clusters, services, tasks, logs, ECS
Exec), EKS (clusters, node groups), DynamoDB (tables, items), SQS (queues), SNS (topics, subscriptions), load
balancers (target groups, target health), Secrets Manager, CloudFront (distributions, invalidations), Route 53 (hosted
zones, records), AWS Backup (vaults, recovery points, jobs) and Cost Explorer (costs per month, per service and per tag
value). It shows everything with a tag across services and compares two resources side by
side.

## Install

With [Homebrew](https://brew.sh) on macOS and Linux:

```sh
brew tap lindritP/cloudeck https://github.com/lindritP/cloudeck
brew trust lindritp/cloudeck      # Homebrew 7 and newer load formulae from other taps only once trusted
brew install cloudeck
```

Or download the archive for your system from the [releases](https://github.com/lindritP/cloudeck/releases), or build
it with [Rust](https://rustup.rs) 1.88 or newer: `cargo install --locked --git https://github.com/lindritP/cloudeck cloudeck`.

```sh
cloudeck --demo            # made-up resources, no AWS account needed
cloudeck                   # your profiles from ~/.aws/config
cloudeck ec2               # straight to a list, e.g. ec2, s3, lambda, logs, iam, rds, ecs, dns, backup, costs
cloudeck -p prod -r eu-west-1 --read-only
```

cloudeck reads with the AWS SDK. For a few things it calls the
[AWS CLI v2](https://aws.amazon.com/cli/): logging in to SSO profiles (`aws sso login`), the raw JSON of a resource,
and shells (`aws ssm start-session` and `aws ecs execute-command`, which also need the
[Session Manager plugin](https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager-working-with-install-plugin.html)).

## Keys

| Key | |
|---|---|
| `:` | jump to a list: `:ec2`, `:sg`, `:s3` … (`tab` completes) |
| `enter` | open: the list below a resource (bucket → folders → objects → versions), else its details |
| `d` | details of the resource; `J` there shows AWS's JSON |
| `a` | all actions of the resource; frequent ones have their own key, shown at the bottom |
| `/` | filter the list; `esc` clears it |
| `o` / `O` | sort by the next column / the other way round (or click a column) |
| `y` | copy the ID |
| `space` / `=` | mark a resource / compare it with the selected one, side by side (`D` shows only what differs) |
| `r` | read again; for costs a new request to Cost Explorer |
| `esc` | back (or click a part of the path at the top) |
| `P` / `R` | profile / region (or click them in the header) |
| `L` | log in (SSO profiles) |
| `b` | side bar of the services beside every view, on / off (click a service to open it) |
| `T` | next theme |
| `?` | all keys |
| `q` | back; quits on the start page (`Ctrl+C` anywhere) |

## Tags

`:tag` lists the tag keys of the region, `:tag Project` the values of a key, and `:tag Project=shop` every resource
with that tag, whatever the service: instances, buckets, functions, databases, ECS services, log groups, parameters
and more. `enter` opens a resource in its own list, filtered to it. `$` shows the costs of a tag: per service for a
value, per value for a key (from Cost Explorer, see below). Tags come from the Resource Groups Tagging API, which is
free; it finds global resources such as IAM roles only in us-east-1.

Long lists load 1000 at a time; the next page comes when you scroll to the end.

## Actions

| Resource | Actions |
|---|---|
| EC2 instance | shell (`s`), Docker containers (`c`) → logs (`l`) and shell (`s`), reboot, stop, start, terminate |
| EC2 volume | create a snapshot, delete |
| Elastic IP | disassociate, release |
| Security group | add a rule; on a rule: remove it |
| S3 bucket, folder | upload (`U`) |
| S3 object | download (`D`), presigned URL (`p`), upload, delete |
| S3 version | download, restore it as the current version, delete it |
| Lambda function, version | invoke (`i`, shows the response and the log tail), logs (`l`) |
| Log group | events (`l`), Live Tail (`t`), set retention, delete |
| Log stream | events (`l` or `enter`), delete |
| ECR image | scan findings (`f`), copy the pull command (`p`), delete |
| SSM parameter | show the value (`v`), copy it (`c`), change it (hidden while typed for SecureStrings), delete |
| SSM document | run it on instances (`x`) |
| IAM user | its policies (`enter`), access keys (`K`), attach a policy |
| IAM role | its policies (`enter`), attach a policy |
| IAM policy | show the document (`v` or `enter`); attached to a user or role: detach |
| IAM access key | deactivate or activate, delete |
| RDS database | snapshots (`enter`), create a snapshot, reboot, stop (AWS starts it again after 7 days), start |
| ECS service | tasks (`enter`), logs (`l`), force a new deployment, change the desired count |
| ECS task | logs (`l`, its own log stream), shell through ECS Exec (`s`), stop |
| Route 53 zone, record | create a record (`n`); on a record: change it (TTL and values), delete it |
| Backup recovery point, job | back up the same resource again now, into the same vault with the same role |
| DynamoDB table | its items (`enter`, 50 per page with Scan); on an item: its attributes (`d`), delete it |
| SQS queue | send a message (with a message group for FIFO queues), purge it |
| SNS topic | its subscriptions (`enter`), publish a message; on a subscription: unsubscribe |
| EKS cluster | node groups (`enter`), add it to your kubeconfig (`k`, runs `aws eks update-kubeconfig`); on a node group: change the desired size |
| Load balancer | target groups (`enter`) → targets with their health (`enter`) |
| Secrets Manager secret | show the value (`v`), copy it (`c`), change it (hidden while typed), rotate it now |
| CloudFront distribution | invalidations (`enter`), invalidate paths (`i`) |

In a log: `/` filters (a [CloudWatch filter pattern](https://docs.aws.amazon.com/AmazonCloudWatch/latest/logs/FilterAndPatternSyntax.html)
for CloudWatch, plain text for containers), `h` reads further back (30 minutes, 3 hours, a day, a week, 30 days), `G`
follows new lines, `w` wraps. **Live Tail** is billed by AWS per minute after 1,800 free minutes a month; it ends
when its view closes.

**Costs** come from Cost Explorer, which charges 1 cent per request. cloudeck asks only when a cost list is opened,
never on its own, and keeps the answer for 6 hours in `~/.cache/cloudeck/costs/`; `r` asks again. Amounts are
unblended costs; the month in progress is marked "so far" and has no change against the month before. Costs per tag
need the tag to be activated as a cost allocation tag in the Billing console.

DynamoDB items are read with Scan, which uses read capacity: the list of items is read again only with `r`. SQS
messages are not shown: receiving one hides it from the consumers and counts towards moving it to the dead-letter
queue. Secret values, like SecureString parameters, are read only when you ask for them.

Docker containers and their logs come from the instance through SSM Run Command (`AWS-RunShellScript`), read-only;
each read shows up in the Run Command history with the comment `cloudeck: containers` or `cloudeck: logs`.

## Safety

- Everything that changes something asks first. On a **protected profile** the resource's name has to be typed.
- **Read-only mode** (`--read-only`, `CLOUDECK_READ_ONLY=1` or `read_only = true`) blocks all changes and shells;
  reading, downloading and copying still work.
- Every change is written to `~/.local/state/cloudeck/actions.log`, one JSON line each: time, profile, account,
  region, action, resource and outcome.

## Settings

Optional, in `~/.config/cloudeck/config.toml` (or `--config <file>`, `CLOUDECK_CONFIG`):

```toml
theme = "catppuccin"                     # terminal (default), catppuccin, nord, gruvbox, dracula
default_profile = "prod"                 # else AWS_PROFILE, else default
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

The screen tests compare against snapshots in `crates/cloudeck/src/ui/snapshots/`. After an intended change to the
UI, update them with `INSTA_UPDATE=always cargo test` (or `cargo insta review` with
[cargo-insta](https://insta.rs/docs/cli/)).

The code is split in two crates: `cloudeck-core` (settings, profiles, the catalogue of resource kinds, AWS access; no
terminal) and `cloudeck` (the TUI). A new kind of resource starts in `catalog.rs` (name, aliases, columns, actions) and
`services/` (the SDK calls). Everything that talks to AWS goes through the `Backend` trait; `DemoBackend` implements
it with made-up data for `--demo` and the tests. The app is a state machine: `App::update` takes a message and
returns effects, which the runtime carries out, so it is tested without AWS or a terminal.

The AWS SDK crates are large: a first build takes a few minutes, later ones are fast. `cargo run -- --demo` starts
it with the made-up data.

A release: set the version in `Cargo.toml`, commit, then tag and push it (`git tag v1.2.3 && git push origin v1.2.3`).
The release workflow builds the archives, publishes the release and updates the Homebrew formula in `Formula/`. The
GIF above comes from `docs/demo.tape`: Actions → Demo GIF renders and commits it.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT) at your option.

cloudeck is not affiliated with or endorsed by Amazon Web Services.
