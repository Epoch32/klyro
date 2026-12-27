use crate::ui;
use anyhow::{Result, bail};
use clap::Subcommand;
use klyro_proto::api::klyro_control_client::KlyroControlClient;
use klyro_proto::api::{SealVaultRequest, UnsealVaultRequest, VaultStatusRequest, VaultStatusResponse};
use std::io::IsTerminal;
use tonic::transport::Channel;

#[derive(Debug, Subcommand)]
pub enum VaultAction {
    /// Show Vault seal state, key protection backend, and systemd-creds/TPM2 capabilities.
    Status,
    /// Unlock a sealed Vault using the Sealed Boot passphrase.
    Unseal {
        /// Passphrase (prompted interactively with masking if omitted).
        #[arg(long)]
        passphrase: Option<String>,
    },
    /// Manually seal the live Vault and zeroize the master key from memory (requires Sealed Boot).
    Seal,
}

fn backend_label(raw: &str) -> &'static str {
    match raw {
        "systemd_creds" => "systemd-creds (encrypted at rest)",
        "sealed_boot" => "Sealed Boot (passphrase-wrapped)",
        _ => "plaintext 0600 file",
    }
}

fn print_status(st: &VaultStatusResponse, json: bool) -> Result<()> {
    if json {
        ui::print_json(&serde_json::json!({
            "sealed": st.sealed,
            "sealed_boot": st.sealed_boot,
            "backend": st.backend,
            "key_id": if st.key_id.is_empty() { None } else { Some(&st.key_id) },
            "active_path": st.active_path,
            "systemd_creds_available": st.systemd_creds_available,
            "tpm2_available": st.tpm2_available,
            "tpm2_status": st.tpm2_status,
            "credential_injected": st.credential_injected,
            "dropin_installed": st.dropin_installed,
        }))?;
        return Ok(());
    }
    ui::header_line("Klyro Vault");
    ui::print_kv(&[
        (
            "State",
            if st.sealed {
                ui::state_badge("failed") + "  (SEALED)"
            } else {
                ui::state_badge("healthy") + "  (unsealed)"
            },
        ),
        (
            "Sealed Boot",
            if st.sealed_boot {
                ui::warn("enabled")
            } else {
                ui::dim("disabled")
            },
        ),
        ("Key Backend", backend_label(&st.backend).to_string()),
        (
            "Key ID",
            if st.key_id.is_empty() {
                ui::dim("unavailable while sealed")
            } else {
                st.key_id.clone()
            },
        ),
        ("Active Path", ui::dim(&st.active_path)),
        (
            "systemd-creds",
            if st.systemd_creds_available {
                format!(
                    "{} (TPM2: {}, drop-in: {}, injected: {})",
                    ui::ok("available"),
                    st.tpm2_status,
                    if st.dropin_installed { "yes" } else { "no" },
                    if st.credential_injected { "yes" } else { "no" }
                )
            } else {
                ui::dim("unavailable")
            },
        ),
    ]);
    Ok(())
}

pub async fn run(
    mut client: KlyroControlClient<Channel>,
    action: VaultAction,
    json: bool,
) -> Result<bool> {
    match action {
        VaultAction::Status => {
            let st = client
                .get_vault_status(VaultStatusRequest {})
                .await?
                .into_inner();
            print_status(&st, json)?;
            Ok(true)
        }
        VaultAction::Unseal { passphrase } => {
            let interactive = !json && passphrase.is_none() && std::io::stdin().is_terminal();
            let pw = if let Some(p) = passphrase {
                p
            } else if interactive {
                cliclack::password("Vault unlock passphrase").interact()?
            } else {
                bail!("--passphrase is required when stdin is not interactive");
            };
            let st = client
                .unseal_vault(UnsealVaultRequest { passphrase: pw })
                .await?
                .into_inner();
            if json {
                print_status(&st, true)?;
            } else {
                println!(
                    "{} Vault unsealed ({}).",
                    ui::ok("✓"),
                    ui::dim(&st.key_id)
                );
            }
            Ok(true)
        }
        VaultAction::Seal => {
            let st = client.seal_vault(SealVaultRequest {}).await?.into_inner();
            if json {
                print_status(&st, true)?;
            } else {
                println!(
                    "{} Vault sealed — master key zeroized from memory.",
                    ui::ok("✓")
                );
            }
            Ok(true)
        }
    }
}
