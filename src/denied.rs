//! Why was this refused? A 403 from a cloud can come from very different places: the user's own role,
//! a rule of the whole organization (an AWS service control policy, an Azure Policy or deny
//! assignment, a Google Cloud organization policy or VPC Service Controls perimeter), a permissions
//! boundary, or the cluster's own RBAC. Each needs someone else to fix it, so Lookout reads the
//! error the tool printed and names the layer, and says plainly when the message does not tell.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cloud {
    Aws,
    Azure,
    Google,
    Kubernetes,
    Stackit,
    /// A computer over ssh.
    Ssh,
    Unknown,
}

/// Where in the stack the request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Not logged in, or the login expired: no permission was checked yet.
    Login,
    /// ssh: the computer accepted none of the keys it was offered, or none was offered.
    NoKey,
    /// ssh: the agent has the key and would not sign with it: not approved, or locked.
    AgentRefused,
    /// ssh: the computer's own key is not the known one, or was never accepted.
    HostKey,
    /// The user's or role's own permissions (IAM, Azure RBAC, Kubernetes RBAC).
    Identity,
    /// A rule over the whole organization, account or subscription, above the user's role.
    Organization,
    /// A limit on what the role may ever be given (an AWS permissions boundary).
    Boundary,
    /// A limit on this one session (an AWS session policy).
    Session,
    /// The resource's own policy (a bucket policy, a key policy).
    Resource,
    /// The network path: a VPC endpoint policy, or a request from outside a perimeter.
    Network,
    /// The message says it was refused, not by what.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denied {
    pub cloud: Cloud,
    pub layer: Layer,
    /// What refused it, in words: "a service control policy", "Kubernetes RBAC".
    pub by: String,
    /// True when a rule says no; false when nothing says yes; None when the message does not say.
    pub explicit: Option<bool>,
    pub who: Option<String>,
    pub action: Option<String>,
    pub resource: Option<String>,
    /// The policy's id or ARN, when the message names it.
    pub policy: Option<String>,
}

impl Denied {
    pub fn title(&self) -> String {
        match self.layer {
            Layer::Login => format!("Not logged in ({})", cloud_name(self.cloud)),
            Layer::NoKey => "No ssh key this computer accepts".into(),
            Layer::AgentRefused => "Your ssh agent did not sign".into(),
            Layer::HostKey => "This computer's host key is not trusted".into(),
            Layer::Unknown => format!("Refused by {}, without saying why", cloud_name(self.cloud)),
            _ => format!("Refused by {}", self.by),
        }
    }

    /// Asking again by itself would only show the user the agent's approval window over and over.
    pub fn needs_the_user(&self) -> bool {
        matches!(
            self.layer,
            Layer::NoKey | Layer::AgentRefused | Layer::HostKey
        )
    }

    /// What it means for the user, and who can change it.
    pub fn meaning(&self) -> &'static str {
        match self.layer {
            Layer::Login => {
                "The tool has no valid login for this target. Log in again in a terminal (aws sso login, az login, gcloud auth login, stackit auth login), then look again."
            }
            Layer::NoKey => {
                "The computer took none of the keys ssh offered. With a password manager as agent: is it unlocked, and does ~/.ssh/config name it (IdentityAgent)? An app does not see an SSH_AUTH_SOCK set in a shell profile. Try ssh to this host in a terminal, then Refresh; Lookout does not ask again by itself."
            }
            Layer::AgentRefused => {
                "The agent has the key but did not use it: the request was not approved, or the agent or password manager is locked. Unlock it, then Refresh and approve; Lookout does not ask again by itself."
            }
            Layer::HostKey => {
                "ssh does not know this computer's key, or it changed. Check that it is the right computer, then log in once with ssh in a terminal to accept it. A changed key you did not expect can mean someone is in between."
            }
            Layer::Identity => {
                "Your own role or user lacks this permission. Whoever manages access for this account, project or cluster can grant it."
            }
            Layer::Organization => {
                "A rule over the whole organization refuses it, whatever your own role allows. Only the organization's cloud admins can change or exempt it."
            }
            Layer::Boundary => {
                "A permissions boundary caps what your role can ever do. The account's IAM admins set it."
            }
            Layer::Session => {
                "The policy of this login session limits it. Log in with a role or session that allows it."
            }
            Layer::Resource => {
                "The resource's own policy refuses you. Its owner can change that policy."
            }
            Layer::Network => {
                "The way the request came in is refused: a VPC endpoint policy or a service perimeter. The network or security admins set it."
            }
            Layer::Unknown => {
                "The message does not say which rule refused it. Ask the cloud's admins, or look it up in its audit log."
            }
        }
    }
}

