//! What Sharecrab asks of the system it runs on: one folder for each system, with the same modules
//! in it. The rest of the program names no system; it uses the modules by their own names
//! (`crate::native`, `crate::capture`; see main.rs).

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use self::linux::*;
