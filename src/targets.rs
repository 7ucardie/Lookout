//! The list of computers and clusters Lookout looks at, one line each in a small file the user can
//! also edit by hand:
//!
//! ```text
//! devbox = ssh devbox
//! web-1 = ssh admin@web-1.internal via bastion
//! prod = kube arn:aws:eks:eu-west-1:111122223333:cluster/prod
//! shop = ecs shop profile prod region eu-west-1
//! ```

use std::path::{Path, PathBuf};

/// A cloud whose own CLI lists what runs there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cloud {
    /// Azure Container Apps, with `az`.
    Azure,
    /// Google Cloud Run, with `gcloud`.
    Google,
    /// STACKIT servers, with `stackit`.
    Stackit,
}

impl Cloud {
    pub fn word(self) -> &'static str {
        match self {
            Cloud::Azure => "azure",
            Cloud::Google => "gcp",
            Cloud::Stackit => "stackit",
        }
    }

    /// What the two settings are called for this cloud, as the file and the sheet name them.
    pub fn keys(self) -> (&'static str, &'static str) {
        match self {
            Cloud::Azure => ("subscription", "group"),
            Cloud::Google => ("project", "region"),
            Cloud::Stackit => ("project", "region"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A machine reached with the user's own `ssh`, so ~/.ssh/config, keys and the agent apply.
    /// `via` is a jump host (`ssh -J`), for a machine behind a proxy.
    Ssh { host: String, via: Option<String> },
    /// A context of the user's kubeconfig: EKS, AKS, GKE or any other cluster.
    Kube { context: String },
    /// An ECS cluster, asked with the user's own `aws` CLI and its profile and region.
    Ecs {
        cluster: String,
        profile: Option<String>,
        region: Option<String>,
    },
    /// Azure, Google Cloud or STACKIT through its own CLI: a subscription or project, and a
    /// resource group or region; either may be left to the CLI's own default.
    Cloud {
        cloud: Cloud,
        scope: Option<String>,
        place: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub kind: Kind,
}

impl Target {
    /// What the list shows under the name.
    pub fn address(&self) -> String {
        match &self.kind {
            Kind::Ssh { host, via: None } => format!("ssh {host}"),
            Kind::Ssh {
                host,
                via: Some(via),
            } => format!("ssh {host} via {via}"),
            Kind::Kube { context } => format!("kubectl {context}"),
            Kind::Ecs { .. } => format!("aws ecs {}", ecs_words(&self.kind)),
            Kind::Cloud { cloud, .. } => {
                let program = match cloud {
                    Cloud::Azure => "az containerapp",
                    Cloud::Google => "gcloud run",
                    Cloud::Stackit => "stackit server",
                };
                format!("{program} {}", cloud_words(&self.kind))
                    .trim_end()
                    .to_string()
            }
        }
    }
}

/// `[<key> <scope>] [<key> <place>]`, as the file and the list write it.
fn cloud_words(kind: &Kind) -> String {
    let Kind::Cloud {
        cloud,
        scope,
        place,
    } = kind
    else {
        return String::new();
    };
    let (a, b) = cloud.keys();
    let mut parts = Vec::new();
    if let Some(s) = scope {
        parts.push(format!("{a} {s}"));
    }
    if let Some(p) = place {
        parts.push(format!("{b} {p}"));
    }
    parts.join(" ")
}

/// `<cluster> [profile <p>] [region <r>]`, as the file and the list write it.
fn ecs_words(kind: &Kind) -> String {
    let Kind::Ecs {
        cluster,
        profile,
        region,
    } = kind
    else {
        return String::new();
    };
    let mut s = cluster.clone();
    if let Some(p) = profile {
        s.push_str(&format!(" profile {p}"));
    }
    if let Some(r) = region {
        s.push_str(&format!(" region {r}"));
    }
    s
}

/// A host, jump host or context goes on a command line: one that starts with `-` would be read as
/// an option, and one with a control character or a newline cannot be a name.
pub fn check_word(what: &str, s: &str) -> Result<(), String> {
    if s.is_empty() {
        return Err(format!("{what} is empty"));
    }
    if s.starts_with('-') {
        return Err(format!("{what} cannot start with -"));
    }
    if s.chars().any(char::is_control) {
        return Err(format!("{what} has a control character"));
    }
    Ok(())
}

pub fn check(t: &Target) -> Result<(), String> {
    check_word("the name", &t.name)?;
    if t.name.contains('=') || t.name.trim() != t.name {
        return Err("the name cannot contain = or start or end with a space".into());
    }
    match &t.kind {
        Kind::Ssh { host, via } => {
            check_word("the host", host)?;
            if host.contains(char::is_whitespace) {
                return Err("the host cannot contain a space".into());
            }
            if let Some(via) = via {
                check_word("the jump host", via)?;
                if via.contains(char::is_whitespace) {
                    return Err("the jump host cannot contain a space".into());
                }
            }
        }
        Kind::Kube { context } => check_word("the context", context)?,
        Kind::Cloud {
            cloud,
            scope,
            place,
        } => {
            if *cloud == Cloud::Stackit && scope.is_none() {
                return Err("a STACKIT target needs its project id".into());
            }
            for w in [scope, place].into_iter().flatten() {
                check_word("a setting", w)?;
                if w.contains(char::is_whitespace) {
                    return Err("a setting cannot contain a space".into());
                }
            }
        }
        Kind::Ecs {
            cluster,
            profile,
            region,
        } => {
            for (what, w) in [
                ("the cluster", Some(cluster)),
                ("the profile", profile.as_ref()),
                ("the region", region.as_ref()),
            ] {
                if let Some(w) = w {
                    check_word(what, w)?;
                    if w.contains(char::is_whitespace) {
                        return Err(format!("{what} cannot contain a space"));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Reads the file. A line that cannot be read is skipped and named, so a typo loses one line, not
/// the list.
pub fn parse(text: &str) -> (Vec<Target>, Vec<String>) {
    let mut out: Vec<Target> = Vec::new();
    let mut bad = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match parse_line(line) {
            Some(t) if check(&t).is_ok() && !out.iter().any(|o| o.name == t.name) => out.push(t),
            _ => bad.push(line.to_string()),
        }
    }
    (out, bad)
}

fn parse_line(line: &str) -> Option<Target> {
    let (name, rest) = line.split_once('=')?;
    let name = name.trim().to_string();
    let rest = rest.trim();
    // A cloud with every setting left to its CLI is one word: `name = azure`.
    let (kind, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let value = value.trim();
    let kind = match kind {
        "ssh" => {
            let words: Vec<&str> = value.split_whitespace().collect();
            match words.as_slice() {
                [host] => Kind::Ssh {
                    host: host.to_string(),
                    via: None,
                },
                [host, "via", via] => Kind::Ssh {
                    host: host.to_string(),
                    via: Some(via.to_string()),
                },
                _ => return None,
            }
        }
        "azure" | "gcp" | "stackit" => {
            let cloud = match kind {
                "azure" => Cloud::Azure,
                "gcp" => Cloud::Google,
                _ => Cloud::Stackit,
            };
            let (a, b) = cloud.keys();
            let words: Vec<&str> = value.split_whitespace().collect();
            let (mut scope, mut place) = (None, None);
            let mut rest = words.as_slice();
            while let [key, v, more @ ..] = rest {
                if *key == a && scope.is_none() {
                    scope = Some(v.to_string());
                } else if *key == b && place.is_none() {
                    place = Some(v.to_string());
                } else {
                    return None;
                }
                rest = more;
            }
            if !rest.is_empty() {
                return None;
            }
            Kind::Cloud {
                cloud,
                scope,
                place,
            }
        }
        "kube" if !value.is_empty() => Kind::Kube {
            context: value.to_string(),
        },
        "ecs" => {
            let words: Vec<&str> = value.split_whitespace().collect();
            let (cluster, mut rest) = words.split_first()?;
            let (mut profile, mut region) = (None, None);
            while let [key, v, more @ ..] = rest {
                match *key {
                    "profile" if profile.is_none() => profile = Some(v.to_string()),
                    "region" if region.is_none() => region = Some(v.to_string()),
                    _ => return None,
                }
                rest = more;
            }
            if !rest.is_empty() {
                return None;
            }
            Kind::Ecs {
                cluster: cluster.to_string(),
                profile,
                region,
            }
        }
        _ => return None,
    };
    Some(Target { name, kind })
}

pub fn render(targets: &[Target]) -> String {
    let mut s = String::from(
        "# Lookout's computers and clusters: name = ssh <host> [via <jump host>], name = kube <context>,\n# or name = ecs <cluster> [profile <profile>] [region <region>]\n",
    );
    for t in targets {
        let what = match &t.kind {
            Kind::Ssh { host, via: None } => format!("ssh {host}"),
            Kind::Ssh {
                host,
                via: Some(via),
            } => format!("ssh {host} via {via}"),
            Kind::Kube { context } => format!("kube {context}"),
            Kind::Ecs { .. } => format!("ecs {}", ecs_words(&t.kind)),
            Kind::Cloud { cloud, .. } => format!("{} {}", cloud.word(), cloud_words(&t.kind))
                .trim_end()
                .to_string(),
        };
        s.push_str(&format!("{} = {what}\n", t.name));
    }
    s
}

/// Lookout's own folder: its list, and the ssh control sockets' folder lives elsewhere (see
/// `command::control_dir`).
pub fn dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Lookout")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("lookout")
    })
}

pub fn file() -> Option<PathBuf> {
    dir().map(|d| d.join("targets"))
}

pub fn load() -> (Vec<Target>, Vec<String>) {
    match file().and_then(|f| std::fs::read_to_string(f).ok()) {
        Some(text) => parse(&text),
        None => (Vec::new(), Vec::new()),
    }
}

/// `bad` are the lines `load` could not read: they go back in, so a typo can still be repaired.
pub fn save(targets: &[Target], bad: &[String]) -> Result<(), String> {
    save_to(&file().ok_or("no home folder")?, targets, bad)
}

fn save_to(file: &Path, targets: &[Target], bad: &[String]) -> Result<(), String> {
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // A list that is there and could not be read was shown as empty: never write over it.
    if let Err(e) = std::fs::read_to_string(file)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("{}: {e}", file.display()));
    }
    let mut text = render(targets);
    for line in bad {
        text.push_str(line);
        text.push('\n');
    }
    let tmp = file.with_extension("new");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_keeps_the_lines_it_could_not_read() {
        let dir = std::env::temp_dir().join(format!("lookout-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("targets");
        let (targets, bad) = parse("devbox = ssh devbox\nweb = shh web\n");
        assert_eq!((targets.len(), bad.len()), (1, 1));
        save_to(&file, &targets, &bad).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(parse(&text), (targets.clone(), bad.clone()));
        assert!(text.contains("web = shh web\n"));
        std::fs::write(&file, b"\xff").unwrap();
        assert!(save_to(&file, &targets, &bad).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"\xff");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn ssh(name: &str, host: &str, via: Option<&str>) -> Target {
        Target {
            name: name.into(),
            kind: Kind::Ssh {
                host: host.into(),
                via: via.map(String::from),
            },
        }
    }

    #[test]
    fn the_file_is_read_and_written_back_the_same() {
        let text = "# comment\n\
                    devbox = ssh devbox\n\
                    web-1 = ssh admin@198.51.100.7 via bastion.example.com\n\
                    prod = kube arn:aws:eks:eu-west-1:111122223333:cluster/prod\n\
                    aks = kube my aks context\n\
                    shop = ecs shop profile prod region eu-west-1\n\
                    jobs = ecs jobs\n\
                    apps = azure subscription 00000000-0000-0000-0000-000000000001 group shop\n\
                    run = gcp project example-project region europe-west4\n\
                    edge = stackit project 00000000-0000-0000-0000-000000000002\n\
                    mine = azure\n";
        let (t, bad) = parse(text);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(t[0], ssh("devbox", "devbox", None));
        assert_eq!(
            t[1],
            ssh("web-1", "admin@198.51.100.7", Some("bastion.example.com"))
        );
        assert_eq!(
            t[3].kind,
            Kind::Kube {
                context: "my aks context".into()
            }
        );
        assert_eq!(
            t[4].kind,
            Kind::Ecs {
                cluster: "shop".into(),
                profile: Some("prod".into()),
                region: Some("eu-west-1".into())
            }
        );
        assert_eq!(t[4].address(), "aws ecs shop profile prod region eu-west-1");
        assert_eq!(t[5].address(), "aws ecs jobs");
        assert_eq!(
            t[6].address(),
            "az containerapp subscription 00000000-0000-0000-0000-000000000001 group shop"
        );
        assert_eq!(
            t[7].address(),
            "gcloud run project example-project region europe-west4"
        );
        assert_eq!(
            t[9].kind,
            Kind::Cloud {
                cloud: Cloud::Azure,
                scope: None,
                place: None
            }
        );
        assert_eq!(t[9].address(), "az containerapp");
        assert_eq!(parse(&render(&t)).0, t);
        let (_, bad) = parse(
            "a = ecs\nb = ecs x profile\nc = ecs x color red\nd = ecs x profile -p\ne = stackit\nf = gcp zone x\ng = kube\n",
        );
        assert_eq!(bad.len(), 7);
        assert_eq!(
            t[1].address(),
            "ssh admin@198.51.100.7 via bastion.example.com"
        );
        assert_eq!(
            t[2].address(),
            "kubectl arn:aws:eks:eu-west-1:111122223333:cluster/prod"
        );
    }

    #[test]
    fn a_bad_line_is_skipped_and_named() {
        let (t, bad) = parse(
            "ok = ssh host\nnope\nx = ftp host\ny = ssh -oProxyCommand=evil\nok = ssh other\nz = ssh a b c\n",
        );
        assert_eq!(t, vec![ssh("ok", "host", None)]);
        assert_eq!(bad.len(), 5);
    }

    #[test]
    fn nothing_that_reads_as_an_option_gets_in() {
        assert!(check(&ssh("a", "-oProxyCommand=x", None)).is_err());
        assert!(check(&ssh("a", "host", Some("-J"))).is_err());
        assert!(check(&ssh("a", "two words", None)).is_err());
        assert!(check(&ssh("a=b", "host", None)).is_err());
        assert!(check(&ssh("a", "host\n", None)).is_err());
        let kube = |c: &str| Target {
            name: "k".into(),
            kind: Kind::Kube { context: c.into() },
        };
        assert!(check(&kube("--kubeconfig=/tmp/x")).is_err());
        assert!(check(&kube("prod")).is_ok());
    }
}
