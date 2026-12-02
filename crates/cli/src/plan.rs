//! A plan: the steps a command takes, printed in full by `--dry-run`, with the ones that need
//! root first.

use std::fmt::{self, Write as _};
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{Namespace, Node};
use kube::api::{ListParams, ObjectMeta, Patch, PatchParams};
use kube::runtime::wait::{await_condition, conditions};
use kube::{Api, Client};

use crate::config::{File, Settings};

pub const FIELD_MANAGER: &str = "l8s";
const NODE_TIMEOUT: Duration = Duration::from_mins(5);
const ROLLOUT_TIMEOUT: Duration = Duration::from_mins(15);

/// A command, run as you or, with `root`, through sudo. Root reads `stdin` from l8s and writes
/// `stdout` to l8s, so it never opens a file in your directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub root: bool,
    pub argv: Vec<String>,
    pub stdin: Option<PathBuf>,
    /// Created only you may read.
    pub stdout: Option<PathBuf>,
}

impl Run {
    pub fn new(argv: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            root: false,
            argv: argv.into_iter().map(Into::into).collect(),
            stdin: None,
            stdout: None,
        }
    }

    pub fn root(argv: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            root: true,
            ..Self::new(argv)
        }
    }

    fn run(&self) -> Result<(), String> {
        let (program, args) = match (self.root, self.argv.split_first()) {
            (true, _) => ("sudo", self.argv.as_slice()),
            (false, Some((program, args))) => (program.as_str(), args),
            (false, None) => return Ok(()),
        };
        let mut command = Command::new(program);
        command.args(args);
        if let Some(path) = &self.stdin {
            let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            command.stdin(Stdio::from(file));
        }
        if let Some(path) = &self.stdout {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let file = options
                .open(path)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            command.stdout(Stdio::from(file));
        }
        let status = command.status().map_err(|e| match e.kind() {
            ErrorKind::NotFound => format!("{program} isn't installed, or isn't on PATH"),
            _ => format!("{program}: {e}"),
        })?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{self} failed: {status}"))
        }
    }
}

impl fmt::Display for Run {
    /// The command as an equivalent shell line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut line = self
            .argv
            .iter()
            .map(|a| quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        if self.root {
            line = format!("sudo {line}");
        }
        if let Some(path) = &self.stdin {
            write!(line, " < {}", quote(&path.display().to_string()))?;
        }
        match &self.stdout {
            Some(path) => write!(
                f,
                "(umask 077; {line} > {})",
                quote(&path.display().to_string())
            ),
            None => f.write_str(&line),
        }
    }
}

/// `text` as one shell word.
pub fn quote(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:,+@%{}\\".contains(&b));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// A step through the Kubernetes API, as you.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kube {
    WaitNode,
    /// Creates or updates the namespace, enforcing the restricted Pod Security Standard.
    Namespace(String),
    Rollout {
        namespace: String,
        deployment: String,
    },
}

impl fmt::Display for Kube {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Kube::WaitNode => write!(
                f,
                "wait for a Node to be Ready, for at most {}",
                minutes(NODE_TIMEOUT)
            ),
            Kube::Namespace(name) => write!(
                f,
                "apply Namespace {name}, labeled pod-security.kubernetes.io/enforce=restricted"
            ),
            Kube::Rollout {
                namespace,
                deployment,
            } => write!(
                f,
                "wait for Deployment {namespace}/{deployment} to roll out, for at most {}",
                minutes(ROLLOUT_TIMEOUT)
            ),
        }
    }
}

