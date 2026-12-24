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

/// Why there are no hotkeys, and the commands to bind keys to instead, each with what it does.
pub type KeyCommands = (&'static str, &'static [(&'static str, &'static str)]);

#[cfg(test)]
mod parity;
