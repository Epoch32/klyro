use crate::ContainerError;
use klyro_core::manifest::{
    MountMode, MountSpec, OciWorkload, OffloadHooks, Resources, RestartPolicy, Workload,
    WorkloadsManifest,
};
use klyro_core::types::{ByteSize, Identifier, MountMap, MountPath, NamedMap, NetworkRef, SchemaVersion};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, Default)]
struct ComposeFile {
    #[serde(default)]
    services: BTreeMap<String, ComposeService>,
}

#[derive(Debug, Deserialize, Default)]
struct ComposeService {
    image: Option<String>,
    restart: Option<String>,
    command: Option<ComposeCommand>,
    environment: Option<ComposeEnv>,
    volumes: Option<Vec<ComposeVolume>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ComposeCommand {
    Shell(String),
    List(Vec<String>),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ComposeEnv {
    List(Vec<String>),
    Map(BTreeMap<String, Option<serde_yaml_ng::Value>>),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ComposeVolume {
    Short(String),
    Long {
        source: Option<String>,
        target: String,
        #[serde(default)]
        read_only: bool,
    },
}

fn yaml_scalar_to_string(v: serde_yaml_ng::Value) -> String {
    match v {
        serde_yaml_ng::Value::Null => String::new(),
        serde_yaml_ng::Value::Bool(b) => b.to_string(),
        serde_yaml_ng::Value::Number(n) => n.to_string(),
        serde_yaml_ng::Value::String(s) => s,
        other => serde_yaml_ng::to_string(&other).unwrap_or_default().trim().to_string(),
    }
}

/// Translates a standard `docker-compose.yml` (`services:` block) into a Klyro `WorkloadsManifest`.
pub fn import_docker_compose_yaml(yaml: &str, default_network: &str) -> Result<WorkloadsManifest, ContainerError> {
    let network = NetworkRef::parse(default_network).map_err(ContainerError::ComposeImport)?;
    let parsed: ComposeFile = serde_yaml_ng::from_str(yaml)
        .map_err(|e| ContainerError::ComposeImport(format!("invalid YAML: {e}")))?;

    if parsed.services.is_empty() {
        return Err(ContainerError::ComposeImport(
            "no services found under 'services:'".into(),
        ));
    }

    let mut workloads: NamedMap<Workload> = NamedMap::default();
    for (name, svc) in parsed.services {
        let id = Identifier::parse(name.to_ascii_lowercase().replace('.', "-"))
            .map_err(ContainerError::ComposeImport)?;
        let image = svc
            .image
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ContainerError::ComposeImport(format!("service '{name}' is missing required 'image'"))
            })?;

        let restart = match svc.restart.as_deref().map(str::trim) {
            Some("always") => RestartPolicy::Always,
            Some("on-failure") => RestartPolicy::OnFailure,
            Some("no") => RestartPolicy::No,
            _ => RestartPolicy::UnlessStopped,
        };

        let command = svc.command.map(|c| match c {
            ComposeCommand::Shell(s) => s.split_whitespace().map(String::from).collect(),
            ComposeCommand::List(v) => v,
        });

        let mut env = BTreeMap::new();
        if let Some(compose_env) = svc.environment {
            match compose_env {
                ComposeEnv::List(items) => {
                    for item in items {
                        if let Some((k, v)) = item.split_once('=') {
                            env.insert(k.trim().to_string(), v.trim().to_string());
                        }
                    }
                }
                ComposeEnv::Map(map) => {
                    for (k, v) in map {
                        let val = v.map(yaml_scalar_to_string).unwrap_or_default();
                        env.insert(k, val);
                    }
                }
            }
        }

        let mut mounts = MountMap::default();
        if let Some(volumes) = svc.volumes {
            for vol in volumes {
                match vol {
                    ComposeVolume::Short(spec) => {
                        let parts: Vec<&str> = spec.split(':').collect();
                        if parts.len() >= 2 {
                            let src = if parts[0].starts_with('/') {
                                format!("host://{}", parts[0])
                            } else {
                                format!("zfs://tank/{}", parts[0])
                            };
                            let mode = if parts.get(2) == Some(&"ro") {
                                MountMode::Ro
                            } else {
                                MountMode::Rw
                            };
                            let dest = MountPath::parse(parts[1])
                                .map_err(ContainerError::ComposeImport)?;
                            mounts.insert(dest, MountSpec { source: src, mode });
                        }
                    }
                    ComposeVolume::Long {
                        source,
                        target,
                        read_only,
                    } => {
                        let src_raw = source.unwrap_or_default();
                        let src = if src_raw.starts_with('/') {
                            format!("host://{src_raw}")
                        } else {
                            format!("zfs://tank/{src_raw}")
                        };
                        let mode = if read_only { MountMode::Ro } else { MountMode::Rw };
                        let dest = MountPath::parse(&target)
                            .map_err(ContainerError::ComposeImport)?;
                        mounts.insert(dest, MountSpec { source: src, mode });
                    }
                }
            }
        }

        workloads.insert(
            id,
            Workload::Oci(OciWorkload {
                image,
                command,
                env,
                restart,
                network: network.clone(),
                dns_name: None,
                resources: Resources {
                    vcpus: 2,
                    memory: ByteSize::parse("1GiB").expect("valid default memory"),
                    gpu: None,
                    pci_passthrough: Vec::new(),
                },
                mounts,
                offload_hooks: OffloadHooks::default(),
                start_on_boot: false,
                target_node: None,
            }),
        );
    }

    Ok(WorkloadsManifest {
        schema_version: SchemaVersion::V1,
        workload: workloads,
    })
}
