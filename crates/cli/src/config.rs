//! Where l8s finds the cluster and the install: flags, then `L8S_*` variables, then its
//! `config.json`, then the defaults.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use etcetera::BaseStrategy;
use kube::config::{KubeConfigOptions, Kubeconfig};
use kube::{Client, Config};
use serde::{Deserialize, Serialize};

pub const NAMESPACE: &str = "lemonade";
pub const RELEASE: &str = "lemonade";
pub const OPERATORS: &str = "l8s:operators";

/// `config.json` in l8s's directory, which `l8s install` writes.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct File {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kubeconfig: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chart: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chart_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub helm: Option<PathBuf>,
    #[serde(rename = "as", skip_serializing_if = "Option::is_none")]
    pub as_user: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub as_groups: Vec<String>,
}

impl File {
    pub fn read(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::write(path, json + "\n").map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// l8s's own directories: XDG's on Linux and macOS, `%APPDATA%` and `%LOCALAPPDATA%` on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    pub config: PathBuf,
    pub cache: PathBuf,
}

impl Dirs {
    pub fn of_user() -> Result<Self, String> {
        let base = etcetera::choose_base_strategy().map_err(|e| e.to_string())?;
        Ok(Self {
            config: base.config_dir().join("l8s"),
            cache: base.cache_dir().join("l8s"),
        })
    }

    pub fn file(&self) -> PathBuf {
        self.config.join("config.json")
    }
}

/// What the command line gives; each overrides its `L8S_*` variable.
#[derive(Debug, Default, Clone)]
pub struct Flags {
    pub kubeconfig: Option<PathBuf>,
    pub context: Option<String>,
    pub namespace: Option<String>,
    pub release: Option<String>,
    pub chart: Option<String>,
    pub chart_version: Option<String>,
    pub gateway_url: Option<String>,
    pub ca: Option<PathBuf>,
    pub as_user: Option<String>,
    pub as_groups: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub kubeconfig: Option<PathBuf>,
    pub context: Option<String>,
    pub namespace: String,
    pub release: String,
    pub chart: Option<String>,
    pub chart_version: Option<String>,
    pub gateway_url: Option<String>,
    pub ca: Option<PathBuf>,
    pub key: Option<String>,
    pub helm: PathBuf,
    pub as_user: Option<String>,
    pub as_groups: Vec<String>,
    pub file: File,
    pub dirs: Dirs,
}

impl Settings {
    /// Each setting from `flags`, else from `env` (empty counts as unset), else from `file`.
    pub fn resolve(
        flags: Flags,
        env: impl Fn(&str) -> Option<String>,
        file: File,
        dirs: Dirs,
    ) -> Self {
        let var = |name: &str| env(name).filter(|v| !v.is_empty());
        let as_groups = if !flags.as_groups.is_empty() {
            flags.as_groups
        } else if let Some(groups) = var("L8S_AS_GROUPS") {
            groups.split(',').map(str::to_owned).collect()
        } else {
            file.as_groups.clone()
        };
        Self {
            kubeconfig: flags
                .kubeconfig
                .or_else(|| var("L8S_KUBECONFIG").map(PathBuf::from))
                .or_else(|| file.kubeconfig.clone()),
            context: flags
                .context
                .or_else(|| var("L8S_CONTEXT"))
                .or_else(|| file.context.clone()),
            namespace: flags
                .namespace
                .or_else(|| var("L8S_NAMESPACE"))
                .or_else(|| file.namespace.clone())
                .unwrap_or_else(|| NAMESPACE.to_owned()),
            release: flags
                .release
                .or_else(|| var("L8S_RELEASE"))
                .or_else(|| file.release.clone())
                .unwrap_or_else(|| RELEASE.to_owned()),
            chart: flags
                .chart
                .or_else(|| var("L8S_CHART"))
                .or_else(|| file.chart.clone()),
            chart_version: flags
                .chart_version
                .or_else(|| var("L8S_CHART_VERSION"))
                .or_else(|| file.chart_version.clone()),
            gateway_url: flags
                .gateway_url
                .or_else(|| var("L8S_GATEWAY_URL"))
                .or_else(|| file.gateway_url.clone()),
            ca: flags
                .ca
                .or_else(|| var("L8S_CA").map(PathBuf::from))
                .or_else(|| file.ca.clone()),
            key: var("L8S_KEY"),
            helm: var("L8S_HELM")
                .map(PathBuf::from)
                .or_else(|| file.helm.clone())
                .unwrap_or_else(|| PathBuf::from("helm")),
            as_user: flags
                .as_user
                .or_else(|| var("L8S_AS"))
                .or_else(|| file.as_user.clone()),
            as_groups,
            file,
            dirs,
        }
    }

    /// The process's own: its flags, its environment, and the user's `config.json`.
    pub fn of_process(flags: Flags) -> Result<Self, String> {
        let dirs = Dirs::of_user()?;
        let file = File::read(&dirs.file())?;
        Ok(Self::resolve(
            flags,
            |name| std::env::var(name).ok(),
            file,
            dirs,
        ))
    }

    /// A client of the cluster; `impersonate` acts as `as_user` in `as_groups`, as kubectl's
    /// `--as` and `--as-group` do.
    pub async fn client(&self, impersonate: bool) -> Result<Client, String> {
        let options = KubeConfigOptions {
            context: self.context.clone(),
            ..KubeConfigOptions::default()
        };
        let mut config = match &self.kubeconfig {
            Some(path) => {
                let kubeconfig =
                    Kubeconfig::read_from(path).map_err(|e| format!("{}: {e}", path.display()))?;
                Config::from_custom_kubeconfig(kubeconfig, &options)
                    .await
                    .map_err(|e| format!("{}: {e}", path.display()))?
            }
            None if self.context.is_some() => Config::from_kubeconfig(&options)
                .await
                .map_err(|e| e.to_string())?,
            None => Config::infer().await.map_err(|e| e.to_string())?,
        };
        if impersonate {
            if self.as_user.is_none() && !self.as_groups.is_empty() {
                return Err(format!(
                    "--as-group needs --as, the user to act as in {}",
                    self.as_groups.join(", ")
                ));
            }
            config.auth_info.impersonate.clone_from(&self.as_user);
            config.auth_info.impersonate_groups =
                (!self.as_groups.is_empty()).then(|| self.as_groups.clone());
        }
        Client::try_from(config).map_err(|e| e.to_string())
    }

    /// Helm's flags for the same cluster and namespace.
    pub fn helm_flags(&self) -> Vec<String> {
        let mut flags = vec!["--namespace".to_owned(), self.namespace.clone()];
        if let Some(path) = &self.kubeconfig {
            flags.extend(["--kubeconfig".to_owned(), path.display().to_string()]);
        }
        if let Some(context) = &self.context {
            flags.extend(["--kube-context".to_owned(), context.clone()]);
        }
        flags
    }
}
