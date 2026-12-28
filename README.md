# Lookout

Your other computers and clusters next to your Mac, many at once, read only.

- **Computers over ssh**, also behind a jump host or proxy: what the Patina suite's command lines say
  there. Processes (`redline-cli`), disks (`rustdu-cli`), connections and listening ports
  (`relay-cli`), what starts by itself (`ignition-cli`: systemd units, cron, autostart) and what stands
  out (`scout-cli`), plus an overview of the machine and which of those are installed. Handy for a Linux box where you run the
  Claude CLI or another agent: you see what it runs and how busy the machine is.
- **Kubernetes clusters over kubectl**: nodes, pods, deployments and events. Any context in your
  kubeconfig, so EKS (`aws eks update-kubeconfig`), AKS (`az aks get-credentials`), GKE (`gcloud
  container clusters get-credentials`) and every other cluster.
- **ECS clusters over the aws CLI**: services (running against desired, the rollout, the task
  definition) and tasks (status, why one stopped, each container and its exit code), with your own
  profile and region.
- **Pods up close**: click a pod for the last 200 lines of every container's log and its events. Not
  `kubectl describe`, which prints the environment variables of the pod's spec, often secrets.
- **Container Apps, Cloud Run and STACKIT** through their own CLIs: `az containerapp list`, `gcloud run
  services list` and `stackit server list`, with your subscription or project and resource group or
  region, or the CLI's defaults. Azure VMs: run `az ssh config` once and add them as ssh computers.
- **Alerts and trends**: a pod in a crash loop or failing to pull its image, a node not ready, a
  deployment or ECS service short of copies, a container app not running, a Cloud Run service not
  ready, a disk 90 % full, a finding that stands out. New ones become a notification of the system
  (View › Notify About New Alerts turns that off); the status bar lists them all. Each disk's use is
  sampled every ten minutes into `disk-history` next to the list, and the Disk view says when it
  will be full at the rate of the last two weeks.
- **Many at once**: every connected target has a session of its own, and **All connected** shows the
  same view of all of them in one table, with the target's name first.
- **Why was it refused?** A 403 can come from your own role or from a rule above it. Lookout reads the
  error and names the layer: your IAM role, Azure RBAC or Kubernetes RBAC; an AWS service control
  policy or resource control policy, an Azure Policy or deny assignment, a Google Cloud organization
  policy or VPC Service Controls perimeter; a permissions boundary or session policy. It says who can
  change it, and when the message does not tell, it says that too.

