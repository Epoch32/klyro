use super::{DnsmasqManager, WorkloadDnsHost};
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

impl DnsmasqManager {
    /// Renders `dnsmasq.conf` for the SDN bridge.
    pub fn render_conf(&self) -> String {
        let s = self.settings();
        let domain = &s.domain;
        let mut out = String::new();
        out.push_str("# Managed by Klyro SDN — do not edit manually\n");
        out.push_str(&format!("pid-file={}\n", self.pid_path().display()));
        out.push_str("user=root\n");
        out.push_str("port=53\n");
        out.push_str(&format!("interface={}\n", self.bridge));
        out.push_str("interface=wg0\n");
        out.push_str("no-dhcp-interface=wg0\n");
        let mut seen_gws = BTreeSet::new();
        seen_gws.insert(self.gateway);
        let extras: Vec<_> = self
            .extra_subnets()
            .into_iter()
            .filter(|sub| seen_gws.insert(sub.gateway))
            .collect();
        for sub in &extras {
            out.push_str(&format!("interface={}\n", sub.bridge));
        }
        out.push_str("bind-dynamic\n");
        out.push_str("except-interface=lo\n");
        out.push_str("no-hosts\n");
        out.push_str("no-resolv\n");
        out.push_str("domain-needed\n");
        out.push_str("bogus-priv\n");
        out.push_str(&format!("local=/{domain}/\n"));
        out.push_str(&format!("domain={domain}\n"));
        out.push_str("expand-hosts\n");
        out.push_str(&format!("address=/.offload.{domain}/{}\n", self.gateway));
        out.push_str(&format!("hostsdir={}\n", self.hosts_dir_path().display()));

        if s.upstream_servers.is_empty() {
            out.push_str("server=1.1.1.1\n");
            out.push_str("server=8.8.8.8\n");
        } else {
            for up in &s.upstream_servers {
                out.push_str(&format!("server={up}\n"));
            }
        }

        let any_dhcp = s.enable_dhcp || !extras.is_empty();
        if s.enable_dhcp
            && let Some((range_start, range_end, netmask)) =
                compute_dhcp_range(self.gateway, self.prefix_len)
        {
            out.push_str(&format!("dhcp-range={range_start},{range_end},{netmask},12h\n"));
            out.push_str(&format!("dhcp-option=option:router,{}\n", self.gateway));
            out.push_str(&format!("dhcp-option=option:dns-server,{}\n", self.gateway));
            out.push_str(&format!(
                "dhcp-option=option:domain-search,{domain},vm.{domain},lxc.{domain},oci.{domain}\n"
            ));
        }
        for sub in &extras {
            let Some((def_start, def_end, netmask)) =
                compute_dhcp_range(sub.gateway, sub.prefix_len)
            else {
                continue;
            };
            let start = sub.range_start.unwrap_or(def_start);
            let end = sub.range_end.unwrap_or(def_end);
            let lease = if sub.lease_time.trim().is_empty() {
                "12h"
            } else {
                sub.lease_time.trim()
            };
            let tag = sanitize_host_label(&sub.bridge);
            out.push_str(&format!(
                "dhcp-range=set:{tag},{start},{end},{netmask},{lease}\n"
            ));
            out.push_str(&format!(
                "dhcp-option=tag:{tag},option:router,{}\n",
                sub.gateway
            ));
            out.push_str(&format!(
                "dhcp-option=tag:{tag},option:dns-server,{}\n",
                sub.gateway
            ));
            out.push_str(&format!(
                "dhcp-option=tag:{tag},option:domain-search,{domain},vm.{domain},lxc.{domain},oci.{domain}\n"
            ));
        }
        if any_dhcp {
            out.push_str(&format!("dhcp-hostsdir={}\n", self.dhcp_hosts_dir_path().display()));
            out.push_str(&format!(
                "dhcp-leasefile={}\n",
                self.run_dir.join("dhcp.leases").display()
            ));
            out.push_str("dhcp-authoritative\n");
        }

        let blocklist = self.run_dir.join("blocklist.conf");
        if blocklist.is_file() {
            out.push_str(&format!("conf-file={}\n", blocklist.display()));
        }
        if self.run_dir.join("querylog.enabled").is_file() {
            out.push_str("log-queries\n");
            out.push_str(&format!(
                "log-facility={}\n",
                self.run_dir.join("queries.log").display()
            ));
        }

        out
    }

