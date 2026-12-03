//! Every user-visible or system-visible name in one place, so the product can be
//! renamed by editing this file only.

pub const PRODUCT: &str = "PC Parent Control";
pub const SERVICE_NAME: &str = "PCParentControl";
pub const SERVICE_DISPLAY: &str = "PC Parent Control";
pub const SERVICE_DESCRIPTION: &str = "Parental screen-time control: schedule, daily limit and lock screen.";
pub const EXE_NAME: &str = "pc-parent-control.exe";
/// Under %ProgramFiles% (admin-only by default).
pub const INSTALL_SUBDIR: &str = "PC Parent Control";
/// Under %ProgramData% (we lock its ACL down at install).
pub const DATA_SUBDIR: &str = "PC Parent Control";
pub const GUARDIAN_TASK: &str = "PC Parent Control Guardian";
pub const EVENT_SOURCE: &str = "PC Parent Control";
pub const PIPE_PREFIX: &str = r"\\.\pipe\PCParentControl-";
pub const DPAPI_ENTROPY_PREFIX: &str = "PCParentControl-";
/// Windows Firewall rule that turns the internet off for the child's account.
pub const FIREWALL_RULE: &str = "PC Parent Control: internet off for the child";
/// Prefix of our environment variables (PCPC_CHILD_PASSWORD, PCPC_ASSUME_ADMIN).
pub const ENV_PREFIX: &str = "PCPC_";
