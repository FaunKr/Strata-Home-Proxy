//! The download connections: the web UI's setting reaches the PC service
//! with `POST /downloads` whenever its status reports another number.

use std::sync::atomic::{AtomicBool, Ordering};

use strata_pc_protocol::PcStatus;

use crate::{agent::AgentClient, state::AppState};

/// What the proxy knows of the PC service's download connections.
#[derive(Default)]
pub struct Downloads {
    /// The last status lacked them: the PC service is older than the
    /// setting.
    unreported: AtomicBool,
}

impl Downloads {
    /// The PC service that answered last is too old for the setting.
    pub fn unreported(&self) -> bool {
        self.unreported.load(Ordering::SeqCst)
    }
}

/// Sends the setting when the status reports another number; nothing to a
/// PC service that reports none.
pub async fn note_status(state: &AppState, agent: &AgentClient, status: &PcStatus) {
    state
        .downloads
        .unreported
        .store(status.download_connections.is_none(), Ordering::SeqCst);
    let wanted = state.cfg().download_connections;
    let Some(reported) = status.download_connections else {
        return;
    };
    if reported == wanted {
        return;
    }
    if let Err(e) = agent.set_download_connections(wanted).await {
        tracing::warn!("Download connections not sent to the PC service: {e}");
    }
}
