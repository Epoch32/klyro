pub mod alerts;
pub mod history;
pub mod sensors;
pub mod syslog;
pub mod ups;

pub use alerts::AlertManager;
pub use history::MetricsHistoryManager;
pub use syslog::SyslogReceiverManager;

/// Maps observatory component names to `(apt_packages, systemd_units)` for 1-click install.
pub fn observatory_component_spec(
    name: &str,
) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match name {
        "nut" => Some((&["nut", "nut-client"], &[])),
        "lm-sensors" => Some((&["lm-sensors"], &[])),
        _ => None,
    }
}