pub fn cloud_name(c: Cloud) -> &'static str {
    match c {
        Cloud::Aws => "AWS",
        Cloud::Azure => "Azure",
        Cloud::Google => "Google Cloud",
        Cloud::Kubernetes => "the cluster",
        Cloud::Stackit => "STACKIT",
        Cloud::Ssh => "ssh",
        Cloud::Unknown => "the target",
    }
}

fn new(cloud: Cloud, layer: Layer, by: &str) -> Denied {
    Denied {
        cloud,
        layer,
        by: by.to_string(),
        explicit: None,
        who: None,
        action: None,
        resource: None,
        policy: None,
    }
}

/// The text between `start` and the first of `ends` (or the end of the line).
fn between(text: &str, start: &str, ends: &[&str]) -> Option<String> {
    let at = text.find(start)? + start.len();
    // A value can follow its label with or without a space ("id: x", "id:x").
    let rest = text[at..].trim_start_matches(' ');
    let stop = ends
        .iter()
        .filter_map(|e| rest.find(e))
        .chain(rest.find('\n'))
        .min()
        .unwrap_or(rest.len());
    let v = rest[..stop].trim().trim_matches(['\'', '"', '.']).trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// Reads an error a tool printed. None when it is not a refusal at all (a typo, a timeout).
pub fn explain(err: &str) -> Option<Denied> {
    ssh(err)
        .or_else(|| aws(err))
        .or_else(|| azure(err))
        .or_else(|| google(err))
        .or_else(|| kubernetes(err))
        .or_else(|| stackit(err))
        .or_else(|| generic(err))
}

const AWS_TYPES: [(&str, Layer); 7] = [
    ("service control policy", Layer::Organization),
    ("resource control policy", Layer::Organization),
    ("identity-based policy", Layer::Identity),
    ("resource-based policy", Layer::Resource),
    ("permissions boundary", Layer::Boundary),
    ("session policy", Layer::Session),
    ("VPC endpoint policy", Layer::Network),
];

fn aws(err: &str) -> Option<Denied> {
    if err.contains("ExpiredToken")
        || err.contains("Token has expired")
        || err.contains("The SSO session associated with this profile has expired")
        || err.contains("Unable to locate credentials")
    {
        return Some(new(Cloud::Aws, Layer::Login, "AWS"));
    }
    let is_aws = err.contains("is not authorized to perform:")
        || err.contains("AccessDenied")
        || err.contains("UnauthorizedOperation");
    if !is_aws {
        return None;
    }
    let mut d = new(Cloud::Aws, Layer::Unknown, "AWS");
    d.who = between(err, "User: ", &[" is not authorized"]);
    d.action = between(
        err,
        "is not authorized to perform: ",
        &[" on resource", " with an", " because"],
    );
    d.resource = between(err, " on resource: ", &[" with an", " because"]);
    for (kind, layer) in AWS_TYPES {
        // AWS has said "an identity-based policy" and "a service control policy": match on the type.
        let explicit = err.contains("with an explicit deny in") && err.contains(kind);
        let implicit = err.contains(&format!("because no {kind} allows"));
        if explicit || implicit {
            d.layer = layer;
            d.by = format!("an AWS {kind}");
            d.explicit = Some(explicit);
            d.policy =
                between(err, &format!("{kind}: "), &[" ", ","]).filter(|p| p.starts_with("arn:"));
            break;
        }
    }
    Some(d)
}

fn azure(err: &str) -> Option<Denied> {
    let mut d = if err.contains("DenyAssignmentAuthorizationFailed")
        || err.contains("deny assignment")
    {
        let mut d = new(
            Cloud::Azure,
            Layer::Organization,
            "an Azure deny assignment",
        );
        d.explicit = Some(true);
        d
    } else if err.contains("RequestDisallowedByPolicy") || err.contains("was disallowed by policy")
    {
        let mut d = new(Cloud::Azure, Layer::Organization, "an Azure Policy");
        d.explicit = Some(true);
        d.policy = between(err, "policyAssignments/", &["\"", "'", ",", " "])
            .map(|p| format!("policyAssignments/{p}"));
        d
    } else if err.contains("AuthorizationFailed")
        || err.contains("does not have authorization to perform action")
    {
        let mut d = new(
            Cloud::Azure,
            Layer::Identity,
            "Azure RBAC (your role assignments)",
        );
        d.explicit = Some(false);
        d
    } else if err.contains("Please run 'az login'")
        || err.contains("AADSTS700082")
        || err.contains("az login")
    {
        return Some(new(Cloud::Azure, Layer::Login, "Azure"));
    } else {
        return None;
    };
    d.who = between(err, "The client '", &["'"]);
    d.action = between(err, "perform action '", &["'"]);
    d.resource = between(err, "over scope '", &["'"]);
    Some(d)
}

fn google(err: &str) -> Option<Denied> {
    if err.contains("Request is prohibited by organization's policy")
        || err.contains("violates VPC Service Controls")
    {
        let mut d = new(
            Cloud::Google,
            Layer::Network,
            "a VPC Service Controls perimeter",
        );
        d.explicit = Some(true);
        d.policy = between(
            err,
            "vpcServiceControlsUniqueIdentifier:",
            &[" ", "\"", ","],
        )
        .map(|id| format!("audit log id {id}"));
        return Some(d);
    }
    if err.contains("constraints/") && (err.contains("violat") || err.contains("Constraint")) {
        let mut d = new(
            Cloud::Google,
            Layer::Organization,
            "a Google Cloud organization policy",
        );
        d.explicit = Some(true);
        d.policy = between(err, "constraints/", &[" ", "'", "\"", ","])
            .map(|c| format!("constraints/{c}"));
        return Some(d);
    }
    if err.contains("gcloud auth login") || err.contains("Reauthentication") {
        return Some(new(Cloud::Google, Layer::Login, "Google Cloud"));
    }
    let gke = between(err, "Required \"", &["\""]);
    if err.contains("PERMISSION_DENIED") || err.contains("denied on resource") || gke.is_some() {
        let mut d = new(
            Cloud::Google,
            Layer::Identity,
            "Google Cloud IAM (your roles)",
        );
        d.explicit = Some(false);
        d.action = between(err, "Permission '", &["'"]).or(gke);
        d.who = between(err, "authenticated as ", &[" "]);
        return Some(d);
    }
    None
}

fn kubernetes(err: &str) -> Option<Denied> {
    if err.contains("You must be logged in to the server") || err.contains("(Unauthorized)") {
        return Some(new(Cloud::Kubernetes, Layer::Login, "the cluster"));
    }
    if !err.contains("(Forbidden)") && !err.contains("is forbidden: User") {
        return None;
    }
    let mut d = new(Cloud::Kubernetes, Layer::Identity, "Kubernetes RBAC");
    d.explicit = Some(false);
    d.who = between(err, "User \"", &["\""]);
    let verb = between(err, "cannot ", &[" resource"]);
    let what = between(err, "resource \"", &["\""]);
    d.action = match (verb, what) {
        (Some(v), Some(w)) => Some(format!("{v} {w}")),
        (v, w) => v.or(w),
    };
    d.resource = between(err, " in the namespace \"", &["\""])
        .map(|n| format!("namespace {n}"))
        .or_else(|| {
            err.contains("at the cluster scope")
                .then(|| "the whole cluster".into())
        });
    if err.contains("User does not have access to the resource in Azure") {
        d.cloud = Cloud::Azure;
        d.by = "Azure RBAC for Kubernetes (AKS)".into();
    } else if err.contains("Required \"") {
        d.cloud = Cloud::Google;
        d.by = "Google Cloud IAM and Kubernetes RBAC (GKE)".into();
    } else if d.who.as_deref().is_some_and(|w| w.starts_with("arn:aws:")) {
        d.cloud = Cloud::Aws;
        d.by = "Kubernetes RBAC (EKS: the access entry for your IAM role)".into();
    }
    Some(d)
}

fn stackit(err: &str) -> Option<Denied> {
    let lower = err.to_lowercase();
    if !lower.contains("stackit") {
        return None;
    }
    if lower.contains("not authenticated") || lower.contains("stackit auth login") {
        return Some(new(Cloud::Stackit, Layer::Login, "STACKIT"));
    }
    if lower.contains("403") || lower.contains("forbidden") || lower.contains("permission") {
        return Some(new(Cloud::Stackit, Layer::Unknown, "STACKIT"));
    }
    None
}

/// ssh's own words, before anything ran on the computer.
fn ssh(err: &str) -> Option<Denied> {
    let layer = if err.contains("Host key verification failed") {
        Layer::HostKey
    } else if !err.contains("Permission denied (") {
        // The remote side's "Permission denied" names no login methods.
        return None;
    } else if err.contains("agent refused operation") {
        Layer::AgentRefused
    } else {
        Layer::NoKey
    };
    Some(new(Cloud::Ssh, layer, "ssh"))
}

fn generic(err: &str) -> Option<Denied> {
    let lower = err.to_lowercase();
    (lower.contains("403") || lower.contains("forbidden") || lower.contains("permission denied"))
        .then(|| new(Cloud::Unknown, Layer::Unknown, "the target"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aws_names_the_policy_type_that_refused() {
        let scp = "An error occurred (AccessDeniedException) when calling the ListTasks operation: User: arn:aws:sts::111122223333:assumed-role/Dev/me is not authorized to perform: ecs:ListTasks on resource: arn:aws:ecs:eu-west-1:111122223333:container-instance/prod/* with an explicit deny in a service control policy: arn:aws:organizations::444455556666:policy/o-example/service_control_policy/p-example";
        let d = explain(scp).unwrap();
        assert_eq!(
            (d.cloud, d.layer, d.explicit),
            (Cloud::Aws, Layer::Organization, Some(true))
        );
        assert_eq!(d.by, "an AWS service control policy");
        assert_eq!(
            d.who.as_deref(),
            Some("arn:aws:sts::111122223333:assumed-role/Dev/me")
        );
        assert_eq!(d.action.as_deref(), Some("ecs:ListTasks"));
        assert_eq!(
            d.resource.as_deref(),
            Some("arn:aws:ecs:eu-west-1:111122223333:container-instance/prod/*")
        );
        assert_eq!(
            d.policy.as_deref(),
            Some(
                "arn:aws:organizations::444455556666:policy/o-example/service_control_policy/p-example"
            )
        );
        assert_eq!(d.title(), "Refused by an AWS service control policy");
        assert!(d.meaning().contains("organization"));

        let iam = "User: arn:aws:iam::111122223333:user/me is not authorized to perform: eks:ListClusters because no identity-based policy allows the eks:ListClusters action";
        let d = explain(iam).unwrap();
        assert_eq!((d.layer, d.explicit), (Layer::Identity, Some(false)));
        assert_eq!(d.action.as_deref(), Some("eks:ListClusters"));

        let boundary = "User: x is not authorized to perform: ecs:DescribeTasks with an explicit deny in a permissions boundary";
        assert_eq!(explain(boundary).unwrap().layer, Layer::Boundary);
        let rcp = "User: x is not authorized to perform: s3:GetObject because no resource control policy allows the s3:GetObject action";
        assert_eq!(explain(rcp).unwrap().layer, Layer::Organization);
        let old = "An error occurred (AccessDenied) when calling the ListBuckets operation: Access Denied";
        let d = explain(old).unwrap();
        assert_eq!((d.cloud, d.layer), (Cloud::Aws, Layer::Unknown));
        assert_eq!(
            explain("Error when retrieving token from sso: Token has expired and refresh failed")
                .unwrap()
                .layer,
            Layer::Login
        );
    }

    #[test]
    fn azure_tells_rbac_from_policy_and_deny_assignments() {
        let rbac = "(AuthorizationFailed) The client 'me@example.com' with object id '00000000-0000-0000-0000-000000000001' does not have authorization to perform action 'Microsoft.ContainerService/managedClusters/read' over scope '/subscriptions/00000000-0000-0000-0000-000000000002/resourceGroups/prod' or the scope is invalid.";
        let d = explain(rbac).unwrap();
        assert_eq!((d.cloud, d.layer), (Cloud::Azure, Layer::Identity));
        assert_eq!(d.who.as_deref(), Some("me@example.com"));
        assert_eq!(
            d.action.as_deref(),
            Some("Microsoft.ContainerService/managedClusters/read")
        );
        assert_eq!(
            d.resource.as_deref(),
            Some("/subscriptions/00000000-0000-0000-0000-000000000002/resourceGroups/prod")
        );
        let policy = r#"{"error":{"code":"RequestDisallowedByPolicy","message":"Resource 'x' was disallowed by policy.","id":"/subscriptions/0/providers/Microsoft.Authorization/policyAssignments/deny-public-ip"}}"#;
        let d = explain(policy).unwrap();
        assert_eq!(
            (d.layer, d.by.as_str()),
            (Layer::Organization, "an Azure Policy")
        );
        assert_eq!(
            d.policy.as_deref(),
            Some("policyAssignments/deny-public-ip")
        );
        let deny = r#"{"error":{"code":"DenyAssignmentAuthorizationFailed","message":"The client 'me@example.com' ..."}}"#;
        assert_eq!(explain(deny).unwrap().by, "an Azure deny assignment");
    }

    #[test]
    fn google_tells_iam_from_perimeters_and_org_policy() {
        let vpcsc = "ERROR: (gcloud.container.clusters.list) PERMISSION_DENIED: Request is prohibited by organization's policy. vpcServiceControlsUniqueIdentifier: abc123XYZ";
        let d = explain(vpcsc).unwrap();
        assert_eq!((d.cloud, d.layer), (Cloud::Google, Layer::Network));
        assert_eq!(d.policy.as_deref(), Some("audit log id abc123XYZ"));
        let iam = "ERROR: (gcloud.storage.buckets.list) HTTPError 403: me@example.com does not have storage.buckets.list access to the Google Cloud project. Permission 'storage.buckets.list' denied on resource (or it may not exist). This command is authenticated as me@example.com which is the active account";
        let d = explain(iam).unwrap();
        assert_eq!(d.layer, Layer::Identity);
        assert_eq!(d.action.as_deref(), Some("storage.buckets.list"));
        assert_eq!(d.who.as_deref(), Some("me@example.com"));
        let org = "FAILED_PRECONDITION: Constraint constraints/compute.vmExternalIpAccess violated for project example";
        let d = explain(org).unwrap();
        assert_eq!(d.layer, Layer::Organization);
        assert_eq!(
            d.policy.as_deref(),
            Some("constraints/compute.vmExternalIpAccess")
        );
    }

    #[test]
    fn kubernetes_rbac_and_which_cloud_it_runs_in() {
        let eks = r#"Error from server (Forbidden): pods is forbidden: User "arn:aws:sts::111122223333:assumed-role/Dev/me" cannot list resource "pods" in API group "" at the cluster scope"#;
        let d = explain(eks).unwrap();
        assert_eq!((d.cloud, d.layer), (Cloud::Aws, Layer::Identity));
        assert_eq!(d.action.as_deref(), Some("list pods"));
        assert_eq!(d.resource.as_deref(), Some("the whole cluster"));
        assert!(d.by.contains("EKS"));
        let ns = r#"Error from server (Forbidden): deployments.apps is forbidden: User "dev@example.com" cannot list resource "deployments" in API group "apps" in the namespace "payments""#;
        let d = explain(ns).unwrap();
        assert_eq!(
            (d.cloud, d.by.as_str()),
            (Cloud::Kubernetes, "Kubernetes RBAC")
        );
        assert_eq!(d.resource.as_deref(), Some("namespace payments"));
        let aks = r#"Error from server (Forbidden): pods is forbidden: User "me@example.com" cannot list resource "pods" in API group "" at the cluster scope: User does not have access to the resource in Azure. Update role assignment to allow access."#;
        assert_eq!(explain(aks).unwrap().cloud, Cloud::Azure);
        let gke = r#"Error from server (Forbidden): pods is forbidden: User "me@example.com" cannot list resource "pods" in API group "" at the cluster scope: Required "container.pods.list" permission(s) for "projects/example"."#;
        assert_eq!(explain(gke).unwrap().cloud, Cloud::Google);
        assert_eq!(
            explain("error: You must be logged in to the server (Unauthorized)")
                .unwrap()
                .layer,
            Layer::Login
        );
    }

    /// As OpenSSH 9.6 printed them, against a server of its own on 25 December 2026.
    #[test]
    fn ssh_tells_a_missing_key_from_an_agent_that_refused() {
        let layer = |e: &str| explain(e).map(|d| d.layer);
        assert_eq!(
            layer("root@192.0.2.7: Permission denied (publickey)."),
            Some(Layer::NoKey)
        );
        let refused = "sign_and_send_pubkey: signing failed for ED25519 \"laptop key\" from agent: agent refused operation\nroot@192.0.2.7: Permission denied (publickey).";
        assert_eq!(layer(refused), Some(Layer::AgentRefused));
        assert_eq!(layer("Host key verification failed."), Some(Layer::HostKey));
        // Something on the computer refused: ssh itself was fine.
        let remote = explain("sh: 1: /opt/tool: Permission denied").unwrap();
        assert_eq!(remote.layer, Layer::Unknown);
        assert!(!remote.needs_the_user());
        assert!(explain(refused).unwrap().needs_the_user());
    }

    #[test]
    fn stackit_and_the_rest_say_when_they_cannot_tell() {
        let d = explain("Error: STACKIT API returned 403 Forbidden").unwrap();
        assert_eq!((d.cloud, d.layer), (Cloud::Stackit, Layer::Unknown));
        assert!(d.title().contains("without saying why"));
        assert_eq!(explain("HTTP 403").unwrap().layer, Layer::Unknown);
        assert_eq!(explain("ssh: Could not resolve hostname devbox"), None);
        assert_eq!(explain("redline-cli: command not found"), None);
    }
}
