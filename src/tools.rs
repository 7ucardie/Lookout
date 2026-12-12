//! Which of the user's own tools a target needs on this Mac, and how to install one that is missing.
//! Checked before a session asks anything, so a missing `aws` reads "aws is not installed" and not a
//! confusing error from kubectl; and read from the error when kubectl's login plugin is missing.

use crate::targets::Kind;
use std::path::{Path, PathBuf};

/// The programs a target needs on this Mac, the first one being the one Lookout runs.
pub fn needed(kind: &Kind) -> &'static [&'static str] {
    match kind {
        Kind::Ssh { .. } => &["ssh"],
        Kind::Kube { .. } => &["kubectl"],
        Kind::Ecs { .. } => &["aws"],
        Kind::Cloud { cloud, .. } => match cloud {
            crate::targets::Cloud::Azure => &["az"],
            crate::targets::Cloud::Google => &["gcloud"],
            crate::targets::Cloud::Stackit => &["stackit"],
        },
    }
}

/// How to install a program on a Mac, for the ones Lookout and kubectl's logins use.
pub fn install_hint(program: &str) -> Option<&'static str> {
    Some(match program {
        "kubectl" => "brew install kubectl",
        "aws" => "brew install awscli",
        "az" => "brew install azure-cli",
        "kubelogin" => "brew install Azure/kubelogin/kubelogin",
        "gcloud" => "brew install --cask google-cloud-sdk",
        "gke-gcloud-auth-plugin" => "gcloud components install gke-gcloud-auth-plugin",
        "stackit" => "brew install stackitcloud/tap/stackit",
        "aws-iam-authenticator" => "brew install aws-iam-authenticator",
        "oci" => "brew install oci-cli",
        "doctl" => "brew install doctl",
        _ => return None,
    })
}

/// The first of `needed` that is in none of `dirs`.
pub fn first_missing<'a>(
    needed: &[&'a str],
    dirs: &[PathBuf],
    is_file: impl Fn(&Path) -> bool,
) -> Option<&'a str> {
    needed
        .iter()
        .copied()
        .find(|p| !dirs.iter().any(|d| is_file(&d.join(p))))
}

/// kubectl runs a plugin for the login of most managed clusters (`aws` for EKS, `kubelogin` for AKS,
/// `gke-gcloud-auth-plugin` for GKE); when it is missing kubectl says so in its own words.
pub fn missing_from_error(err: &str) -> Option<String> {
    // The quoted form first: its "executable file not found" would read as a program named "file".
    for (start, end) in [
        ("exec: \"", "\": executable file not found"),
        ("exec: executable ", " not found"),
    ] {
        if let Some(at) = err.find(start) {
            let rest = &err[at + start.len()..];
            if let Some(stop) = rest.find(end) {
                let name = rest[..stop].trim().trim_matches('"');
                let name = name.rsplit('/').next().unwrap_or(name);
                if !name.is_empty() && !name.contains(' ') {
                    return Some(name.to_string());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_needs_its_tool() {
        let ecs = Kind::Ecs {
            cluster: "shop".into(),
            profile: None,
            region: None,
        };
        assert_eq!(needed(&ecs), ["aws"]);
        let kube = Kind::Kube {
            context: "prod".into(),
        };
        assert_eq!(needed(&kube), ["kubectl"]);
        for p in [
            "kubectl",
            "aws",
            "az",
            "gcloud",
            "kubelogin",
            "gke-gcloud-auth-plugin",
            "stackit",
        ] {
            assert!(install_hint(p).is_some(), "{p}");
        }
        assert_eq!(install_hint("ssh"), None);
    }

    #[test]
    fn a_missing_tool_is_found_on_no_path() {
        let dirs = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/bin"),
        ];
        let has = |p: &Path| {
            p == Path::new("/usr/bin/ssh") || p == Path::new("/opt/homebrew/bin/kubectl")
        };
        assert_eq!(first_missing(&["kubectl"], &dirs, has), None);
        assert_eq!(first_missing(&["ssh", "aws"], &dirs, has), Some("aws"));
    }

    #[test]
    fn kubectls_login_plugin_is_named_from_its_error() {
        let eks = "E1212 10:00:00 memcache.go:265] couldn't get current server API group list: Get \"https://example.com/api\": getting credentials: exec: executable aws not found\n\nIt looks like you are trying to use a client-go credential plugin that is not installed.";
        assert_eq!(missing_from_error(eks).as_deref(), Some("aws"));
        let gke = "getting credentials: exec: executable gke-gcloud-auth-plugin not found";
        assert_eq!(
            missing_from_error(gke).as_deref(),
            Some("gke-gcloud-auth-plugin")
        );
        let path = "exec: \"/usr/local/bin/kubelogin\": executable file not found in $PATH";
        assert_eq!(missing_from_error(path).as_deref(), Some("kubelogin"));
        assert_eq!(
            missing_from_error("error: You must be logged in to the server (Unauthorized)"),
            None
        );
    }
}
