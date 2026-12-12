//! `lookout-cli`: one view of one computer or cluster from the list, on the command line, and the same
//! for Patina's AI mode (`output`). It only reads, like the window.

use crate::command::{self, Run};
use crate::session;
use crate::targets::{self, Target};
use crate::views::{self, Table, View};

pub const USAGE: &str =
    "lookout-cli: one view of a computer or cluster in Lookout's list, read only

usage:
  lookout-cli                      the list
  lookout-cli <name> [view]        a view of one: overview, processes, disk, network,
                                   startup, findings (computers), nodes, pods, deployments, events (clusters)
                                   or services, tasks (ECS)
  --json                           JSON instead of a table
  -h, --help, -V, --version";

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    List {
        json: bool,
    },
    Show {
        name: String,
        view: Option<View>,
        json: bool,
    },
    Help,
    Version,
}

pub fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut json = false;
    let mut words = Vec::new();
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "--version" => return Ok(Parsed::Version),
            s if s.starts_with('-') => return Err(format!("unknown option {s}\n\n{USAGE}")),
            s => words.push(s.to_string()),
        }
    }
    match words.as_slice() {
        [] => Ok(Parsed::List { json }),
        [name] => Ok(Parsed::Show {
            name: name.clone(),
            view: None,
            json,
        }),
        [name, view] => {
            let v = View::from_key(view).ok_or(format!("unknown view {view}\n\n{USAGE}"))?;
            Ok(Parsed::Show {
                name: name.clone(),
                view: Some(v),
                json,
            })
        }
        _ => Err(format!("too many words\n\n{USAGE}")),
    }
}

