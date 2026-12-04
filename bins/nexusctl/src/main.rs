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
#[command(
    name = "nexusctl",
    version,
    about = "Nexus CLI — declarative TOML validator, schema generator, and cluster management tool"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Validate one or more Nexus TOML manifest files or directories (syntax + cross-file semantics).
    Validate {
        /// Paths to TOML manifest files or directories containing manifests.
        #[arg(required = true)]
        paths: Vec<PathBuf>,

        /// Fail with non-zero exit code if any warnings are emitted.
        #[arg(long)]
        strict: bool,
    },

    /// Export or synchronize JSON Schemas for VS Code / Taplo TOML autocomplete & validation.
    Schema {
        #[command(subcommand)]
        action: SchemaAction,
    },
}

#[derive(Debug, Subcommand)]
enum SchemaAction {
    /// Export core Draft-07 JSON Schemas generated directly from nexus-core Rust types.
    Export {
        /// Destination directory for generated *.schema.json files.
        #[arg(long, default_value = "schemas")]
        out_dir: PathBuf,
    },

    /// Generate core schemas and merge any installed plugin config schemas for local IDE tooling.
    Sync {
        /// Destination directory for merged *.schema.json files.
        #[arg(long, default_value = ".nexus/schemas")]
        out_dir: PathBuf,

        /// Directory containing plugin-exported *.schema.json files.
        #[arg(long, default_value = ".nexus/plugins")]
        plugins_dir: PathBuf,
    },
}

fn run(cli: Cli) -> Result<bool> {
    match cli.command {
        Commands::Validate { paths, strict } => {
            let bundle = ConfigBundle::load_paths(&paths)
                .context("failed to load one or more Nexus TOML manifests")?;
            let report = bundle.validate();

            let err_count = report.errors().count();
            let warn_count = report.warnings().count();

            for diag in &report.diagnostics {
                eprintln!("{diag}");
            }

            println!(
                "Checked {} file(s): {} provider(s), {} offload(s), {} workload(s) — {} error(s), {} warning(s)",
                report.files_checked.len(),
                report.providers_count,
                report.offloads_count,
                report.workloads_count,
                err_count,
                warn_count
            );

            if err_count > 0 || (strict && warn_count > 0) {
                return Ok(false);
            }
            Ok(true)
        }
        Commands::Schema { action } => match action {
            SchemaAction::Export { out_dir } => {
                let bundle = generate_core_schemas()?;
                let written = write_schema_bundle(&bundle, &out_dir)?;
                for path in written {
                    println!("Exported {path}");
                }
                Ok(true)
            }
            SchemaAction::Sync {
                out_dir,
                plugins_dir,
            } => {
                let mut bundle = generate_core_schemas()?;
                let plugins = load_plugin_schemas_dir(&plugins_dir)?;
                let plugin_count = plugins.len();
                merge_plugin_config_schemas(&mut bundle.providers, &plugins);
                let written = write_schema_bundle(&bundle, &out_dir)?;
                for path in written {
                    println!("Synced {path}");
                }
                println!("Merged {plugin_count} plugin schema(s) from {}", plugins_dir.display());
                Ok(true)
            }
        },
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}
