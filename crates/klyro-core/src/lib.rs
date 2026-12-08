pub mod error;
pub mod manifest;
pub mod policy_expr;
pub mod schema;
pub mod types;
pub mod util;
pub mod validate;

/// Serde default helper returning `true`.
pub fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use crate::policy_expr::{TelemetrySnapshot, parse_policy_expr};
    use crate::schema::{generate_core_schemas, merge_plugin_config_schemas};
    use crate::types::{ByteSize, DurationSpec, VaultUri};
    use crate::validate::ConfigBundle;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::time::Duration;

    #[test]
    fn byte_size_parsing() {
        assert_eq!(ByteSize::parse("4MiB").unwrap().as_bytes(), 4 * 1024 * 1024);
        assert_eq!(ByteSize::parse("2TiB").unwrap().as_bytes(), 2 * 1024_u64.pow(4));
        assert!(ByteSize::parse("250GBs").is_err());
        assert!(ByteSize::parse("0GiB").is_err());
    }

    #[test]
    fn duration_parsing() {
        assert_eq!(DurationSpec::parse("5m").unwrap().as_std_duration(), Duration::from_secs(300));
        assert_eq!(DurationSpec::parse("6h").unwrap().as_std_duration(), Duration::from_secs(21_600));
        assert!(DurationSpec::parse("10w").is_err());
    }

    #[test]
    fn vault_uri_validation() {
        assert!(VaultUri::parse("vault://providers/cloudflare_r2").is_ok());
        assert!(VaultUri::parse("plain-secret").is_err());
        assert!(VaultUri::parse("vault://").is_err());
    }

    #[test]
    fn policy_expr_parse_and_eval() {
        let expr = parse_policy_expr("local.gpu.util > 80% || local.gpu.sessions >= 3").unwrap();
        let idle = TelemetrySnapshot {
            local_gpu_util: 25.0,
            local_gpu_sessions: 1.0,
            ..Default::default()
        };
        assert!(!expr.eval(&idle));

        let busy_util = TelemetrySnapshot {
            local_gpu_util: 85.0,
            local_gpu_sessions: 1.0,
            ..Default::default()
        };
        assert!(expr.eval(&busy_util));

        let busy_sessions = TelemetrySnapshot {
            local_gpu_util: 40.0,
            local_gpu_sessions: 3.0,
            ..Default::default()
        };
        assert!(expr.eval(&busy_sessions));

        assert!(parse_policy_expr("local.unknown.metric > 5").is_err());
        assert!(parse_policy_expr("local.gpu.sessions > 50%").is_err());
    }

    #[test]
    fn examples_directory_validates_cleanly() {
        let examples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let bundle = ConfigBundle::load_paths(&[examples_dir]).expect("load examples");
        let report = bundle.validate();

        assert!(
            report.is_ok(),
            "expected zero validation errors, got: {:?}",
            report.diagnostics
        );
        assert_eq!(report.providers_count, 4);
        assert_eq!(report.offloads_count, 5);
        assert_eq!(report.workloads_count, 3);
    }

    #[test]
    fn cross_file_broken_ref_is_caught() {
        let tmp = std::env::temp_dir().join("klyro_test_broken_ref");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        std::fs::write(
            tmp.join("offloads.toml"),
            r#"
[offload.broken]
engine = "s3"
listen_host = "s3.offload.klyro"
bucket = "media"

[offload.broken.policy]
mode = "tier"
hot_backend = "local"
cold_backend = "provider.does_not_exist"
monthly_budget_usd = 5.0
"#,
        )
        .unwrap();

        let bundle = ConfigBundle::load_paths(std::slice::from_ref(&tmp)).unwrap();
        let report = bundle.validate();
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(!report.is_ok());
        assert!(
            report
                .errors()
                .any(|d| d.message.contains("provider.does_not_exist"))
        );
    }

    #[test]
    fn schema_generation_and_plugin_merge() {
        let mut bundle = generate_core_schemas().expect("generate core schemas");
        let mut plugins = BTreeMap::new();
        plugins.insert(
            "runpod".to_string(),
            serde_json::json!({
                "type": "object",
                "properties": {
                    "gpu_class": { "type": "string" }
                }
            }),
        );
        merge_plugin_config_schemas(&mut bundle.providers, &plugins);
        let rendered = serde_json::to_string(&bundle.providers).unwrap();
        assert!(rendered.contains("gpu_class"));
    }
}
