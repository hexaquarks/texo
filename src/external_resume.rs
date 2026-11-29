use std::sync::atomic::AtomicBool;

use anyhow::Result;

use crate::file_permissions::FilePermission;

pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_FILTER_BYTES: usize = 128;

#[cfg(unix)]
const MAX_MATCHES: usize = 40;

pub trait ExternalAccess: Send {
    fn authorize(&self, scope: &FilePermission, cancelled: &AtomicBool) -> Result<()>;
    /// Recheck the pinned object after authorization and before saving any new grant.
    fn authorize_checked(
        &self,
        scope: &FilePermission,
        cancelled: &AtomicBool,
        verify_target: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.authorize(scope, cancelled)?;
        verify_target()
    }

    fn check_active(&self, cancelled: &AtomicBool) -> Result<()>;

    /// Reject external paths before the tool inspects their existence or type.
    fn check_outside_path(&self, cancelled: &AtomicBool) -> Result<()> {
        self.check_active(cancelled)
    }
}

#[cfg(unix)]
#[path = "external_resume_unix.rs"]
mod unix;

#[cfg(unix)]
pub(crate) use unix::{read_source, search};

#[cfg(not(unix))]
pub(crate) fn search(
    _: &std::path::Path,
    _: &str,
    _: &str,
    _: &dyn ExternalAccess,
    _: &AtomicBool,
) -> Result<serde_json::Value> {
    anyhow::bail!("File search is unavailable on this platform")
}

#[cfg(not(unix))]
pub(crate) fn read_source(
    _: &std::path::Path,
    _: &str,
    _: &dyn ExternalAccess,
    _: &AtomicBool,
) -> Result<String> {
    anyhow::bail!("File import is unavailable on this platform")
}

#[cfg(all(test, unix))]
#[path = "external_resume_tests.rs"]
mod tests;
