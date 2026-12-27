use crate::presets::{format_cli_command, format_connection_uri, format_env_snippet, oci_image_for};
use crate::runtime::{
    ensure_tls_certs, render_env_file, render_systemd_unit, render_valkey_conf,
};
use crate::{
    DbBackupRecord, DbEngine, DbInstanceRecord, DbStorageBackend, allocate_port,
    generate_db_password, load_backups, load_registry, save_backups, save_registry,
    validate_db_id, validate_db_identifier, validate_host_bind, validate_version_tag,
    validate_zfs_dataset,
};
use std::path::Path;

fn sample_record(engine: DbEngine, port: u16, tls_enabled: bool) -> DbInstanceRecord {
    DbInstanceRecord {
        id: "main-db".into(),
        name: "Main DB".into(),
        engine,
        version: match engine {
            DbEngine::Postgres => "17-alpine".into(),
            DbEngine::Valkey => "8-alpine".into(),
            DbEngine::Mariadb => "11.4".into(),
        },
        oci_image: oci_image_for(engine, "").unwrap(),
        host_bind: "127.0.0.1".into(),
        port,
        username: "klyro".into(),
        database: "appdb".into(),
        vault_secret_path: "databases/main-db/password".into(),
        cpus: 2,
        mem_mib: 1024,
        max_connections: 100,
        maxmemory_policy: "allkeys-lru".into(),
        tls_enabled,
        storage_backend: DbStorageBackend::Directory,
        zfs_dataset: None,
        parent_id: None,
        parent_snapshot: None,
        expires_at_ms: None,
        autostart: true,
        created_at_ms: 1_700_000_000_000,
        last_backup_at_ms: None,
        last_verified_at_ms: None,
    }
}

#[test]
fn validators_and_generators_behave_safely() {
    assert_eq!(validate_db_id("  Prod-DB-1 ").unwrap(), "prod-db-1");
    assert!(validate_db_id("-bad").is_err());
    assert!(validate_db_id("a").is_err());
    assert!(validate_db_id("bad_id").is_err());

    assert_eq!(validate_db_identifier("app_user", "user").unwrap(), "app_user");
    assert!(validate_db_identifier("1bad", "user").is_err());
    assert!(validate_db_identifier("drop;table", "db").is_err());

    assert_eq!(validate_host_bind("localhost").unwrap(), "127.0.0.1");
    assert_eq!(validate_host_bind("0.0.0.0").unwrap(), "0.0.0.0");
    assert!(validate_host_bind("not-an-ip").is_err());

    assert_eq!(validate_version_tag("17-alpine").unwrap(), "17-alpine");
    assert!(validate_version_tag("17;rm -rf /").is_err());

    assert_eq!(validate_zfs_dataset("tank/klyro/db/main").unwrap(), "tank/klyro/db/main");
    assert!(validate_zfs_dataset("../evil").is_err());

    let pw1 = generate_db_password();
    let pw2 = generate_db_password();
    assert_eq!(pw1.len(), 24);
    assert!(pw1.bytes().all(|b| b.is_ascii_alphanumeric()));
    assert_ne!(pw1, pw2);
}

#[test]
fn port_allocation_skips_used_ports() {
    let existing = vec![
        sample_record(DbEngine::Postgres, 5432, false),
        sample_record(DbEngine::Postgres, 5433, false),
    ];
    assert_eq!(allocate_port(&existing, DbEngine::Postgres), 5434);
    assert_eq!(allocate_port(&existing, DbEngine::Valkey), 6379);
}

#[test]
fn uri_cli_and_env_formatting_handle_tls() {
    let pg = sample_record(DbEngine::Postgres, 5432, true);
    assert_eq!(
        format_connection_uri(&pg, "127.0.0.1", "secret"),
        "postgresql://klyro:secret@127.0.0.1:5432/appdb?sslmode=require"
    );
    assert!(format_cli_command(&pg, "127.0.0.1", "secret").contains("sslmode=require"));
    assert!(format_env_snippet(&pg, "127.0.0.1", "secret").contains("PGDATABASE=\"appdb\""));

    let vk = sample_record(DbEngine::Valkey, 6379, true);
    assert_eq!(
        format_connection_uri(&vk, "127.0.0.1", "••••••"),
        "rediss://:••••••@127.0.0.1:6379"
    );
    assert!(format_cli_command(&vk, "127.0.0.1", "secret").contains("--tls"));

    let md = sample_record(DbEngine::Mariadb, 3306, false);
    assert_eq!(
        format_connection_uri(&md, "127.0.0.1", "secret"),
        "mysql://klyro:secret@127.0.0.1:3306/appdb"
    );
}

#[test]
fn passwords_never_leak_into_systemd_unit_and_render_in_secret_files() {
    let secret = "SuperSecretDbPass98765";
    let dir = Path::new("/var/lib/klyro");
    let ctr = Path::new("/usr/bin/ctr");

    for engine in [DbEngine::Postgres, DbEngine::Valkey, DbEngine::Mariadb] {
        let rec = sample_record(engine, engine.default_port(), true);
        let unit = render_systemd_unit(dir, &rec, ctr);
        assert!(
            !unit.contains(secret),
            "password must never appear in systemd unit for {engine:?}"
        );
        let env = render_env_file(&rec, secret);
        match engine {
            DbEngine::Postgres => assert!(env.contains("POSTGRES_PASSWORD=SuperSecretDbPass98765")),
            DbEngine::Mariadb => assert!(env.contains("MARIADB_PASSWORD=SuperSecretDbPass98765")),
            DbEngine::Valkey => {
                assert!(!env.contains(secret));
                let conf = render_valkey_conf(&rec, secret);
                assert!(conf.contains("requirepass SuperSecretDbPass98765"));
                assert!(conf.contains("tls-port 6379"));
                assert!(conf.contains("maxmemory 819mb"));
            }
        }
    }
}

#[test]
fn tls_certs_and_persistence_roundtrip() {
    let tmp = std::env::temp_dir().join(format!("klyro_db_unit_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let rec = sample_record(DbEngine::Postgres, 5432, true);

    let tls_dir = ensure_tls_certs(&tmp, &rec).unwrap();
    assert!(tls_dir.join("ca.crt").is_file());
    assert!(tls_dir.join("server.crt").is_file());
    assert!(tls_dir.join("server.key").is_file());

    save_registry(&tmp, std::slice::from_ref(&rec)).unwrap();
    let loaded = load_registry(&tmp);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, "main-db");

    let bk = DbBackupRecord {
        id: "bk-1".into(),
        db_id: "main-db".into(),
        filename: "bk-1.sql.gz".into(),
        size_bytes: 2048,
        created_at_ms: 1_700_000_000_100,
        verified: true,
        verified_at_ms: Some(1_700_000_000_200),
        notes: "nightly".into(),
    };
    save_backups(&tmp, "main-db", &[bk]).unwrap();
    let loaded_bk = load_backups(&tmp, "main-db");
    assert_eq!(loaded_bk.len(), 1);
    assert!(loaded_bk[0].verified);

    let _ = std::fs::remove_dir_all(&tmp);
}
