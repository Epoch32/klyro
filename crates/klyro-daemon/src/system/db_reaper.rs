//! Periodic reaper for ephemeral TTL-scoped managed database branches.

use crate::service::ControlService;
use klyro_db::{load_registry, runtime::teardown_db, save_registry};
use klyro_host_ops::now_unix_ms;
use klyro_raft::StateCommand;
use std::time::Duration;

pub fn spawn_db_branch_reaper(svc: ControlService) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let now = now_unix_ms();
            let reg = load_registry(&svc.data_dir);
            let expired: Vec<_> = reg
                .iter()
                .filter(|r| r.expires_at_ms.is_some_and(|exp| exp <= now))
                .cloned()
                .collect();
            if expired.is_empty() {
                continue;
            }
            for rec in &expired {
                teardown_db(&svc.data_dir, rec, true).await;
                let _ = svc
                    .raft
                    .commit(StateCommand::DeleteSecret {
                        path: rec.vault_secret_path.clone(),
                    })
                    .await;
                svc.tasks.record_instant(
                    "db.branch.expire",
                    format!("Expired DB branch '{}'", rec.id),
                    &rec.id,
                    true,
                    "TTL elapsed — branch stopped, data purged, Vault secret deleted",
                );
            }
            let expired_ids: std::collections::BTreeSet<_> =
                expired.iter().map(|r| r.id.as_str()).collect();
            let remaining: Vec<_> = load_registry(&svc.data_dir)
                .into_iter()
                .filter(|r| !expired_ids.contains(r.id.as_str()))
                .collect();
            let _ = save_registry(&svc.data_dir, &remaining);
            svc.tasks.notify_state_changed("databases");
        }
    });
}
