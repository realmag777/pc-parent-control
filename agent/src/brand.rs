//! Every user-visible or system-visible name in one place, so the product can be
//! renamed by editing this file only.

pub const PRODUCT: &str = "Blocker";
pub const SERVICE_NAME: &str = "BlockerAgent";
pub const SERVICE_DISPLAY: &str = "Blocker parental control";
pub const SERVICE_DESCRIPTION: &str = "Parental screen-time control: schedule, daily limit and lock screen.";
pub const EXE_NAME: &str = "blocker.exe";
/// Under %ProgramFiles% (admin-only by default).
pub const INSTALL_SUBDIR: &str = "Blocker";
/// Under %ProgramData% (we lock its ACL down at install).
pub const DATA_SUBDIR: &str = "Blocker";
pub const GUARDIAN_TASK: &str = "Blocker Guardian";
pub const EVENT_SOURCE: &str = "Blocker";
pub const PIPE_PREFIX: &str = r"\\.\pipe\Blocker-";
pub const DPAPI_ENTROPY_PREFIX: &str = "Blocker-";
