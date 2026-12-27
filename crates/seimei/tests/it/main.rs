//! seimei's integration tests, one binary (desktop.rs stays apart: it has its own main).

#[path = "../../../core/tests/it/env.rs"]
mod env;
#[path = "../../../core/tests/it/live.rs"]
mod live;
#[path = "../../../core/tests/it/shikigami.rs"]
mod shikigami;

mod access;
mod acp_tools;
mod asks;
mod browser_host;
mod compact_and_quick;
mod dispatcher;
mod dispatcher_acp;
mod dispatcher_codex;
mod export;
mod fake_queue;
mod interim;
mod live_acp;
mod live_dispatcher;
mod orch_tools;
mod peers;
mod plugin;
mod plugin_ws;
mod relay;
mod search;
mod secrets;
mod seimei_tools;
mod setup;
mod share;
mod steer;
mod swarm_http;
mod swarms;
mod threads;
mod update;
mod voice;
mod voice_direct;
mod watch_cards;
