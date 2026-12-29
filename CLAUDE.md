# Lookout

The user's other computers and clusters next to their Mac, many at once: Rust (edition 2024), the same
stack as [Redline](https://github.com/7ucardie/Redline). A library with a window (`lookout`, and
`App::embedded` for Patina) and `lookout-cli`.

## Checks

Run all three before saying a change works, and quote their result:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

They run on macOS and Linux alike: Lookout runs `ssh` and `kubectl` and reads what they print, and
the tests use a fake `command::Run` and fixtures. Keep parsing in plain functions with a fixture test:
`targets::parse`, `render`, `check`, `command::quote`, `ssh_argv`, `kubectl_argv`, `parse_contexts`,
`search_path`, `aws_argv`, `read_argv`, `cloud_argv`, `pod_logs_argv`, `pod_events_argv`, `parse_clusters`, `ecs::fetch` (with a fake per operation), `views::argv`, `parse` (every view), `parse_time`, `age`, `merge`, `filter`,
`sort_rows`, `alerts::find`, `new_since`, `notify_argv`, `trends::parse`, `days_to_full`, `number`,
`tools::first_missing`, `missing_from_error`, `install_hint`, `denied::explain` (a fixture per cloud and layer), `session::fetch`, `cli::parse`,
`answer`, and for the window `item_actions`, `wanted`, `menus`. Fixtures use documentation addresses
(192.0.2.x, 198.51.100.x, 203.0.113.x, 2001:db8::), example.com and account 111122223333, never real
ones.

## Rules

- Code by [ponytail](https://github.com/DietrichGebert/ponytail): the smallest change that fully solves the task.
  In this order: leave it out, reuse what is here, std or macOS itself, a crate already in Cargo.toml, and only
  then new code. No new dependency for a few lines, no option or abstraction nobody asked for; deleting beats
  adding. Never cut checks on input from outside, errors that would lose data, security, accessibility or tests.
- Lookout only reads. The command lines are fixed in `views::argv` and `ecs::fetch`: the suite's CLIs
  over ssh (never `--args`), `kubectl get` and `aws ecs list-*`/`describe-*`. `command::kubectl_argv`
  refuses every verb but `get` and `top`, and `command::aws_argv` every operation but `list-*` and
  `describe-*`, so `exec`, `delete`, `scale`, `apply`, `execute-command` and `update-service` can never
  run, whoever asks. The cloud CLIs go through `command::read_argv`, which refuses a command whose
  last word is not `list`, `show` or `describe`. kubectl may also run `logs` for one pod; never
  `describe`, which prints a pod spec's environment variables.
- It reaches a target only through the user's own tools (`ssh`, `kubectl`, `aws` and the cloud CLIs
  kubectl calls for a token), so their config, keys, proxies and logins apply. Lookout stores no secret and
  never asks for a password: ssh runs with `BatchMode=yes`.
- A host, jump host, context, cluster, profile or region never starts with `-` and has no control character (`targets::check`),
  so it cannot pass for an option; words for the remote shell go through `command::quote`.
- Nothing leaves the Mac but these commands to the targets the user added. No lookup online of its own.
- The window never waits: each connected target has a `session::Session` on its own thread, asking
  only for the views on screen (and once on connecting); off screen every session idles.
- Alerts come from the tables already shown (`alerts::find`); a notification is `osascript` (or
  `notify-send`) with the text as an argument, never inside the script. Trends store only disk
  numbers already shown, in `disk-history`; nothing is asked for them.
- A tool missing on this Mac is said before anything runs (`Run::first_missing` with
  `tools::needed`), with how to install it; fakes in tests have every tool.
- A refusal is explained by `denied::explain`: which layer refused (the user's role, an
  organization rule such as an AWS SCP, an Azure Policy or deny assignment, a Google Cloud org policy
  or VPC Service Controls perimeter, a permissions boundary, the cluster's RBAC) and who can change it.
  When the message does not say, it says so; never guess a layer. After a refusal by ssh itself (no key, the
  agent, the host key) a session waits for the user (`Denied::needs_the_user`): each try can open an
  approval window of a password manager.
- The right-click menu of a target, the Target menu and the buttons above the view come from
  `item_actions`. An action is a line there.
- Embedded it never sets visuals; Patina owns the look. `App::embedded`, `logic`, `ui`, `menus`,
  `menu_action`, `take_links` and `show_search` are what Patina builds against: change them together
  with Patina. src/menu.rs keeps the other apps' menu types field for field.
- src/suite.rs is the Patina suite as an app on its own shows it, the same file in every app: change
  it in all of them at once. Its window and entry are only in the standalone window, never embedded.
- Comment only the why. Update README.md when a target kind, view, layer, option or script changes.
