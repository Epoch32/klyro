use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nexus_core::schema::{
    generate_core_schemas, load_plugin_schemas_dir, merge_plugin_config_schemas,
    write_schema_bundle,
};
use nexus_core::validate::ConfigBundle;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(name = "nexusctl", version, about = "Nexus CLI — manifest validator, schema sync, and cluster tool")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Validate Nexus TOML manifests (syntax + cross-file semantics).
    Validate {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Treat warnings as errors.
        #[arg(long)]
        strict: bool,
    },
    /// Export or sync JSON Schemas for VS Code / Taplo.
    Schema {
        #[command(subcommand)]
        action: SchemaAction,
    },
}

#[derive(Debug, Subcommand)]
enum SchemaAction {
    /// Export core Draft-07 JSON Schemas from nexus-core Rust types.
    Export {
        #[arg(long, default_value = "schemas")]
        out_dir: PathBuf,
    },
    /// Generate core schemas and merge installed plugin schemas for local IDE tooling.
    Sync {
        #[arg(long, default_value = ".nexus/schemas")]
        out_dir: PathBuf,
        #[arg(long, default_value = ".nexus/plugins")]
        plugins_dir: PathBuf,
    },
}

fn run(cli: Cli) -> Result<bool> {
    match cli.command {
        Commands::Validate { paths, strict } => {
            let report = ConfigBundle::load_paths(&paths)
                .context("failed to load Nexus TOML manifests")?
                .validate();

            for diag in &report.diagnostics {
                eprintln!("{diag}");
            }

            let (errs, warns) = (report.errors().count(), report.warnings().count());
            println!(
                "Checked {} file(s): {} provider(s), {} offload(s), {} workload(s) — {errs} error(s), {warns} warning(s)",
                report.files_checked.len(),
                report.providers_count,
                report.offloads_count,
                report.workloads_count,
            );
            Ok(errs == 0 && (!strict || warns == 0))
        }
        Commands::Schema {
            action: SchemaAction::Export { out_dir },
        } => {
            for path in write_schema_bundle(&generate_core_schemas()?, &out_dir)? {
                println!("Exported {path}");
            }
            Ok(true)
        }
        Commands::Schema {
            action: SchemaAction::Sync { out_dir, plugins_dir },
        } => {
            let mut bundle = generate_core_schemas()?;
            let plugins = load_plugin_schemas_dir(&plugins_dir)?;
            merge_plugin_config_schemas(&mut bundle.providers, &plugins);
            for path in write_schema_bundle(&bundle, &out_dir)? {
                println!("Synced {path}");
            }
            println!("Merged {} plugin schema(s) from {}", plugins.len(), plugins_dir.display());
            Ok(true)
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}
