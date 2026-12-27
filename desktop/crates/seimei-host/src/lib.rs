//! Shared headless desktop daemon: ECDSA P-256 device pairing, computer-plugin link, screen/input ops, and push WS.

pub mod device;
pub mod input;
pub mod link;
pub mod notify;
pub mod run;
pub mod screen;
#[cfg(target_os = "linux")]
pub mod uinput;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

use device::Session;

/// Callbacks that the host daemon (`link` and `notify`) needs from whichever desktop shell owns it.
pub trait Host: Send + Sync + 'static {
    fn brand(&self) -> String;
    fn set_status(&self, text: &str);
    fn notify(&self, title: &str, body: &str);
    fn forget(self: &Arc<Self>, session: &Arc<Session>, note: &str);
    fn linked(&self, tx: UnboundedSender<String>);
    fn unlink(&self, tx: &UnboundedSender<String>);
    fn answer(&self, op: &str, args: &Value, open: &AtomicBool) -> Result<Value, String>;
    fn halt(&self);
}
