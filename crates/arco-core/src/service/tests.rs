mod accounts;
mod catalogue;
mod preferences;
mod reviews;
mod visibility;

use super::option_cache::CACHED_OPTIONS;
use super::*;
use serde_json::json;

struct StubUpdater;

impl UpdateDriver for StubUpdater {
    fn check(&self) -> crate::updater::UpdateFuture<'_, UpdateCheckResult> {
        Box::pin(async {
            Ok(UpdateCheckResult {
                current_version: "0.3.0".into(),
                latest_version: Some("0.3.1".into()),
                available: true,
                can_auto_install: true,
                release_url: None,
                notes: None,
                published_at: None,
            })
        })
    }

    fn install(
        &self,
        _publish: Arc<dyn Fn(ServerEvent) + Send + Sync>,
    ) -> crate::updater::UpdateFuture<'_, UpdateInstallResult> {
        Box::pin(async {
            Ok(UpdateInstallResult {
                restarting: true,
                opened_external: false,
            })
        })
    }
}
