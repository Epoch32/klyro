use crate::ContainerError;
use klyro_core::manifest::{
    MountMode, MountSpec, OciWorkload, OffloadHooks, Resources, RestartPolicy, Workload,
    WorkloadsManifest,
};
use klyro_core::types::{ByteSize, Identifier, MountMap, MountPath, NamedMap, NetworkRef, SchemaVersion};
use std::collections::BTreeMap;

/// Translates a standard `docker-compose.yml` (`services:` block) into a Klyro `WorkloadsManifest`.
pub fn import_docker_compose_yaml(yaml: &str, default_network: &str) -> Result<WorkloadsManifest, ContainerError> {
    let network = NetworkRef::parse(default_network).map_err(ContainerError::ComposeImport)?;

    let mut workloads: NamedMap<Workload> = NamedMap::default();
    let mut in_services = false;
    let mut current_service: Option<String> = None;
    let mut current_section: Option<String> = None;

    struct DraftService {
        image: Option<String>,
        restart: RestartPolicy,
        env: BTreeMap<String, String>,
        mounts: MountMap<MountSpec>,
        command: Option<Vec<String>>,
    }

    let mut drafts: BTreeMap<String, DraftService> = BTreeMap::new();

    for raw_line in yaml.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();

        if indent == 0 {
            in_services = trimmed == "services:";
            current_service = None;
            current_section = None;
            continue;
        }
        if !in_services {
            continue;
        }

        if indent == 2 && trimmed.ends_with(':') {
            let name = trimmed.trim_end_matches(':').trim().to_string();
            drafts.insert(
                name.clone(),
                DraftService {
                    image: None,
                    restart: RestartPolicy::UnlessStopped,
                    env: BTreeMap::new(),
                    mounts: MountMap::default(),
                    command: None,
                },
            );
            current_service = Some(name);
            current_section = None;
            continue;
        }

        let Some(svc_name) = current_service.as_ref() else {
            continue;
        };
        let Some(draft) = drafts.get_mut(svc_name) else {
            continue;
        };

        if indent == 4 {
            if let Some((key, val)) = trimmed.split_once(':') {
                let key = key.trim();
                let val = val.trim().trim_matches('"').trim_matches('\'');
                if val.is_empty() {
                    current_section = Some(key.to_string());
                } else {
                    current_section = None;
                    match key {
                        "image" => draft.image = Some(val.to_string()),
                        "restart" => {
                            draft.restart = match val {
                                "always" => RestartPolicy::Always,
                                "on-failure" => RestartPolicy::OnFailure,
                                "no" => RestartPolicy::No,
                                _ => RestartPolicy::UnlessStopped,
                            };
                        }
                        "command" => {
                            draft.command = Some(val.split_whitespace().map(String::from).collect());
                        }
                        _ => {}
                    }
                }
            }
        } else if indent >= 6 {
            match current_section.as_deref() {
                Some("environment") => {
                    if let Some(item) = trimmed.strip_prefix("- ") {
                        if let Some((k, v)) = item.trim().split_once('=') {
                            draft.env.insert(
                                k.trim().to_string(),
                                v.trim().trim_matches('"').trim_matches('\'').to_string(),
                            );
                        }
                    } else if let Some((k, v)) = trimmed.split_once(':') {
                        draft.env.insert(
                            k.trim().to_string(),
                            v.trim().trim_matches('"').trim_matches('\'').to_string(),
                        );
                    }
                }
                Some("volumes") => {
                    if let Some(item) = trimmed.strip_prefix("- ") {
                        let parts: Vec<&str> = item
                            .trim()
                            .trim_matches('"')
                            .trim_matches('\'')
                            .split(':')
                            .collect();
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
                            draft.mounts.insert(dest, MountSpec { source: src, mode });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if drafts.is_empty() {
        return Err(ContainerError::ComposeImport(
            "no services found under 'services:'".into(),
        ));
    }

    for (name, draft) in drafts {
        let id = Identifier::parse(name.to_ascii_lowercase().replace('.', "-"))
            .map_err(ContainerError::ComposeImport)?;
        let image = draft.image.ok_or_else(|| {
            ContainerError::ComposeImport(format!("service '{name}' is missing required 'image'"))
        })?;
        workloads.insert(
            id,
            Workload::Oci(OciWorkload {
                image,
                command: draft.command,
                env: draft.env,
                restart: draft.restart,
                network: network.clone(),
                dns_name: None,
                resources: Resources {
                    vcpus: 2,
                    memory: ByteSize::parse("1GiB").expect("valid default memory"),
                    gpu: None,
                    pci_passthrough: Vec::new(),
                },
                mounts: draft.mounts,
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
