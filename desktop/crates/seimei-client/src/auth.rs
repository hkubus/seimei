//! Authentication modes for talking to a seimei server: none (--dev) or a password cookie.

use std::sync::{Arc, RwLock};

#[derive(Clone)]
pub enum AuthMode {
    /// Unauthenticated server (for example `seimei --dev` QA server).
    None,
    /// Browser-style password session cookie (`seimei=...` or `__Host-seimei=...`).
    Cookie(Arc<RwLock<Option<String>>>),
}

impl AuthMode {
    pub fn none() -> Self {
        AuthMode::None
    }

    pub fn cookie(pair: String) -> Self {
        AuthMode::Cookie(Arc::new(RwLock::new(Some(pair))))
    }

    /// Returns the stored session cookie pair (`name=value`), if any.
    pub fn cookie_value(&self) -> Option<String> {
        match self {
            AuthMode::None => None,
            AuthMode::Cookie(lock) => lock.read().unwrap().clone(),
        }
    }

    /// Resolves the HTTP `Cookie` header for a request.
    pub fn auth_header(&self) -> Option<(&'static str, String)> {
        self.cookie_value().map(|c| ("Cookie", c))
    }
}
