//! Built-in managed database presets, image resolution, and connection string formatters.

use crate::{DbEngine, DbInstanceRecord, DbPreset, validate_version_tag};

pub fn builtin_presets() -> Vec<DbPreset> {
    vec![
        DbPreset {
            engine: DbEngine::Postgres,
            name: "PostgreSQL".into(),
            tagline: "ACID relational database with ZFS copy-on-write branching, SQL console, and pg_dump backups.".into(),
            default_version: "17-alpine".into(),
            versions: vec!["17-alpine".into(), "16-alpine".into(), "15-alpine".into()],
            default_port: 5432,
            default_user: "klyro".into(),
            default_database: "appdb".into(),
            recommended_cpus: 2,
            recommended_mem_mib: 1024,
            protocol: "postgresql".into(),
            supports_query: true,
            supports_branching: true,
        },
        DbPreset {
            engine: DbEngine::Valkey,
            name: "Valkey".into(),
            tagline: "Open-source Redis-compatible in-memory cache and queue with AOF persistence and TLS.".into(),
            default_version: "8-alpine".into(),
            versions: vec!["8-alpine".into(), "7.2-alpine".into()],
            default_port: 6379,
            default_user: "default".into(),
            default_database: "0".into(),
            recommended_cpus: 1,
            recommended_mem_mib: 512,
            protocol: "redis".into(),
            supports_query: true,
            supports_branching: true,
        },
        DbPreset {
            engine: DbEngine::Mariadb,
            name: "MariaDB".into(),
            tagline: "Drop-in MySQL-compatible relational database with InnoDB tuning and verified dumps.".into(),
            default_version: "11.4".into(),
            versions: vec!["11.4".into(), "10.11".into()],
            default_port: 3306,
            default_user: "klyro".into(),
            default_database: "appdb".into(),
            recommended_cpus: 2,
            recommended_mem_mib: 1024,
            protocol: "mysql".into(),
            supports_query: true,
            supports_branching: true,
        },
    ]
}

pub fn find_preset(engine: DbEngine) -> DbPreset {
    builtin_presets()
        .into_iter()
        .find(|p| p.engine == engine)
        .expect("builtin preset missing for engine")
}

pub fn oci_image_for(engine: DbEngine, version: &str) -> Result<String, String> {
    let tag = if version.trim().is_empty() {
        find_preset(engine).default_version
    } else {
        validate_version_tag(version)?
    };
    let image = match engine {
        DbEngine::Postgres => format!("docker.io/library/postgres:{tag}"),
        DbEngine::Valkey => format!("docker.io/valkey/valkey:{tag}"),
        DbEngine::Mariadb => format!("docker.io/library/mariadb:{tag}"),
    };
    Ok(image)
}

pub fn format_connection_uri(rec: &DbInstanceRecord, host: &str, password_or_mask: &str) -> String {
    let host_part = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    match rec.engine {
        DbEngine::Postgres => {
            let tls = if rec.tls_enabled { "?sslmode=require" } else { "" };
            format!(
                "postgresql://{}:{}@{host_part}:{}/{}{tls}",
                rec.username, password_or_mask, rec.port, rec.database
            )
        }
        DbEngine::Valkey => {
            let scheme = if rec.tls_enabled { "rediss" } else { "redis" };
            format!("{scheme}://:{password_or_mask}@{host_part}:{}", rec.port)
        }
        DbEngine::Mariadb => {
            let tls = if rec.tls_enabled { "?ssl-mode=REQUIRED" } else { "" };
            format!(
                "mysql://{}:{}@{host_part}:{}/{}{tls}",
                rec.username, password_or_mask, rec.port, rec.database
            )
        }
    }
}

pub fn format_cli_command(rec: &DbInstanceRecord, host: &str, password: &str) -> String {
    let uri = format_connection_uri(rec, host, password);
    match rec.engine {
        DbEngine::Postgres => format!("psql '{uri}'"),
        DbEngine::Valkey => {
            let tls = if rec.tls_enabled { " --tls" } else { "" };
            format!(
                "REDISCLI_AUTH='{password}' valkey-cli -h {host} -p {}{tls}",
                rec.port
            )
        }
        DbEngine::Mariadb => {
            let tls = if rec.tls_enabled { " --ssl" } else { "" };
            format!(
                "MYSQL_PWD='{password}' mariadb -h {host} -P {} -u {}{tls} {}",
                rec.port, rec.username, rec.database
            )
        }
    }
}

pub fn format_env_snippet(rec: &DbInstanceRecord, host: &str, password: &str) -> String {
    let uri = format_connection_uri(rec, host, password);
    match rec.engine {
        DbEngine::Postgres => format!(
            "DATABASE_URL=\"{uri}\"\nPGHOST=\"{host}\"\nPGPORT=\"{}\"\nPGUSER=\"{}\"\nPGPASSWORD=\"{password}\"\nPGDATABASE=\"{}\"",
            rec.port, rec.username, rec.database
        ),
        DbEngine::Valkey => format!(
            "REDIS_URL=\"{uri}\"\nREDIS_HOST=\"{host}\"\nREDIS_PORT=\"{}\"\nREDIS_PASSWORD=\"{password}\"",
            rec.port
        ),
        DbEngine::Mariadb => format!(
            "DATABASE_URL=\"{uri}\"\nMYSQL_HOST=\"{host}\"\nMYSQL_PORT=\"{}\"\nMYSQL_USER=\"{}\"\nMYSQL_PASSWORD=\"{password}\"\nMYSQL_DATABASE=\"{}\"",
            rec.port, rec.username, rec.database
        ),
    }
}
