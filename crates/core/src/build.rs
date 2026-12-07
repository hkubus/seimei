//! Build metadata exposed to native clients so they can detect when the server is ahead of an installed build.

/// Short git commit hash embedded at compile time, or `"unknown"` without git or env metadata.
pub const BUILD_COMMIT: &str = env!("SEIMEI_BUILD_COMMIT");

/// Monotonic client wire/UI protocol level; bump when iOS wire or UI changes land.
pub const CLIENT_PROTOCOL: u32 = 2;
