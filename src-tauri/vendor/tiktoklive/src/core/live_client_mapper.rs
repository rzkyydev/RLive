use crate::core::live_client::TikTokLiveClient;
use crate::generated::messages::webcast::WebcastResponse;

#[derive(Clone)]
pub struct TikTokLiveMessageMapper {}

impl TikTokLiveMessageMapper {
    /// RLIVE PATCH: no longer publishes `OnWebsocketResponse` (it cloned every frame) and the
    /// debug `dupa` helper that printed to stdout was removed.
    pub fn handle_webcast_response(&self, webcast_response: WebcastResponse, client: &TikTokLiveClient) {
        for message in &webcast_response.messages {
            self.handle_single_message(message.clone(), client);
        }
    }
}
