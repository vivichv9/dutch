//! Cross-platform sandbox abstraction with a macOS Seatbelt backend.
//!
//! The MVP implements Apple Seatbelt through `/usr/bin/sandbox-exec`. Linux and
//! Windows backends are Post-MVP and return [`SandboxError::UnsupportedPlatform`].

#![cfg_attr(test, allow(clippy::todo))]

mod backend;
mod error;
mod macos;
mod profile;

pub use backend::{SandboxBackend, SandboxedCommand};
pub use error::SandboxError;
pub use macos::MacOsSeatbeltSandbox;
pub use profile::SandboxProfile;
