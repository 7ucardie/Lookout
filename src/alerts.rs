//! What deserves a nudge: a pod in a crash loop, a node not ready, a disk nearly full, a service
//! running fewer copies than it should. Read from the same tables the window shows, so a nudge never
//! asks anything of its own. New ones become a notification of the system; the window lists them all.

use crate::views::{Table, View};

/// The alerts in one view's table, each a sentence that names what and where.
pub fn find(view: View, t: &Table) -> Vec<String> {
    let col = |name: &str| t.columns.iter().position(|c| c == name);
    let cell =
        |r: &[String], i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
    let mut out = Vec::new();
    match view {
        View::Pods => {
            let (ns, name, status) = (col("Namespace"), col("Name"), col("Status"));
            for r in &t.rows {
                let s = cell(r, status);
                if [
                    "CrashLoopBackOff",
                    "ImagePullBackOff",
                    "ErrImagePull",
                    "Error",
                    "OOMKilled",
                    "Failed",
                ]
                .contains(&s.as_str())
                {
                    out.push(format!("pod {}/{} is {s}", cell(r, ns), cell(r, name)));
                }
            }
        }
        View::Nodes => {
            let (name, status) = (col("Name"), col("Status"));
            for r in &t.rows {
                if !cell(r, status).starts_with("Ready") {
                    out.push(format!("node {} is {}", cell(r, name), cell(r, status)));
                }
            }
        }
        View::Deployments => {
            let (ns, name, ready) = (col("Namespace"), col("Name"), col("Ready"));
            for r in &t.rows {
                if let Some((have, want)) = cell(r, ready).split_once('/')
                    && have != want
                {
                    out.push(format!(
                        "deployment {}/{} has {have} of {want} ready",
                        cell(r, ns),
                        cell(r, name)
                    ));
                }
            }
        }
        View::Disk => {
            let (mount, full) = (col("Mount"), col("Full"));
            for r in &t.rows {
                let pct: f64 = cell(r, full).trim_end_matches(" %").parse().unwrap_or(0.0);
                if pct >= 90.0 {
                    out.push(format!("{} is {pct:.0} % full", cell(r, mount)));
                }
            }
        }
        View::Services => {
            let (name, running, desired) = (col("Name"), col("Running"), col("Desired"));
            for r in &t.rows {
                let (have, want) = (cell(r, running), cell(r, desired));
                if have.parse::<u64>().unwrap_or(0) < want.parse::<u64>().unwrap_or(0) {
                    out.push(format!("service {} runs {have} of {want}", cell(r, name)));
                }
            }
        }
        View::ContainerApps => {
            let (name, running) = (col("Name"), col("Running"));
            for r in &t.rows {
                let s = cell(r, running);
                if !s.is_empty() && s != "Running" {
                    out.push(format!("container app {} is {s}", cell(r, name)));
                }
            }
        }
        View::CloudRun => {
            let (name, ready) = (col("Name"), col("Ready"));
            for r in &t.rows {
                let s = cell(r, ready);
                if s.starts_with("Not ready") {
                    out.push(format!(
                        "Cloud Run service {} is {}",
                        cell(r, name),
                        s.to_lowercase()
                    ));
                }
            }
        }
        View::Findings => {
            let (level, what) = (col("Level"), col("What"));
            for r in &t.rows {
                if cell(r, level) == "stands out" {
                    out.push(format!("{} stands out", cell(r, what)));
                }
            }
        }
        _ => {}
    }
    out
}

/// The alerts that were not there last time: these get a notification.
pub fn new_since<'a>(before: &[String], now: &'a [String]) -> Vec<&'a String> {
    now.iter().filter(|a| !before.contains(a)).collect()
}

/// A notification of the system, through a program that ships with it. The text goes in as an
/// argument, never into the script, so nothing in a pod's name can run as AppleScript.
pub fn notify_argv(title: &str, text: &str) -> Vec<String> {
    if cfg!(target_os = "macos") {
        [
            "osascript",
            "-e",
            "on run argv",
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
            "-e",
            "end run",
            title,
            text,
        ]
        .map(String::from)
        .to_vec()
    } else {
        ["notify-send", title, text].map(String::from).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(columns: &[&str], rows: &[&[&str]]) -> Table {
        Table {
            columns: columns.iter().map(|c| c.to_string()).collect(),
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| c.to_string()).collect())
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn what_deserves_a_nudge() {
        let pods = table(
            &[
                "Namespace",
                "Name",
                "Ready",
                "Status",
                "Restarts",
                "Node",
                "Age",
            ],
            &[
                &["shop", "api-1", "0/1", "CrashLoopBackOff", "7", "n", "1h"],
                &["shop", "web-1", "1/1", "Running", "0", "n", "1h"],
            ],
        );
        assert_eq!(
            find(View::Pods, &pods),
            vec!["pod shop/api-1 is CrashLoopBackOff"]
        );
        let nodes = table(
            &["Name", "Status"],
            &[
                &["node-1", "NotReady"],
                &["node-2", "Ready,SchedulingDisabled"],
            ],
        );
        assert_eq!(find(View::Nodes, &nodes), vec!["node node-1 is NotReady"]);
        let disk = table(&["Mount", "Full"], &[&["/", "93 %"], &["/data", "40 %"]]);
        assert_eq!(find(View::Disk, &disk), vec!["/ is 93 % full"]);
        let svc = table(
            &["Name", "Running", "Desired"],
            &[&["api", "2", "3"], &["web", "2", "2"]],
        );
        assert_eq!(find(View::Services, &svc), vec!["service api runs 2 of 3"]);
        let deps = table(&["Namespace", "Name", "Ready"], &[&["shop", "api", "2/3"]]);
        assert_eq!(
            find(View::Deployments, &deps),
            vec!["deployment shop/api has 2 of 3 ready"]
        );
        let run = table(&["Name", "Ready"], &[&["web", "Not ready: RevisionFailed"]]);
        assert_eq!(
            find(View::CloudRun, &run),
            vec!["Cloud Run service web is not ready: revisionfailed"]
        );
        assert!(find(View::Processes, &pods).is_empty());
    }

    #[test]
    fn only_new_ones_notify_and_the_text_stays_an_argument() {
        let before = vec!["a".to_string()];
        let now = vec!["a".to_string(), "b".to_string()];
        assert_eq!(new_since(&before, &now), vec![&"b".to_string()]);
        let v = notify_argv("Lookout", "pod \" & do shell script \"x");
        assert_eq!(v.last().unwrap(), "pod \" & do shell script \"x");
    }
}
