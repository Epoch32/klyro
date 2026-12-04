use crate::SdnError;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeSpec {
    pub name: String,
    pub gateway: Ipv4Addr,
    pub prefix_len: u8,
    pub vlan_id: Option<u16>,
    pub enable_nat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemCmd {
    pub program: String,
    pub args: Vec<String>,
}

impl SystemCmd {
    pub fn new(program: impl Into<String>, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }
}

/// Plans Linux `ip` + `nft` commands to provision an isolated SDN bridge and optional NAT masquerade.
pub fn plan_bridge_setup(spec: &BridgeSpec) -> Vec<SystemCmd> {
    let mut cmds = vec![
        SystemCmd::new("ip", ["link", "add", "name", &spec.name, "type", "bridge"]),
        SystemCmd::new(
            "ip",
            [
                "addr",
                "replace",
                &format!("{}/{}", spec.gateway, spec.prefix_len),
                "dev",
                &spec.name,
            ],
        ),
        SystemCmd::new("ip", ["link", "set", &spec.name, "up"]),
    ];

    if let Some(vlan) = spec.vlan_id {
        cmds.push(SystemCmd::new(
            "ip",
            ["link", "set", &spec.name, "type", "bridge", "vlan_filtering", "1"],
        ));
        cmds.push(SystemCmd::new(
            "bridge",
            ["vlan", "add", "vid", &vlan.to_string(), "dev", &spec.name, "self"],
        ));
    }

    if spec.enable_nat {
        cmds.push(SystemCmd::new(
            "nft",
            ["add", "table", "inet", "nexus_nat"],
        ));
        cmds.push(SystemCmd::new(
            "nft",
            [
                "add",
                "chain",
                "inet",
                "nexus_nat",
                "postrouting",
                "{ type nat hook postrouting priority 100; }",
            ],
        ));
        cmds.push(SystemCmd::new(
            "nft",
            [
                "add",
                "rule",
                "inet",
                "nexus_nat",
                "postrouting",
                "ip",
                "saddr",
                &format!("{}/{}", spec.gateway, spec.prefix_len),
                "masquerade",
            ],
        ));
    }

    cmds
}

pub fn plan_tap_attach(bridge: &str, tap_name: &str) -> Vec<SystemCmd> {
    vec![
        SystemCmd::new("ip", ["tuntap", "add", "dev", tap_name, "mode", "tap"]),
        SystemCmd::new("ip", ["link", "set", tap_name, "master", bridge]),
        SystemCmd::new("ip", ["link", "set", tap_name, "up"]),
    ]
}

/// Executes planned Linux networking commands on bare metal (requires `CAP_NET_ADMIN`).
pub fn execute_cmds(cmds: &[SystemCmd]) -> Result<(), SdnError> {
    for cmd in cmds {
        let status = Command::new(&cmd.program).args(&cmd.args).status()?;
        if !status.success() {
            return Err(SdnError::CommandFailed {
                cmd: format!("{} {}", cmd.program, cmd.args.join(" ")),
                code: status.code().unwrap_or(-1),
            });
        }
    }
    Ok(())
}
