//! Nothing leaves a virtax machine until what it wrote before is in the pool.
pub mod virtax;

#[cfg(target_os = "linux")]
pub mod check;
#[cfg(target_os = "linux")]
pub mod files;
#[cfg(target_os = "linux")]
pub mod keep;
#[cfg(target_os = "linux")]
pub mod kernel;
#[cfg(target_os = "linux")]
pub mod mend;
#[cfg(target_os = "linux")]
pub mod order;
#[cfg(target_os = "linux")]
pub mod systemd;
