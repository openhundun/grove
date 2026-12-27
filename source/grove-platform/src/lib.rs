//! Native process, path, shell, and UI conventions.
use std::ffi::OsString;
use std::path::PathBuf;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "macos")]
mod process;
#[cfg(target_os = "macos")]
pub use process::{process_cwd, process_name};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
compile_error!("Grove currently supports macOS and Windows only; implement a native platform module before enabling another target.");

/// Launch settings only; a session's cwd does not restrict later shell commands.
pub struct ShellLaunch {
    pub program: OsString,
    pub argument_list: Vec<OsString>,
    pub cwd: PathBuf,
}
