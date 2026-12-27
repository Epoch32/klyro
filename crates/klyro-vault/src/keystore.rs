use crate::envelope::write_secret_file_0600;
use crate::systemd_creds;
use crate::{
    EncryptedBundle, MasterKey, Vault, VaultError, decrypt_sealed_master_key,
    encrypt_sealed_master_key,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use zeroize::Zeroizing;

pub const SYSTEMD_CRED_NAME: &str = "klyro-master-key";
pub const SYSTEMD_CRED_PATH: &str = "/etc/credstore.encrypted/klyro-master.cred";
pub const SYSTEMD_DROPIN_PATH: &str = "/etc/systemd/system/klyrod.service.d/10-vault-creds.conf";
pub(crate) const SYSTEMD_CRED_DIR: &str = "/etc/credstore.encrypted";
pub(crate) const SYSTEMD_DROPIN_DIR: &str = "/etc/systemd/system/klyrod.service.d";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyBackend {
    PlaintextFile,
    SystemdCreds,
    SealedBoot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemdCredsCaps {
    pub available: bool,
    pub systemd_active: bool,
    pub tpm2_status: String,
    pub tpm2_available: bool,
    pub credential_injected: bool,
    pub dropin_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeystoreStatus {
    pub sealed: bool,
    pub sealed_boot: bool,
    pub backend: KeyBackend,
    pub key_id: Option<String>,
    pub active_path: String,
    pub systemd_creds: SystemdCredsCaps,
}

#[derive(Debug, Clone)]
struct LoadedMeta {
    backend: KeyBackend,
    active_path: PathBuf,
    credential_injected: bool,
}

/// Manages how Klyro's vault `MasterKey` is persisted across reboots:
/// `systemd-creds` (host/TPM2 encrypted), optional passphrase-locked Sealed Boot, or fallback `0600` file.
pub struct MasterKeyStore {
    data_dir: PathBuf,
    allow_system_paths: bool,
    meta: RwLock<LoadedMeta>,
}

impl MasterKeyStore {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let allow_system_paths = data_dir == Path::new("/var/lib/klyro");
        let default_path = data_dir.join("master.key");
        Self {
            data_dir,
            allow_system_paths,
            meta: RwLock::new(LoadedMeta {
                backend: KeyBackend::PlaintextFile,
                active_path: default_path,
                credential_injected: false,
            }),
        }
    }

    pub fn plaintext_path(&self) -> PathBuf {
        self.data_dir.join("master.key")
    }

    pub fn sealed_path(&self) -> PathBuf {
        self.data_dir.join("master.key.sealed")
    }

    pub fn local_cred_path(&self) -> PathBuf {
        self.data_dir.join("master.key.cred")
    }

    pub fn preferred_cred_path(&self) -> PathBuf {
        if self.allow_system_paths {
            PathBuf::from(SYSTEMD_CRED_PATH)
        } else {
            self.local_cred_path()
        }
    }

    fn set_meta(&self, backend: KeyBackend, active_path: PathBuf, credential_injected: bool) {
        let mut guard = self.meta.write().unwrap_or_else(|e| e.into_inner());
        *guard = LoadedMeta {
            backend,
            active_path,
            credential_injected,
        };
    }

    pub fn probe_systemd_creds_caps(&self) -> SystemdCredsCaps {
        let credential_injected = self
            .meta
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .credential_injected;
        systemd_creds::probe_caps(self.allow_system_paths, credential_injected)
    }

    fn try_persist_systemd_creds(&self, key: &MasterKey, key_mode: &str) -> bool {
        if !self.allow_system_paths || !systemd_creds::running_as_root() {
            return false;
        }
        if !Path::new("/run/systemd/system").is_dir()
            || systemd_creds::find_systemd_creds_bin().is_none()
        {
            return false;
        }
        systemd_creds::write_systemd_cred(
            &self.preferred_cred_path(),
            self.allow_system_paths,
            key,
            key_mode,
        )
        .is_ok()
    }

    fn read_sealed_bundle(&self) -> Result<EncryptedBundle, VaultError> {
        let raw = std::fs::read_to_string(self.sealed_path())?;
        serde_json::from_str(&raw)
            .map_err(|e| VaultError::Crypto(format!("invalid sealed master key file: {e}")))
    }

    fn write_and_verify_sealed(
        &self,
        key: &MasterKey,
        passphrase: &str,
    ) -> Result<(), VaultError> {
        let bundle = encrypt_sealed_master_key(passphrase, key)?;
        let json = serde_json::to_vec_pretty(&bundle)
            .map_err(|e| VaultError::Crypto(format!("serialize sealed key: {e}")))?;
        let path = self.sealed_path();
        write_secret_file_0600(&path, &json)?;
        let reread = self.read_sealed_bundle()?;
        let verified = decrypt_sealed_master_key(passphrase, &reread)?;
        if verified.key_id() != key.key_id() {
            return Err(VaultError::Crypto(
                "sealed master key round-trip verification failed".into(),
            ));
        }
        Ok(())
    }

    /// Loads the vault `MasterKey` at daemon startup.
    /// Returns `(Vault, Some(session_subkey))` when unsealed, or `(Vault::sealed(), None)` under Sealed Boot.
    pub fn load_on_boot(
        &self,
        auto_use_systemd_creds: bool,
    ) -> Result<(Vault, Option<[u8; 32]>), VaultError> {
        std::fs::create_dir_all(&self.data_dir)?;

        let sealed_path = self.sealed_path();
        if sealed_path.is_file() {
            self.set_meta(KeyBackend::SealedBoot, sealed_path, false);
            return Ok((Vault::sealed(), None));
        }

        if let Some(creds_dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
            let injected = PathBuf::from(creds_dir).join(SYSTEMD_CRED_NAME);
            if injected.is_file() {
                let raw = Zeroizing::new(std::fs::read_to_string(&injected)?);
                let key = MasterKey::decode_b64(&raw)?;
                let subkey = key.derive_subkey(b"klyro-http-session-v1");
                self.set_meta(KeyBackend::SystemdCreds, injected, true);
                return Ok((Vault::new(key), Some(subkey)));
            }
        }

        let mut cred_candidates = vec![self.local_cred_path()];
        if self.allow_system_paths {
            cred_candidates.push(PathBuf::from(SYSTEMD_CRED_PATH));
        }
        for cred_path in cred_candidates {
            if cred_path.is_file() {
                let key = systemd_creds::decrypt_cred_file(&cred_path)?;
                let subkey = key.derive_subkey(b"klyro-http-session-v1");
                self.set_meta(KeyBackend::SystemdCreds, cred_path, false);
                return Ok((Vault::new(key), Some(subkey)));
            }
        }

        let plaintext = self.plaintext_path();
        if plaintext.is_file() {
            let key = MasterKey::load_or_create(&plaintext)?;
            let subkey = key.derive_subkey(b"klyro-http-session-v1");
            self.set_meta(KeyBackend::PlaintextFile, plaintext, false);
            return Ok((Vault::new(key), Some(subkey)));
        }

        // Fresh install: generate a new master key and prefer systemd-creds when running under systemd as root.
        let key = MasterKey::generate();
        let subkey = key.derive_subkey(b"klyro-http-session-v1");
        if auto_use_systemd_creds && self.try_persist_systemd_creds(&key, "auto") {
            self.set_meta(KeyBackend::SystemdCreds, self.preferred_cred_path(), false);
            return Ok((Vault::new(key), Some(subkey)));
        }

        key.save_to(&plaintext)?;
        self.set_meta(KeyBackend::PlaintextFile, plaintext, false);
        Ok((Vault::new(key), Some(subkey)))
    }

    pub fn status(&self, vault: &Vault) -> KeystoreStatus {
        let meta = self.meta.read().unwrap_or_else(|e| e.into_inner()).clone();
        let sealed_boot = self.sealed_path().is_file();
        let backend = if sealed_boot {
            KeyBackend::SealedBoot
        } else {
            meta.backend
        };
        KeystoreStatus {
            sealed: vault.is_sealed(),
            sealed_boot,
            backend,
            key_id: vault.key_id(),
            active_path: meta.active_path.display().to_string(),
            systemd_creds: self.probe_systemd_creds_caps(),
        }
    }

    pub fn enable_sealed_boot(
        &self,
        vault: &Vault,
        passphrase: &str,
    ) -> Result<KeystoreStatus, VaultError> {
        let key = vault.with_master_key(|k| Ok(k.clone()))?;
        self.write_and_verify_sealed(&key, passphrase)?;

        // Remove unsealed on-disk key copies only after the sealed bundle verified cleanly.
        let _ = std::fs::remove_file(self.plaintext_path());
        let _ = std::fs::remove_file(self.local_cred_path());
        if self.allow_system_paths {
            let _ = std::fs::remove_file(SYSTEMD_CRED_PATH);
            systemd_creds::remove_systemd_dropin(self.allow_system_paths);
        }
        self.set_meta(KeyBackend::SealedBoot, self.sealed_path(), false);
        Ok(self.status(vault))
    }

    pub fn disable_sealed_boot(
        &self,
        vault: &Vault,
        passphrase: &str,
        prefer_systemd_creds: bool,
    ) -> Result<KeystoreStatus, VaultError> {
        if !self.sealed_path().is_file() {
            return Err(VaultError::Crypto("Sealed Boot is not enabled".into()));
        }
        let bundle = self.read_sealed_bundle()?;
        let key = decrypt_sealed_master_key(passphrase, &bundle)?;
        if vault.is_sealed() {
            vault.unseal_with_master_key(key.clone());
        }

        if prefer_systemd_creds && self.try_persist_systemd_creds(&key, "auto") {
            let _ = std::fs::remove_file(self.plaintext_path());
            self.set_meta(KeyBackend::SystemdCreds, self.preferred_cred_path(), false);
        } else {
            let plaintext = self.plaintext_path();
            key.save_to(&plaintext)?;
            let check = MasterKey::load_or_create(&plaintext)?;
            if check.key_id() != key.key_id() {
                return Err(VaultError::Crypto(
                    "plaintext master key verification failed".into(),
                ));
            }
            self.set_meta(KeyBackend::PlaintextFile, plaintext, false);
        }

        let _ = std::fs::remove_file(self.sealed_path());
        Ok(self.status(vault))
    }

    pub fn change_sealed_boot_passphrase(
        &self,
        vault: &Vault,
        current_passphrase: &str,
        new_passphrase: &str,
    ) -> Result<KeystoreStatus, VaultError> {
        if !self.sealed_path().is_file() {
            return Err(VaultError::Crypto("Sealed Boot is not enabled".into()));
        }
        let bundle = self.read_sealed_bundle()?;
        let key = decrypt_sealed_master_key(current_passphrase, &bundle)?;
        self.write_and_verify_sealed(&key, new_passphrase)?;
        Ok(self.status(vault))
    }

    pub fn migrate_to_systemd_creds(
        &self,
        vault: &Vault,
        key_mode: &str,
    ) -> Result<KeystoreStatus, VaultError> {
        if self.sealed_path().is_file() {
            return Err(VaultError::Crypto(
                "disable Sealed Boot before migrating to systemd-creds".into(),
            ));
        }
        let key = vault.with_master_key(|k| Ok(k.clone()))?;
        let cred_path = systemd_creds::write_systemd_cred(
            &self.preferred_cred_path(),
            self.allow_system_paths,
            &key,
            key_mode,
        )?;
        let _ = std::fs::remove_file(self.plaintext_path());
        self.set_meta(KeyBackend::SystemdCreds, cred_path, false);
        Ok(self.status(vault))
    }

    pub fn unseal_from_sealed_file(
        &self,
        vault: &Vault,
        passphrase: &str,
    ) -> Result<KeystoreStatus, VaultError> {
        if !self.sealed_path().is_file() {
            return Err(VaultError::Crypto("Sealed Boot is not enabled".into()));
        }
        let bundle = self.read_sealed_bundle()?;
        let key = decrypt_sealed_master_key(passphrase, &bundle)?;
        vault.unseal_with_master_key(key);
        Ok(self.status(vault))
    }

    pub fn seal_live(&self, vault: &Vault) -> Result<KeystoreStatus, VaultError> {
        if !self.sealed_path().is_file() {
            return Err(VaultError::Crypto(
                "enable Sealed Boot before manually sealing the vault".into(),
            ));
        }
        vault.seal_vault();
        Ok(self.status(vault))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "klyro-vault-ks-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sealed_boot_lifecycle_and_permissions() {
        let dir = temp_dir("sealed-boot");
        let ks = MasterKeyStore::new(&dir);

        let (vault, subkey) = ks.load_on_boot(false).unwrap();
        assert!(!vault.is_sealed());
        assert!(subkey.is_some());
        assert!(ks.plaintext_path().is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(ks.plaintext_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let sealed_secret = vault.seal("db/orders", b"pg-secret-pw").unwrap();
        assert!(ks.seal_live(&vault).is_err());

        let st = ks.enable_sealed_boot(&vault, "correct-horse-1").unwrap();
        assert!(st.sealed_boot);
        assert_eq!(st.backend, KeyBackend::SealedBoot);
        assert!(!st.sealed);
        assert!(!ks.plaintext_path().exists());
        assert!(ks.sealed_path().is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(ks.sealed_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Reboot simulation: starts sealed with no session subkey.
        let (reloaded, subkey2) = ks.load_on_boot(false).unwrap();
        assert!(reloaded.is_sealed());
        assert!(subkey2.is_none());
        assert!(matches!(
            reloaded.unseal("db/orders", &sealed_secret),
            Err(VaultError::Sealed)
        ));

        // Wrong passphrase rejected.
        assert!(matches!(
            ks.unseal_from_sealed_file(&reloaded, "wrong-pass"),
            Err(VaultError::AuthFailed)
        ));
        assert!(reloaded.is_sealed());

        // Right passphrase unlocks and decrypts existing secret.
        let st_unsealed = ks
            .unseal_from_sealed_file(&reloaded, "correct-horse-1")
            .unwrap();
        assert!(!st_unsealed.sealed);
        assert_eq!(
            reloaded.unseal("db/orders", &sealed_secret).unwrap(),
            b"pg-secret-pw"
        );

        // Rotate passphrase.
        ks.change_sealed_boot_passphrase(&reloaded, "correct-horse-1", "new-strong-pass-2")
            .unwrap();
        ks.seal_live(&reloaded).unwrap();
        assert!(reloaded.is_sealed());
        assert!(ks.unseal_from_sealed_file(&reloaded, "correct-horse-1").is_err());
        ks.unseal_from_sealed_file(&reloaded, "new-strong-pass-2")
            .unwrap();

        // Disable Sealed Boot restores unsealed key file and removes sealed bundle.
        let st_off = ks
            .disable_sealed_boot(&reloaded, "new-strong-pass-2", false)
            .unwrap();
        assert!(!st_off.sealed_boot);
        assert_eq!(st_off.backend, KeyBackend::PlaintextFile);
        assert!(!ks.sealed_path().exists());
        assert!(ks.plaintext_path().is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