fn minutes(duration: Duration) -> String {
    format!("{} min", duration.as_secs() / 60)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Run(Run),
    Helm(Run),
    Check { path: PathBuf, sha256: &'static str },
    Write { path: PathBuf, file: Box<File> },
    Kube(Kube),
}

impl Step {
    fn tag(&self) -> &'static str {
        match self {
            Step::Run(run) if run.root => "sudo",
            Step::Run(_) => "you",
            Step::Helm(_) => "helm",
            Step::Check { .. } => "check",
            Step::Write { .. } => "write",
            Step::Kube(_) => "kube",
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Run(run) | Step::Helm(run) => write!(f, "{run}"),
            Step::Check { path, sha256 } => write!(f, "sha256 {} == {sha256}", path.display()),
            Step::Write { path, file } => write!(
                f,
                "{}: {}",
                path.display(),
                serde_json::to_string(file).map_err(|_| fmt::Error)?
            ),
            Step::Kube(kube) => write!(f, "{kube}"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan(pub Vec<Step>);

impl fmt::Display for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Steps that need root (each runs through sudo):")?;
        let mut root = self
            .0
            .iter()
            .filter(|s| matches!(s, Step::Run(run) if run.root))
            .peekable();
        if root.peek().is_none() {
            writeln!(f, "  none")?;
        }
        for step in root {
            writeln!(f, "  {step}")?;
        }
        writeln!(f, "\nPlan:")?;
        for step in &self.0 {
            writeln!(f, "  {:<8}{step}", format!("[{}]", step.tag()))?;
        }
        Ok(())
    }
}

impl Plan {
    /// Runs each step in turn, saying which on standard error, and stops at the first that fails.
    pub async fn run(&self, settings: &Settings) -> Result<(), String> {
        let mut client: Option<Client> = None;
        for step in &self.0 {
            eprintln!("l8s: [{}] {step}", step.tag());
            match step {
                Step::Run(run) | Step::Helm(run) => run.run()?,
                Step::Check { path, sha256 } => {
                    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
                    let got = hex::encode(digest(&SHA256, &bytes));
                    if got != *sha256 {
                        return Err(format!(
                            "{} has SHA-256 {got}, not the pinned {sha256}",
                            path.display()
                        ));
                    }
                }
                Step::Write { path, file } => file.write(path)?,
                Step::Kube(kube) => {
                    if client.is_none() {
                        client = Some(settings.client(false).await?);
                    }
                    kube.run(client.clone().ok_or("no client")?).await?;
                }
            }
        }
        Ok(())
    }
}

impl Kube {
    async fn run(&self, client: Client) -> Result<(), String> {
        match self {
            Kube::WaitNode => {
                let nodes: Api<Node> = Api::all(client);
                let ready = async {
                    loop {
                        if let Ok(listed) = nodes.list(&ListParams::default()).await
                            && listed.items.iter().any(is_ready)
                        {
                            return;
                        }
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                };
                tokio::time::timeout(NODE_TIMEOUT, ready)
                    .await
                    .map_err(|_| format!("no Node was Ready after {}", minutes(NODE_TIMEOUT)))
            }
            Kube::Namespace(name) => {
                let namespace = Namespace {
                    metadata: ObjectMeta {
                        name: Some(name.clone()),
                        labels: Some(
                            [(
                                "pod-security.kubernetes.io/enforce".to_owned(),
                                "restricted".to_owned(),
                            )]
                            .into(),
                        ),
                        ..ObjectMeta::default()
                    },
                    ..Namespace::default()
                };
                Api::<Namespace>::all(client)
                    .patch(
                        name,
                        &PatchParams::apply(FIELD_MANAGER),
                        &Patch::Apply(&namespace),
                    )
                    .await
                    .map(drop)
                    .map_err(|e| format!("applying Namespace {name}: {e}"))
            }
            Kube::Rollout {
                namespace,
                deployment,
            } => {
                let api: Api<Deployment> = Api::namespaced(client, namespace);
                let done = await_condition(api, deployment, conditions::is_deployment_completed());
                match tokio::time::timeout(ROLLOUT_TIMEOUT, done).await {
                    Ok(Ok(_)) => Ok(()),
                    Ok(Err(e)) => Err(format!("watching Deployment {deployment}: {e}")),
                    Err(_) => Err(format!(
                        "Deployment {deployment} didn't roll out in {}; l8s status says why",
                        minutes(ROLLOUT_TIMEOUT)
                    )),
                }
            }
        }
    }
}

pub fn is_ready(node: &Node) -> bool {
    node.status
        .as_ref()
        .and_then(|s| s.conditions.as_ref())
        .is_some_and(|c| c.iter().any(|c| c.type_ == "Ready" && c.status == "True"))
}

/// Compares `plan` with `tests/golden/<name>.txt`, with `/` as the separator on every OS; with
/// `L8S_BLESS` set, writes it instead.
#[cfg(test)]
pub fn golden(name: &str, plan: &Plan) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.txt"));
    let text = plan.to_string().replace('\\', "/");
    if std::env::var_os("L8S_BLESS").is_some() {
        fs::write(&path, &text).unwrap();
    }
    let want = fs::read_to_string(&path).unwrap().replace('\r', "");
    assert_eq!(text, want, "{name}: run with L8S_BLESS=1 to write it again");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_quoted_only_when_the_shell_would_split_or_expand_it() {
        assert_eq!(quote("--set"), "--set");
        assert_eq!(quote("models={a,b}"), "models={a,b}");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("$HOME"), "'$HOME'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn root_steps_come_first_then_every_step_in_order() {
        let mut copy = Run::root(["cat", "/etc/rancher/k3s/k3s.yaml"]);
        copy.stdout = Some(PathBuf::from("/home/user/.config/l8s/kubeconfig"));
        let plan = Plan(vec![
            Step::Run(Run::new(["curl", "-o", "x"])),
            Step::Run(copy),
            Step::Kube(Kube::WaitNode),
        ]);
        assert_eq!(
            plan.to_string(),
            "Steps that need root (each runs through sudo):\n  (umask 077; sudo cat /etc/rancher/k3s/k3s.yaml > /home/user/.config/l8s/kubeconfig)\n\nPlan:\n  [you]   curl -o x\n  [sudo]  (umask 077; sudo cat /etc/rancher/k3s/k3s.yaml > /home/user/.config/l8s/kubeconfig)\n  [kube]  wait for a Node to be Ready, for at most 5 min\n"
        );
        assert!(Plan::default().to_string().contains("  none\n"));
    }
}