/// Columns padded to the widest cell.
pub fn text(t: &Table) -> String {
    let mut width: Vec<usize> = t.columns.iter().map(|c| c.chars().count()).collect();
    for r in &t.rows {
        for (w, c) in width.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    let line = |cells: &[String]| {
        let mut s = String::new();
        for (i, (c, w)) in cells.iter().zip(&width).enumerate() {
            if i + 1 == cells.len() {
                s.push_str(c);
            } else if t.numeric.contains(&i) {
                s.push_str(&format!("{c:>w$}  "));
            } else {
                s.push_str(&format!("{c:<w$}  "));
            }
        }
        s.trim_end().to_string() + "\n"
    };
    let mut s = String::new();
    if t.columns.iter().any(|c| !c.is_empty()) {
        s.push_str(&line(&t.columns));
    }
    for r in &t.rows {
        s.push_str(&line(r));
    }
    if let Some(n) = &t.note {
        s.push_str(&format!("\n{n}\n"));
    }
    s
}

pub fn json(target: &Target, view: View, t: &Table) -> String {
    let rows: Vec<serde_json::Value> = t
        .rows
        .iter()
        .map(|r| {
            serde_json::Value::Object(
                t.columns
                    .iter()
                    .zip(r)
                    .map(|(c, v)| {
                        (
                            if c.is_empty() {
                                "value".into()
                            } else {
                                c.clone()
                            },
                            v.clone().into(),
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    let v = serde_json::json!({
        "target": target.name,
        "address": target.address(),
        "view": view.key(),
        "rows": rows,
        "note": t.note,
    });
    format!("{v}\n")
}

fn list(targets: &[Target], json: bool) -> String {
    if json {
        let v: Vec<serde_json::Value> = targets
            .iter()
            .map(|t| serde_json::json!({"name": t.name, "address": t.address(), "views": views::views_for(&t.kind).iter().map(|v| v.key()).collect::<Vec<_>>()}))
            .collect();
        return format!("{}\n", serde_json::json!({ "targets": v }));
    }
    if targets.is_empty() {
        return "The list is empty: add computers and clusters in Lookout's window.\n".into();
    }
    let mut t = Table {
        columns: vec!["Name".into(), "Reached with".into()],
        ..Default::default()
    };
    t.rows = targets
        .iter()
        .map(|t| vec![t.name.clone(), t.address()])
        .collect();
    text(&t)
}

/// Everything but the terminal: plain, so it is tested with a fake runner and list.
pub fn answer(p: &Parsed, targets: &[Target], run: &dyn Run, now: i64) -> Result<String, String> {
    match p {
        Parsed::Help => Ok(format!("{USAGE}\n")),
        Parsed::Version => Ok(format!("lookout-cli {}\n", env!("CARGO_PKG_VERSION"))),
        Parsed::List { json } => Ok(list(targets, *json)),
        Parsed::Show {
            name,
            view,
            json: as_json,
        } => {
            let t = targets
                .iter()
                .find(|t| t.name == *name)
                .ok_or(format!("{name} is not in Lookout's list"))?;
            let view = view.unwrap_or(views::views_for(&t.kind)[0]);
            let table = session::fetch(t, view, run, now).map_err(|p| match &p.denied {
                Some(d) => format!("{}\n{}\n\n{}", d.title(), d.meaning(), p.text),
                None => p.text,
            })?;
            Ok(if *as_json {
                json(t, view, &table)
            } else {
                text(&table)
            })
        }
    }
}

/// For Patina's AI mode: the same as the command line, without a terminal.
pub fn output(args: &[String]) -> Result<String, String> {
    let p = parse(args)?;
    if matches!(p, Parsed::Help | Parsed::Version) {
        return Err("help and version are for the terminal".into());
    }
    let (targets, _) = targets::load();
    answer(
        &p,
        &targets,
        &command::System::default(),
        session::unix_now(),
    )
}

pub fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (targets, bad) = targets::load();
    for line in bad {
        eprintln!("lookout-cli: skipped a line of the list: {line}");
    }
    let result = parse(&args).and_then(|p| {
        answer(
            &p,
            &targets,
            &command::System::default(),
            session::unix_now(),
        )
    });
    match result {
        Ok(s) => {
            print!("{s}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("lookout-cli: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::targets::Kind;

    struct Fake(Result<String, String>);
    impl Run for Fake {
        fn run(&self, _: &[String]) -> Result<String, String> {
            self.0.clone()
        }
    }

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    fn list_of() -> Vec<Target> {
        vec![Target {
            name: "prod".into(),
            kind: Kind::Kube {
                context: "prod".into(),
            },
        }]
    }

    #[test]
    fn arguments() {
        assert_eq!(parse(&[]).unwrap(), Parsed::List { json: false });
        assert_eq!(
            parse(&a(&["prod", "pods", "--json"])).unwrap(),
            Parsed::Show {
                name: "prod".into(),
                view: Some(View::Pods),
                json: true
            }
        );
        assert!(parse(&a(&["prod", "secrets"])).is_err());
        assert!(parse(&a(&["--exec"])).is_err());
        assert!(parse(&a(&["a", "b", "c"])).is_err());
    }

    #[test]
    fn a_view_as_text_and_json() {
        let pods = r#"{"items":[{"metadata":{"namespace":"shop","name":"api-1"},"spec":{"containers":[{}]},"status":{"phase":"Running","containerStatuses":[{"ready":true,"restartCount":0}]}}]}"#;
        let p = parse(&a(&["prod", "pods"])).unwrap();
        let out = answer(&p, &list_of(), &Fake(Ok(pods.into())), 0).unwrap();
        assert!(
            out.starts_with("Namespace  Name   Ready  Status   Restarts  Node  Age\n"),
            "{out}"
        );
        assert!(out.contains("shop       api-1  1/1    Running         0"));
        let p = parse(&a(&["prod", "pods", "--json"])).unwrap();
        let out = answer(&p, &list_of(), &Fake(Ok(pods.into())), 0).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["rows"][0]["Name"], "api-1");
        assert_eq!(v["address"], "kubectl prod");
        let p = parse(&a(&["prod"])).unwrap();
        let err = answer(
            &p,
            &list_of(),
            &Fake(Err(
                "error: You must be logged in to the server (Unauthorized)".into(),
            )),
            0,
        )
        .unwrap_err();
        assert!(err.starts_with("Not logged in"), "{err}");
        assert!(
            answer(
                &parse(&a(&["nope"])).unwrap(),
                &list_of(),
                &Fake(Ok(String::new())),
                0
            )
            .is_err()
        );
        let l = answer(
            &Parsed::List { json: false },
            &list_of(),
            &Fake(Ok(String::new())),
            0,
        )
        .unwrap();
        assert_eq!(l, "Name  Reached with\nprod  kubectl prod\n");
    }
}
