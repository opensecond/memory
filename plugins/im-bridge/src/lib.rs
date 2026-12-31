//! `opensecond-memory-plugin-im-bridge`: Optional thin IM bot bridge for standalone enterprise
//! memory deployments (Slack, Teams, Telegram, Feishu/Lark, Discord).

use opensecond_memory_sdk::enterprise::Principal;
use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// Supported IM platforms for standalone Space Q&A bots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImPlatform {
    /// Slack Events API / Socket Mode.
    Slack,
    /// Microsoft Teams Bot Framework.
    Teams,
    /// Telegram Bot Webhook.
    Telegram,
    /// Feishu / Lark Bot Event Subscription.
    FeishuLark,
    /// Discord Interactions Webhook.
    Discord,
}

impl ImPlatform {
    /// Returns canonical lowercase platform slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Slack => "slack",
            Self::Teams => "teams",
            Self::Telegram => "telegram",
            Self::FeishuLark => "feishu_lark",
            Self::Discord => "discord",
        }
    }
}

/// Controls whether conversation state keys on thread ID or sender user ID.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImSessionMode {
    /// Isolated per IM thread (recommended for shared channels).
    #[default]
    Thread,
    /// Persistent per IM user across threads.
    User,
}

/// Normalized inbound IM message ready to route into grounded Space Q&A.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundImMessage {
    /// IM platform.
    pub platform: ImPlatform,
    /// Workspace owning the IM channel binding.
    pub workspace_id: String,
    /// Target Space configured for this channel.
    pub space: String,
    /// Platform-scoped sender ID.
    pub sender_id: String,
    /// Channel or room ID.
    pub channel_id: String,
    /// Thread identifier.
    pub thread_id: String,
    /// User's message text (with bot `@mention` stripped).
    pub text: String,
}

impl InboundImMessage {
    /// Converts the sender into a strictly isolated [`Principal::ImUser`].
    #[must_use]
    pub fn principal(&self) -> Principal {
        Principal::ImUser {
            platform: self.platform.as_str().to_owned(),
            external_id: self.sender_id.clone(),
            workspace_id: self.workspace_id.clone(),
        }
    }

    /// Computes the deterministic session key according to `mode`.
    #[must_use]
    pub fn session_key(&self, mode: ImSessionMode) -> String {
        match mode {
            ImSessionMode::Thread => format!(
                "im:{}:{}:{}:{}",
                self.workspace_id,
                self.platform.as_str(),
                self.channel_id,
                self.thread_id
            ),
            ImSessionMode::User => format!(
                "im:{}:{}:user:{}",
                self.workspace_id,
                self.platform.as_str(),
                self.sender_id
            ),
        }
    }
}

/// Plug-and-play plugin descriptor for optional standalone IM bot bridging.
#[derive(Debug, Clone, Default)]
pub struct ImBridgePlugin;

impl MemoryPlugin for ImBridgePlugin {
    fn id(&self) -> &'static str {
        "im_bridge"
    }

    fn description(&self) -> &'static str {
        "Optional standalone IM bot bridge (Slack, Teams, Telegram, Feishu/Lark, Discord) for Space Q&A"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_im_message_to_isolated_principal_and_session_key() {
        let msg = InboundImMessage {
            platform: ImPlatform::Slack,
            workspace_id: "ws-1".into(),
            space: "support".into(),
            sender_id: "U123".into(),
            channel_id: "C999".into(),
            thread_id: "1735689600.001".into(),
            text: "What is our SLA?".into(),
        };
        assert_eq!(msg.principal().storage_id(), "im:ws-1:slack:U123");
        assert!(msg.session_key(ImSessionMode::Thread).contains("C999"));
        assert!(msg.session_key(ImSessionMode::User).contains("user:U123"));
    }
}