    /// Renders `<run_dir>/hosts` combining gateway, workload aliases, and custom A records.
    pub fn render_hosts(&self, workloads: &[WorkloadDnsHost]) -> String {
        let s = self.settings();
        let domain = &s.domain;
        let mut out = String::new();
        out.push_str("# Managed by Klyro SDN — live workload & custom DNS records\n");
        out.push_str(&format!(
            "{} klyro-gateway gateway.{domain} offload.{domain}\n",
            self.gateway
        ));

        for w in workloads {
            let mut names = BTreeSet::new();
            let short = sanitize_host_label(&w.id);
            if !short.is_empty() {
                names.insert(short.clone());
                names.insert(format!("{short}.{domain}"));
            }
            let fqdn = w.fqdn.trim().trim_end_matches('.').to_ascii_lowercase();
            if !fqdn.is_empty() && is_safe_dns_name(&fqdn) {
                names.insert(fqdn.clone());
                if let Some((first, _)) = fqdn.split_once('.')
                    && !first.is_empty()
                {
                    names.insert(first.to_string());
                }
            }
            if !names.is_empty() {
                let joined: Vec<String> = names.into_iter().collect();
                out.push_str(&format!("{} {}\n", w.ip, joined.join(" ")));
            }
        }

        for (fqdn, ip_str) in &s.custom_records {
            if let Ok(ip) = ip_str.parse::<Ipv4Addr>()
                && is_safe_dns_name(fqdn)
            {
                let mut names = vec![fqdn.clone()];
                let suffix = format!(".{domain}");
                if let Some(short) = fqdn.strip_suffix(&suffix)
                    && !short.is_empty()
                    && !short.contains('.')
                {
                    names.push(short.to_string());
                }
                out.push_str(&format!("{ip} {}\n", names.join(" ")));
            }
        }

        for lease in self.static_leases() {
            let short = sanitize_host_label(&lease.hostname);
            if !short.is_empty() {
                out.push_str(&format!("{} {short} {short}.{domain}\n", lease.ip));
            }
        }

        out
    }

    /// Renders `<run_dir>/dhcp-hosts` for deterministic MAC -> static IPAM & router reservations.
    pub fn render_dhcp_hosts(&self, workloads: &[WorkloadDnsHost]) -> String {
        let mut out = String::new();
        out.push_str("# Managed by Klyro SDN — static MAC to IPAM IP reservations\n");
        for w in workloads {
            if let Some(mac) = &w.mac {
                let short = sanitize_host_label(&w.id);
                if !short.is_empty() {
                    out.push_str(&format!("{mac},{},{short}\n", w.ip));
                } else {
                    out.push_str(&format!("{mac},{}\n", w.ip));
                }
            }
        }
        for lease in self.static_leases() {
            let short = sanitize_host_label(&lease.hostname);
            if !short.is_empty() {
                out.push_str(&format!("{},{},{short}\n", lease.mac, lease.ip));
            } else {
                out.push_str(&format!("{},{}\n", lease.mac, lease.ip));
            }
        }
        out
    }

    /// Renders a guest `/etc/resolv.conf` pointing at the SDN bridge gateway with search domains.
    pub fn render_resolv_conf(&self) -> String {
        let searches = self.search_domains().join(" ");
        format!(
            "# Managed by Klyro SDN\nsearch {searches}\nnameserver {}\n",
            self.gateway
        )
    }
}

/// Computes a safe dynamic DHCP pool in the upper half of the SDN subnet so it does
/// not collide with sequential static IPAM leases allocated from the bottom (`.2`, `.3`, ...).
fn compute_dhcp_range(gateway: Ipv4Addr, prefix_len: u8) -> Option<(Ipv4Addr, Ipv4Addr, Ipv4Addr)> {
    if !(16..=29).contains(&prefix_len) {
        return None;
    }
    let mask = !0u32 << (32 - prefix_len);
    let net = u32::from(gateway) & mask;
    let host_count = !mask;
    if host_count < 8 {
        return None;
    }
    let start = net + (host_count / 2).max(2);
    let end = net + host_count - 2;
    if start >= end {
        return None;
    }
    Some((
        Ipv4Addr::from(start),
        Ipv4Addr::from(end),
        Ipv4Addr::from(mask),
    ))
}

fn sanitize_host_label(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

pub fn normalize_fqdn(raw: &str) -> Result<String, String> {
    let clean = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean.is_empty() || clean.len() > 253 {
        return Err("hostname must be 1–253 characters".into());
    }
    if !is_safe_dns_name(&clean) {
        return Err(format!(
            "invalid hostname '{raw}' (use letters, digits, hyphens, and dots)"
        ));
    }
    Ok(clean)
}

fn is_safe_dns_name(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
