//! User settings in one `config.toml`. The system-proxy snapshot stays in its
//! own file: a failed write while restoring the proxy must not take the port
//! and rules with it.

#[allow(unused_imports)]
pub use crate::config_shortcuts::*;
pub use zniff_core::config::*;

mod io;
mod raw;
mod types;

pub use self::io::*;
pub use self::types::*;

#[cfg(test)]
mod tests;
