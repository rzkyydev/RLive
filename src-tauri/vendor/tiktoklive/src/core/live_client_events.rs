use crate::core::live_client::TikTokLiveClient;
use crate::generated::events::TikTokLiveEvent;

use std::sync::Arc;

/// RLIVE PATCH: was a plain `fn` pointer, which cannot capture state.
pub type TikTokEventHandler = Arc<dyn Fn(&TikTokLiveClient, &TikTokLiveEvent) + Send + Sync>;

#[derive(Clone)]
pub struct TikTokLiveEventObserver {
    pub events: Vec<TikTokEventHandler>,
}

impl TikTokLiveEventObserver {
    pub fn new() -> Self {
        TikTokLiveEventObserver { events: vec![] }
    }

    pub fn subscribe(&mut self, handler: TikTokEventHandler) {
        self.events.push(handler);
    }

    pub fn publish(&self, client: &TikTokLiveClient, event: TikTokLiveEvent) {
        for handler in &self.events {
            (handler.as_ref())(client, &event);
        }
    }
}
