//! How a question reaches a target: the command lines, built by plain functions, and the one place
//! that runs them. Everything goes through the user's own tools (`ssh`, `kubectl`), so their
//! config, keys, proxies and cloud logins apply, and Lookout keeps no secret of its own.

use crate::targets::{Cloud, Kind, Target};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runs a command line and returns what it printed. A trait so the sessions and the CLI are tested
/// with a fake.
pub trait Run: Send + Sync {
    fn run(&self, argv: &[String]) -> Result<String, String>;

    /// The first of these programs that is not installed on this Mac. Fakes have them all.
    fn first_missing<'a>(&self, _programs: &[&'a str]) -> Option<&'a str> {
        None
    }
}

/// Quotes one word for the remote shell that `ssh` hands its command to.
pub fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@+%".contains(c))
    {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// Where ssh keeps one shared connection per target, so asking every few seconds does not log in
/// every few seconds. Short, because a socket path may be at most 104 bytes on macOS.
pub fn control_dir() -> PathBuf {
    let user = std::env::var("USER").unwrap_or_else(|_| "me".into());
    std::env::temp_dir().join(format!("lookout-{user}"))
}

/// The options every ssh call gets. BatchMode: ssh never asks for a password or a host key; a
/// target that needs one says so instead, and the user logs in once in a terminal.
fn ssh_options(control: &Path) -> Vec<String> {
    let mut v = Vec::new();
    for o in [
        "BatchMode=yes".to_string(),
        "ConnectTimeout=10".into(),
        "ServerAliveInterval=15".into(),
        "ControlMaster=auto".into(),
        format!("ControlPath={}/%C", control.display()),
        "ControlPersist=60".into(),
    ] {
        v.push("-o".into());
        v.push(o);
    }
    v
}

/// `ssh … host -- <remote command>`. The remote side gets one shell line, so each word is quoted;
/// `~/.cargo/bin` and `~/.local/bin` are put on its PATH because a non-login shell often lacks them,
/// and that is where `cargo install` and the release archives put the suite's command lines.
pub fn ssh_argv(host: &str, via: Option<&str>, control: &Path, remote: &[&str]) -> Vec<String> {
    let mut v = vec!["ssh".to_string()];
    v.extend(ssh_options(control));
    v.push("-T".into());
    if let Some(via) = via {
        v.push("-J".into());
        v.push(via.into());
    }
    v.push(host.into());
    v.push("--".into());
    let line: Vec<String> = remote.iter().map(|w| quote(w)).collect();
    v.push(format!(
        "PATH=\"$HOME/.cargo/bin:$HOME/.local/bin:$PATH\" {}",
        line.join(" ")
    ));
    v
}

/// A shell script for the remote side, for the overview, which needs a few small commands at once.
pub fn ssh_script_argv(host: &str, via: Option<&str>, control: &Path, script: &str) -> Vec<String> {
    ssh_argv(host, via, control, &["sh", "-c", script])
}

/// Closes the shared connection when the user disconnects, instead of leaving it for a minute.
pub fn ssh_close_argv(host: &str, via: Option<&str>, control: &Path) -> Vec<String> {
    let mut v = vec!["ssh".to_string()];
    v.extend(ssh_options(control));
    if let Some(via) = via {
        v.push("-J".into());
        v.push(via.into());
    }
    v.extend(["-O".into(), "exit".into(), host.into()]);
    v
}

/// The kubectl verbs Lookout uses. Anything else, `exec` and `delete` above all, is refused before
/// it runs, whatever asks for it.
pub const KUBE_VERBS: [&str; 3] = ["get", "top", "logs"];

pub fn kubectl_argv(context: &str, args: &[&str]) -> Result<Vec<String>, String> {
    match args.first() {
        Some(verb) if KUBE_VERBS.contains(verb) => {}
        Some(verb) if *verb == "config" && args.get(1) == Some(&"get-contexts") => {}
        other => {
            return Err(format!(
                "kubectl {} is not something Lookout runs",
                other.unwrap_or(&"")
            ));
        }
    }
    let mut v = vec![
        "kubectl".to_string(),
        "--context".into(),
        context.into(),
        "--request-timeout=20s".into(),
    ];
    v.extend(args.iter().map(|a| a.to_string()));
    Ok(v)
}

/// `aws <service> <operation> …` for reading only: an operation that does not start with `list-` or
/// `describe-` is refused before it runs. `--no-cli-pager` because nothing can page a pipe.
pub fn aws_argv(
    profile: Option<&str>,
    region: Option<&str>,
    service: &str,
    operation: &str,
    args: &[&str],
) -> Result<Vec<String>, String> {
    if !(operation.starts_with("list-") || operation.starts_with("describe-")) {
        return Err(format!(
            "aws {service} {operation} is not something Lookout runs"
        ));
    }
    let mut v = vec!["aws".to_string(), service.into(), operation.into()];
    v.extend(args.iter().map(|a| a.to_string()));
    if let Some(p) = profile {
        v.extend(["--profile".into(), p.into()]);
    }
    if let Some(r) = region {
        v.extend(["--region".into(), r.into()]);
    }
    v.extend(["--output".into(), "json".into(), "--no-cli-pager".into()]);
    Ok(v)
}

/// A cloud CLI's command for reading only: the last command word must be `list`, `show` or
/// `describe`, so a create, delete, update or restart can never be built here.
pub fn read_argv(program: &str, command: &[&str], flags: &[String]) -> Result<Vec<String>, String> {
    match command.last() {
        Some(verb) if ["list", "show", "describe"].contains(verb) => {}
        _ => {
            return Err(format!(
                "{program} {} is not something Lookout runs",
                command.join(" ")
            ));
        }
    }
    let mut v = vec![program.to_string()];
    v.extend(command.iter().map(|w| w.to_string()));
    v.extend(flags.iter().cloned());
    Ok(v)
}

/// What a cloud target lists, with its own CLI and its own flags for the scope and place.
pub fn cloud_argv(
    cloud: Cloud,
    scope: Option<&str>,
    place: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut flags = Vec::new();
    let mut flag = |name: &str, v: Option<&str>| {
        if let Some(v) = v {
            flags.push(name.to_string());
            flags.push(v.to_string());
        }
    };
    match cloud {
        Cloud::Azure => {
            flag("--subscription", scope);
            flag("--resource-group", place);
            flags.extend([
                "--output".into(),
                "json".into(),
                "--only-show-errors".into(),
            ]);
            read_argv("az", &["containerapp", "list"], &flags)
        }
        Cloud::Google => {
            flag("--project", scope);
            flag("--region", place);
            flags.extend(["--format=json".into(), "--quiet".into()]);
            read_argv("gcloud", &["run", "services", "list"], &flags)
        }
        Cloud::Stackit => {
            flag("--project-id", scope);
            flag("--region", place);
            flags.extend(["--output-format".into(), "json".into()]);
            read_argv("stackit", &["server", "list"], &flags)
        }
    }
}

/// The names of a cluster ARN list, for the Add sheet: `…:cluster/shop` is `shop`.
pub fn parse_clusters(text: &str) -> Result<Vec<String>, String> {
    let v: serde_json::Value = serde_json::from_str(text.trim()).map_err(|e| e.to_string())?;
    Ok(v["clusterArns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str())
        .map(|a| a.rsplit('/').next().unwrap_or(a).to_string())
        .collect())
}

/// The last lines of a pod's logs, all containers, with times. Not `describe`: it prints the
/// environment variables written in the pod's spec, which often hold secrets.
pub fn pod_logs_argv(context: &str, namespace: &str, pod: &str) -> Result<Vec<String>, String> {
    crate::targets::check_word("the namespace", namespace)?;
    crate::targets::check_word("the pod", pod)?;
    kubectl_argv(
        context,
        &[
            "logs",
            "--namespace",
            namespace,
            pod,
            "--all-containers",
            "--tail=200",
            "--timestamps",
            "--prefix",
        ],
    )
}

/// The events of one pod, newest last as kubectl sorts them.
pub fn pod_events_argv(context: &str, namespace: &str, pod: &str) -> Result<Vec<String>, String> {
    crate::targets::check_word("the namespace", namespace)?;
    crate::targets::check_word("the pod", pod)?;
    let selector = format!("--field-selector=involvedObject.name={pod}");
    kubectl_argv(
        context,
        &[
            "get",
            "events",
            "--namespace",
            namespace,
            &selector,
            "-o",
            "json",
        ],
    )
}

/// The contexts in the user's kubeconfig, for the Add sheet.
pub fn kube_contexts_argv() -> Vec<String> {
    ["kubectl", "config", "get-contexts", "-o", "name"]
        .map(String::from)
        .to_vec()
}

pub fn parse_contexts(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// The command line that closes a target's session, if it has one.
pub fn close_argv(t: &Target) -> Option<Vec<String>> {
    match &t.kind {
        Kind::Ssh { host, via } => Some(ssh_close_argv(host, via.as_deref(), &control_dir())),
        Kind::Kube { .. } | Kind::Ecs { .. } | Kind::Cloud { .. } => None,
    }
}

/// Where to look for ssh, kubectl and the cloud CLIs that kubectl calls for a token (`aws`, `az`,
/// `gke-gcloud-auth-plugin`). An app opened from the Finder gets launchd's short PATH, not the
/// shell's, so the usual install places come after it.
pub fn search_path(home: &Path, path: Option<&str>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path
        .unwrap_or("")
        .split(':')
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .collect();
    for d in [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
    ] {
        dirs.push(PathBuf::from(d));
    }
    for d in [
        ".local/bin",
        ".krew/bin",
        ".rd/bin",
        "google-cloud-sdk/bin",
        ".cargo/bin",
    ] {
        dirs.push(home.join(d));
    }
    let mut seen = Vec::new();
    dirs.retain(|d| {
        let new = !seen.contains(d);
        seen.push(d.clone());
        new
    });
    dirs
}

/// The real thing: runs the command with a time limit and no terminal, so nothing can stop to ask.
pub struct System {
    pub timeout: Duration,
}

impl Default for System {
    fn default() -> Self {
        System {
            timeout: Duration::from_secs(60),
        }
    }
}

impl Run for System {
    fn first_missing<'a>(&self, programs: &[&'a str]) -> Option<&'a str> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let dirs = search_path(&home, std::env::var("PATH").ok().as_deref());
        crate::tools::first_missing(programs, &dirs, Path::is_file)
    }

    fn run(&self, argv: &[String]) -> Result<String, String> {
        let (program, args) = argv.split_first().ok_or("nothing to run")?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let path = std::env::join_paths(search_path(&home, std::env::var("PATH").ok().as_deref()))
            .map_err(|e| e.to_string())?;
        if program == "ssh" {
            let dir = control_dir();
            let _ = std::fs::create_dir_all(&dir);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            }
        }
        let mut child = Command::new(program)
            .args(args)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not start {program}: {e}"))?;
        // Read both pipes on threads: a big answer would otherwise fill one and stall the child.
        let mut out = child.stdout.take().ok_or("no output")?;
        let mut err = child.stderr.take().ok_or("no output")?;
        let out = std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = std::io::Read::read_to_end(&mut out, &mut s);
            s
        });
        let err = std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = std::io::Read::read_to_end(&mut err, &mut s);
            s
        });
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break s;
            }
            if start.elapsed() > self.timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{program} did not answer within {} s",
                    self.timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let out = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
        let err = String::from_utf8_lossy(&err.join().unwrap_or_default())
            .trim()
            .to_string();
        if status.success() {
            Ok(out)
        } else if err.is_empty() {
            Err(format!("{program} exited with {status}"))
        } else {
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted_for_the_remote_shell() {
        assert_eq!(quote("redline-cli"), "redline-cli");
        assert_eq!(quote("--json"), "--json");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote("$(rm -rf ~)"), "'$(rm -rf ~)'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn ssh_asks_once_per_target_and_never_for_a_password() {
        let v = ssh_argv(
            "admin@198.51.100.7",
            Some("bastion"),
            Path::new("/tmp/lookout-me"),
            &["redline-cli", "--json", "-n", "200"],
        );
        let s = v.join(" ");
        assert!(s.starts_with("ssh -o BatchMode=yes"), "{s}");
        assert!(s.contains("-o ControlPath=/tmp/lookout-me/%C -o ControlPersist=60"));
        assert!(s.contains("-T -J bastion admin@198.51.100.7 -- "));
        assert_eq!(
            v.last().unwrap(),
            "PATH=\"$HOME/.cargo/bin:$HOME/.local/bin:$PATH\" redline-cli --json -n 200"
        );
        let c = ssh_close_argv("devbox", None, Path::new("/tmp/l")).join(" ");
        assert!(c.ends_with("-O exit devbox"), "{c}");
        let sc = ssh_script_argv("devbox", None, Path::new("/tmp/l"), "uname -a; uptime");
        assert!(sc.last().unwrap().ends_with("sh -c 'uname -a; uptime'"));
    }

    #[test]
    fn kubectl_only_reads() {
        let v = kubectl_argv("prod", &["get", "pods", "-A", "-o", "json"]).unwrap();
        assert_eq!(
            v.join(" "),
            "kubectl --context prod --request-timeout=20s get pods -A -o json"
        );
        for bad in [
            &["describe", "pod", "x"][..],
            &["exec", "pod", "--", "sh"],
            &["delete", "pod", "x"],
            &["scale", "deploy/x"],
            &["config", "use-context", "x"],
            &[],
        ] {
            assert!(kubectl_argv("prod", bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            pod_logs_argv("prod", "shop", "api-1").unwrap().join(" "),
            "kubectl --context prod --request-timeout=20s logs --namespace shop api-1 --all-containers --tail=200 --timestamps --prefix"
        );
        assert!(pod_logs_argv("prod", "shop", "--all").is_err());
        assert!(
            pod_events_argv("prod", "shop", "api-1")
                .unwrap()
                .join(" ")
                .contains("--field-selector=involvedObject.name=api-1")
        );
        assert_eq!(
            parse_contexts("prod\n arn:aws:eks:eu-west-1:111122223333:cluster/x \n\n"),
            vec!["prod", "arn:aws:eks:eu-west-1:111122223333:cluster/x"]
        );
    }

    #[test]
    fn aws_only_lists_and_describes() {
        let v = aws_argv(
            Some("prod"),
            Some("eu-west-1"),
            "ecs",
            "list-services",
            &["--cluster", "shop"],
        )
        .unwrap();
        assert_eq!(
            v.join(" "),
            "aws ecs list-services --cluster shop --profile prod --region eu-west-1 --output json --no-cli-pager"
        );
        for op in [
            "update-service",
            "stop-task",
            "execute-command",
            "run-task",
            "delete-cluster",
        ] {
            assert!(aws_argv(None, None, "ecs", op, &[]).is_err(), "{op}");
        }
        assert_eq!(
            parse_clusters(r#"{"clusterArns":["arn:aws:ecs:eu-west-1:111122223333:cluster/shop","arn:aws:ecs:eu-west-1:111122223333:cluster/jobs"]}"#).unwrap(),
            vec!["shop", "jobs"]
        );
    }

    #[test]
    fn each_cloud_only_lists() {
        let az = cloud_argv(
            Cloud::Azure,
            Some("00000000-0000-0000-0000-000000000001"),
            Some("shop"),
        )
        .unwrap();
        assert_eq!(
            az.join(" "),
            "az containerapp list --subscription 00000000-0000-0000-0000-000000000001 --resource-group shop --output json --only-show-errors"
        );
        let run = cloud_argv(Cloud::Google, None, Some("europe-west4")).unwrap();
        assert_eq!(
            run.join(" "),
            "gcloud run services list --region europe-west4 --format=json --quiet"
        );
        let st = cloud_argv(Cloud::Stackit, Some("p-1"), None).unwrap();
        assert_eq!(
            st.join(" "),
            "stackit server list --project-id p-1 --output-format json"
        );
        for bad in [
            &["containerapp", "delete"][..],
            &["vm", "restart"],
            &["run", "deploy"],
            &[],
        ] {
            assert!(read_argv("az", bad, &[]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn tools_are_found_beyond_launchds_path() {
        let d = search_path(Path::new("/Users/me"), Some("/usr/bin:/bin"));
        assert_eq!(d[0], PathBuf::from("/usr/bin"));
        assert_eq!(d.iter().filter(|p| p.ends_with("usr/bin")).count(), 1);
        assert!(d.contains(&PathBuf::from("/opt/homebrew/bin")));
        assert!(d.contains(&PathBuf::from("/Users/me/.krew/bin")));
    }

    #[cfg(unix)]
    #[test]
    fn the_system_runner_returns_output_errors_and_stops_a_slow_one() {
        let sys = System::default();
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(sys.run(&argv(&["echo", "hi"])).unwrap(), "hi\n");
        assert_eq!(
            sys.run(&argv(&["sh", "-c", "echo no >&2; exit 3"]))
                .unwrap_err(),
            "no"
        );
        let slow = System {
            timeout: Duration::from_millis(200),
        };
        assert!(
            slow.run(&argv(&["sleep", "5"]))
                .unwrap_err()
                .contains("did not answer")
        );
    }
}