Part of the [Patina](https://github.com/7ucardie/Patina) suite, and an app of its own.

## Install

On a Mac, the app needs macOS 26 or newer.

Download `lookout-<version>-darwin-arm64.tar.gz` (Apple silicon) or `-darwin-amd64.tar.gz` (Intel) from
the [latest release](https://github.com/7ucardie/Lookout/releases/latest), unpack it and move
`Lookout.app` to Applications. `SHA256SUMS` in the release lists the checksum of each file. The app is signed with a Developer ID and notarized by Apple, so macOS opens it
without asking.

Or [build it yourself](#build). A tag `vX.Y.Z` that matches the version in Cargo.toml makes a release:
the Release workflow runs CI, then builds both Mac archives and `lookout-cli` for Linux, and publishes
them.

A release can also be started from GitHub's Actions tab, on a phone too: Release › Run workflow, with the tag (it must match the version in Cargo.toml). Publishing `patina-lookout` to crates.io comes after, by hand, once the release has been tried: Publish › Run workflow publishes the commit of the release whose version is in Cargo.toml, and refuses when that release is not published yet. It needs the repository secret `CARGO_REGISTRY_TOKEN`.

**Where a download comes from.** Every file of a release, `SHA256SUMS` included, has a build attestation from GitHub: proof that this repository's Release workflow made it from the tagged commit. Check one with `gh attestation verify <file> -R 7ucardie/Lookout`. It does not replace Apple's signature: the release signs the app with a Developer ID and has Apple notarize it, with the six signing secrets named at the top of .github/workflows/release.yml; a release made without them would be signed ad hoc, and macOS would ask once before opening it.

## What it runs

| Target | View | Command |
| --- | --- | --- |
| Computer | Overview | `uname -snrm; uptime` and whether the three CLIs are installed |
| Computer | Processes | `redline-cli --json --sort cpu -n 200` |
| Computer | Disk | `rustdu-cli --json --volumes` |
| Computer | Network | `relay-cli --json -n 300` |
| Computer | Startup | `ignition-cli --json` |
| Computer | Findings | `scout-cli --json` |
| Cluster | Nodes, Pods, Deployments, Events | `kubectl --context <context> get <kind> [--all-namespaces] -o json` |
| ECS | Services | `aws ecs list-services`, then `describe-services` ten at a time |
| ECS | Tasks | `aws ecs list-tasks`, then `describe-tasks` a hundred at a time |
| Cluster | a pod's logs and events | `kubectl logs --tail=200 --all-containers`, `kubectl get events --field-selector involvedObject.name=<pod>` |
| Azure | Container Apps | `az containerapp list [--subscription] [--resource-group] --output json` |
| Google Cloud | Cloud Run | `gcloud run services list [--project] [--region] --format=json` |
| STACKIT | Servers | `stackit server list --project-id <id> [--region] --output-format json` |

Over ssh, each command runs as `ssh -o BatchMode=yes … [-J <jump host>] <host> -- <command>`, with
one shared connection per target (`ControlMaster`, closed when you disconnect). `kubectl` is only ever
run with `get` (and `top`): `exec`, `delete`, `scale` and every other verb are refused before they
run. `aws` is only ever run with `list-*` and `describe-*` operations, with `--profile` and
`--region` when you gave them. Only the view on screen is asked for, every 5 seconds; a target off screen is asked once when it
connects, then idles.

**Your own tools first.** Before a target is asked anything, Lookout checks that the tool it needs is
installed on this Mac (`ssh`, `kubectl` or `aws`), already in the Add sheet, and says how to install a
missing one (`brew install kubectl`, `brew install awscli`). When kubectl's login plugin for a managed
cluster is missing (`aws` for EKS, `kubelogin` for AKS, `gke-gcloud-auth-plugin` for GKE), it names
that one too.

To install the CLIs on a Linux computer, for the user Lookout logs in as:

```sh
cargo install --git https://github.com/7ucardie/Redline --bin redline-cli
cargo install --git https://github.com/7ucardie/RustDU --bin rustdu-cli
cargo install --git https://github.com/7ucardie/Relay --bin relay-cli
cargo install --git https://github.com/7ucardie/Ignition --bin ignition-cli
cargo install --git https://github.com/7ucardie/Scout --bin scout-cli
```

Or without Rust on the server: each app's release has `<app>-cli-<version>-linux-amd64.tar.gz` and
`-arm64.tar.gz`; unpack them into `~/.local/bin`.

## Keys in 1Password or another password manager

Lookout runs your own `ssh`, so a password manager that is an ssh agent works without anything in
Lookout. For [1Password](https://developer.1password.com/docs/ssh/get-started), turn on its SSH agent
(Settings › Developer) and name it in `~/.ssh/config`:

```text
Host *
  IdentityAgent "~/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock"
```

Use the file, not `SSH_AUTH_SOCK` in a shell profile: an app started from Finder does not read that. Test
it in a terminal with `ssh -o BatchMode=yes <host> true`; if that says nothing, Lookout gets in too.

1Password asks you to approve the first use. You have a minute; after a refusal, or when it is locked,
Lookout says so and does not ask again until you choose Refresh. One connection per computer is shared and
kept for a minute after its last use, so not every look asks. Logging in with only a password is not
supported: Lookout touches no secret.

## The list

Kept in `~/Library/Application Support/Lookout/targets` on macOS (`~/.config/lookout/targets` on
Linux), one line each, editable by hand:

```text
devbox = ssh devbox
web-1 = ssh admin@web-1.example.com via bastion.example.com
prod = kube arn:aws:eks:eu-west-1:111122223333:cluster/prod
shop = ecs shop profile prod region eu-west-1
apps = azure subscription <id> group shop
run = gcp project example-project region europe-west4
edge = stackit project <id>
```

## Privacy

Lookout only reads, through your own `ssh`, `kubectl` and `aws`, so your config, keys, proxies and cloud
logins apply and Lookout stores no secret. It never asks for a password. Nothing goes anywhere but
these commands to the targets you added, and what they answer comes back to your Mac. Command lines
of remote processes are never asked for.

## Command line

```sh
lookout-cli                    # the list
lookout-cli devbox processes   # a view as a table
lookout-cli prod pods --json   # or as JSON
```

Each release also has `lookout-cli` for Linux, x86-64 and arm64: `lookout-cli-<version>-linux-amd64.tar.gz`
and `-arm64.tar.gz`, listed in `SHA256SUMS`.

## Build

```sh
cargo run --release              # the window
cargo run --release --bin lookout-cli
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

`packaging/macos-app.sh` wraps the binary in `Lookout.app` with the icon and signs it ad hoc, or with
`SIGN_IDENTITY` set, with your Developer ID and the hardened runtime:

```sh
cargo build --release --bin lookout
sh packaging/macos-app.sh target/release/lookout 0.1.0 out
SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" sh packaging/macos-app.sh target/release/lookout 0.1.0 out
```

## Not yet

- Per-connection traffic on a Linux server: Linux does not count it for an unprivileged program.
- Acting on a target. Lookout only reads; acting on the Mac is [Contain](https://github.com/7ucardie/Contain)'s.

**Flows:** [docs/FLOWS.md](docs/FLOWS.md).

## Part of the Patina suite

Lookout works on its own, and is one of the apps of the [Patina suite](https://7ucardie.github.io/Patina/):
Redline (processes), RustDU (disk), Hangar (AI coding projects), Ignition (startup items), Spare
(backups), Relay (network), Scout (what stands out), Lookout (other computers and clusters) and
Contain (acting, after asking). [Patina](https://github.com/7ucardie/Patina) runs them in one window,
with one menu bar and links from one app to another. In Lookout on its own, "Part of the Patina suite" at the bottom right of the window lists the
others, opens the ones you have installed and links to the download of the rest; inside Patina it is
not shown. The list is src/suite.rs, the same file in every app.

## Bills of materials

Every CI run stores what the build is made of under its Artifacts (`bom`): an SBOM and a CBOM (the
cryptography the crates and the system programs bring), CycloneDX 1.7, and the SBOM again in 1.6 for
tools that read no newer. They come from Patina's action, `.github/actions/bom`, pinned to a commit;
see [Patina's README](https://github.com/7ucardie/Patina#bills-of-materials). Releases attach them as `lookout-<version>.sbom.cdx.json` and so on, listed in `SHA256SUMS`.

## Layout

```text
src/targets.rs   the list: parsing, checking, saving
src/command.rs   ssh and kubectl command lines, quoting, the runner with a time limit
src/views.rs     each view's command and the table it becomes
src/ecs.rs       ECS: list, then describe in batches
src/denied.rs    which layer refused a request, per cloud
src/session.rs   a session per connected target, on its own thread
src/gui.rs       the window
src/cli.rs       lookout-cli
src/menu.rs      the suite's menu types
packaging/       Lookout.app for a release
```

## From crates.io

Published as `patina-lookout` when a release is made:

```sh
cargo install patina-lookout
```

It installs `lookout` and `lookout-cli`; the library is still called `lookout` in Rust code.

## Support

Free and open source (MIT). [Sponsor on GitHub](https://github.com/sponsors/evandervecht) if it helps you.
