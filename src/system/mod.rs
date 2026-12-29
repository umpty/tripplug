//! The devices of this computer, through the system: sysfs and the kernel's notices on
//! Linux, and `IOKit` and the device manager through `nusb` on macOS and Windows.
//!
//! This is the thin part that needs a real machine. What it returns is decided on in the
//! rest of the program, which is tested with scripted sources.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod netlink;
#[cfg(not(target_os = "linux"))]
mod other;
#[cfg(target_os = "linux")]
mod uevent;

#[cfg(target_os = "linux")]
pub use linux::{System, caveat, list};
#[cfg(not(target_os = "linux"))]
pub use other::{System, caveat, list};
