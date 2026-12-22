//! Guest chat transport for the TikTools LIVE provider protocol.
#![forbid(unsafe_code)]
mod directory;
mod emotes;
mod irc;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use std::{io, time::Duration};
use tiktools_provider_sdk::{
    api::{
        live::{
            Capabilities, ChannelInput, LiveEventInput, LivePayload, PlatformIngestMessage,
            SessionState, ViewerInput,
        },
        ProviderError,
    },
    serve, Session,
};

const ID: &str = "org.remakelive.twitch";
const URL: &str = "wss://irc-ws.chat.twitch.tv:443";

#[tokio::main(flavor = "current_thread")]
pub async fn run() -> io::Result<()> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    serve(ID, async |mut session, request| {
        if let tiktools_provider_sdk::Request::Browse {
            session_cookie,
            keyword,
            offset,
        } = request
        {
            let result = directory::browse(&session_cookie, &keyword, offset).await;
            return session
                .send(tiktools_provider_sdk::Frame::Rooms { result })
                .await;
        }
        session.subscribe(request, subscribe).await
    })
    .await
}

async fn subscribe(
    session: &mut Session,
    stream: String,
    requested: String,
) -> Result<(), ProviderError> {
    subscribe_at(session, stream, requested, URL).await
}

async fn subscribe_at(
    session: &mut Session,
    stream: String,
    requested: String,
    url: &str,
) -> Result<(), ProviderError> {
    let channel = requested
        .trim_start_matches(['#', '@'])
        .to_ascii_lowercase();
    if !valid_login(&channel) {
        return Err(ProviderError::Task("Invalid Twitch channel".into()));
    }
    let mut room = None;
    for attempt in 0..=5 {
        let error =
            match session_with_url(&channel, &requested, &stream, session, &mut room, url).await {
                Ok(()) => return Ok(()),
                Err(error) => error,
            };
        if error.code != "transport" || attempt == 5 || room.is_none() {
            return Err(ProviderError::Transport(error.message));
        }
        let delay = (2_000_u64 << attempt).min(60_000);
        session
            .ingest(vec![PlatformIngestMessage::SessionState {
                stream: stream.clone(),
                state: SessionState::Reconnecting,
                reconnect_attempt: attempt + 1,
                retry_after_ms: Some(delay),
                error: None,
            }])
            .await
            .map_err(|_| ProviderError::Task("Host disconnected".into()))?;
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    unreachable!()
}

async fn push(session: &mut Session, message: PlatformIngestMessage) -> Result<(), TwitchError> {
    session
        .ingest(vec![message])
        .await
        .map_err(|_| TwitchError::new("host", "Host disconnected"))
}
#[derive(Debug)]
struct TwitchError {
    code: String,
    message: String,
}

impl TwitchError {
    fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

fn anonymous_login() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let suffix = now
        .as_secs()
        .wrapping_mul(1_000_000_000)
        .wrapping_add(u64::from(now.subsec_nanos()))
        .wrapping_add(u64::from(std::process::id()))
        % 10_000_000_000_000_000;
    format!("justinfan{suffix:016}")
}

// This reference intentionally uses Twitch's legacy anonymous `justinfan` login.
// Production providers should replace it with authenticated IRC or EventSub.
fn registration_commands(channel: &str, nick: &str) -> [String; 3] {
    [
        "CAP REQ :twitch.tv/tags twitch.tv/commands\r\n".to_owned(),
        format!("NICK {nick}\r\n"),
        format!("JOIN #{channel}\r\n"),
    ]
}

async fn session_with_url(
    channel: &str,
    requested: &str,
    stream: &str,
    queue: &mut Session,
    previous: &mut Option<String>,
    url: &str,
) -> Result<(), TwitchError> {
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(1024 * 1024))
        .max_frame_size(Some(1024 * 1024));
    let (mut socket, _) = tokio::time::timeout(
        Duration::from_secs(20),
        tokio_tungstenite::connect_async_with_config(url, Some(config), false),
    )
    .await
    .map_err(|_| TwitchError::new("transport", "Twitch connection timed out"))?
    .map_err(|_| TwitchError::new("transport", "Could not connect to Twitch chat"))?;
    for command in registration_commands(channel, &anonymous_login()) {
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                command.into(),
            ))
            .await
            .map_err(|_| TwitchError::new("transport", "Twitch registration could not be sent"))?;
    }
    let mut ready = false;
    loop {
        let next = tokio::select! {
            biased;

            result = tokio::time::timeout(Duration::from_secs(300), socket.next()) => result.map_err(|_| TwitchError::new("transport", "Twitch chat heartbeat timed out"))?,
        };
        let message = next
            .ok_or_else(|| TwitchError::new("transport", "Twitch closed the chat connection"))?
            .map_err(|_| TwitchError::new("transport", "Twitch chat connection interrupted"))?;
        let text = match message {
            tokio_tungstenite::tungstenite::Message::Text(text) => text,
            tokio_tungstenite::tungstenite::Message::Ping(bytes) => {
                socket
                    .send(tokio_tungstenite::tungstenite::Message::Pong(bytes))
                    .await
                    .map_err(|_| {
                        TwitchError::new("transport", "Could not acknowledge Twitch heartbeat")
                    })?;
                continue;
            }
            tokio_tungstenite::tungstenite::Message::Close(_) => {
                return Err(TwitchError::new(
                    "transport",
                    "Twitch closed the chat connection",
                ));
            }
            _ => continue,
        };
        for line in text.split('\n').filter(|line| !line.is_empty()) {
            let Some(message) = irc::parse(line) else {
                if !ready {
                    continue;
                }
                push(
                    queue,
                    PlatformIngestMessage::Gap {
                        stream: stream.into(),
                        lost: 1,
                    },
                )
                .await?;
                continue;
            };
            if message.command == "PING" {
                socket
                    .send(tokio_tungstenite::tungstenite::Message::Text(
                        format!("PONG :{}\r\n", message.trailing.unwrap_or("tmi.twitch.tv")).into(),
                    ))
                    .await
                    .map_err(|_| {
                        TwitchError::new("transport", "Could not acknowledge Twitch heartbeat")
                    })?;
                continue;
            }
            if message.command == "RECONNECT" {
                return Err(TwitchError::new(
                    "transport",
                    "Twitch requested reconnection",
                ));
            }
            if message.target != Some(format!("#{channel}").as_str()) {
                continue;
            }
            if message.command == "ROOMSTATE" {
                if ready {
                    continue;
                }
                let room = message
                    .tags
                    .get("room-id")
                    .filter(|room| !room.is_empty())
                    .ok_or_else(|| {
                        TwitchError::new("invalid_response", "Twitch did not verify the channel ID")
                    })?;
                if let Some(prior) = previous.as_ref() {
                    if prior != room {
                        return Err(TwitchError::new("identity", "Twitch room changed"));
                    }
                    push(
                        queue,
                        PlatformIngestMessage::SessionState {
                            stream: stream.into(),
                            state: SessionState::Connected,
                            reconnect_attempt: 0,
                            retry_after_ms: None,
                            error: None,
                        },
                    )
                    .await?;
                    ready = true;
                    continue;
                }
                *previous = Some(room.clone());
                push(
                    queue,
                    PlatformIngestMessage::SessionStart {
                        stream: stream.into(),
                        channel: ChannelInput {
                            id: requested.into(),
                            handle: channel.to_owned(),
                            room_id: room.clone(),
                        },
                        capabilities: Capabilities {
                            chat: true,
                            discovery: true,
                            subscriptions: true,
                            gifts: true,
                            ..Default::default()
                        },
                    },
                )
                .await?;
                ready = true;
                continue;
            }
            if !ready {
                continue;
            }
            if let Some((user, payload, extensions)) = normalize(&message) {
                let occurred_at = message
                    .tags
                    .get("tmi-sent-ts")
                    .and_then(|value| value.parse().ok());
                if let Some(bits) = message
                    .tags
                    .get("bits")
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|bits| *bits > 0)
                {
                    push(
                        queue,
                        event_message(
                            stream,
                            message
                                .tags
                                .get("id")
                                .filter(|id| !id.is_empty())
                                .map(|id| format!("bits:{id}")),
                            occurred_at,
                            user.clone(),
                            LivePayload::Gift {
                                id: "bits".into(),
                                name: "Bits".into(),
                                count: 1,
                                unit: "twitch_bits".into(),
                                amount: bits.to_string(),
                            },
                            extensions.clone(),
                        ),
                    )
                    .await?;
                }
                push(
                    queue,
                    event_message(
                        stream,
                        message.tags.get("id").filter(|id| !id.is_empty()).cloned(),
                        occurred_at,
                        user,
                        payload,
                        extensions,
                    ),
                )
                .await?;
            }
        }
    }
}

fn event_message(
    stream: &str,
    source_event_id: Option<String>,
    occurred_at: Option<u64>,
    user: ViewerInput,
    payload: LivePayload,
    mut extensions: Map<String, Value>,
) -> PlatformIngestMessage {
    // A cheer also produces a Gift without a comment to index.
    if !matches!(payload, LivePayload::Chat { .. }) {
        extensions.remove("chatEmotes");
    }
    PlatformIngestMessage::Event {
        stream: stream.into(),
        event: Box::new(LiveEventInput {
            source_event_id,
            occurred_at,
            is_history: false,
            user: Some(user),
            payload,
            extensions,
        }),
    }
}

fn normalize(message: &irc::Message<'_>) -> Option<(ViewerInput, LivePayload, Map<String, Value>)> {
    let id = message.tags.get("user-id").filter(|id| !id.is_empty())?;
    let handle = message
        .prefix
        .and_then(|prefix| prefix.split('!').next())
        .unwrap_or("");
    let user = ViewerInput {
        id: id.clone(),
        handle: handle.into(),
        display_name: message
            .tags
            .get("display-name")
            .cloned()
            .unwrap_or_else(|| handle.into()),
        avatar_url: None,
    };
    let mut extensions = Map::new();
    extensions.insert(
        "twitch".into(),
        json!({
            "badges":message.tags.get("badges"),
            "emotes":message.tags.get("emotes"),
            "color":message.tags.get("color"),
            "bits":message.tags.get("bits"),
        }),
    );
    let payload = match message.command {
        "PRIVMSG" => {
            let comment = message.trailing.unwrap_or("");
            if let Some(tag) = message.tags.get("emotes") {
                let items = emotes::occurrences(comment, tag);
                if !items.is_empty() {
                    extensions.insert("chatEmotes".into(), Value::Array(items));
                }
            }
            LivePayload::Chat {
                comment: comment.into(),
            }
        }
        "USERNOTICE" => match message.tags.get("msg-id").map(String::as_str) {
            Some("sub" | "resub" | "subgift" | "anonsubgift") => LivePayload::Subscription {
                tier: message.tags.get("msg-param-sub-plan").cloned(),
                months: message
                    .tags
                    .get("msg-param-cumulative-months")
                    .and_then(|value| value.parse().ok()),
                gifted: matches!(
                    message.tags.get("msg-id").map(String::as_str),
                    Some("subgift" | "anonsubgift")
                ),
            },
            _ => return None,
        },
        _ => return None,
    };
    Some((user, payload, extensions))
}

fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 25
        && login
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emotes_preserve_original_text_and_wire_tags() {
        let msg = irc::parse("@user-id=42;emotes=25:2-6 :a!a@host PRIVMSG #test :🎵 Kappa Kappa")
            .unwrap();
        let (_, payload, ext) = normalize(&msg).unwrap();
        assert!(matches!(payload, LivePayload::Chat { comment } if comment == "🎵 Kappa Kappa"));
        assert_eq!(ext["twitch"]["emotes"], "25:2-6");
        assert_eq!(ext["chatEmotes"].as_array().unwrap().len(), 1);
        assert_eq!(ext["chatEmotes"][0]["index"], 3);
    }

    #[test]
    fn bits_keep_raw_tags_but_only_chat_has_occurrences() {
        let msg =
            irc::parse("@user-id=42;bits=5;emotes=25:0-4 :a!a@host PRIVMSG #test :Kappa").unwrap();
        let (user, chat, ext) = normalize(&msg).unwrap();
        let gift = LivePayload::Gift {
            id: "bits".into(),
            name: "Bits".into(),
            count: 1,
            unit: "twitch_bits".into(),
            amount: "5".into(),
        };
        for (payload, expected) in [(gift, false), (chat, true)] {
            let PlatformIngestMessage::Event { event, .. } =
                event_message("demo", None, None, user.clone(), payload, ext.clone())
            else {
                panic!("expected live event")
            };
            assert_eq!(event.extensions.contains_key("chatEmotes"), expected);
            assert_eq!(event.extensions["twitch"]["bits"], "5");
        }
    }

    #[test]
    fn chat_preserves_viewer_and_message() {
        let msg =
            irc::parse("@user-id=42;display-name=Alice :alice!alice@host PRIVMSG #test :hello")
                .unwrap();
        let (viewer, payload, _) = normalize(&msg).unwrap();
        assert_eq!(viewer.id, "42");
        assert_eq!(viewer.handle, "alice");
        assert!(matches!(payload, LivePayload::Chat { comment } if comment == "hello"));
    }

    #[test]
    fn channel_names_cannot_inject_irc_commands() {
        assert!(valid_login("test_123"));
        assert!(!valid_login("room\r\nJOIN #other"));
        assert!(!valid_login(""));
    }

    #[test]
    fn package_and_handshake_have_same_identity() {
        let manifest: Value = serde_json::from_str(include_str!("../provider.json")).unwrap();
        assert_eq!(manifest["id"], ID);
        assert_eq!(
            manifest["protocol"],
            tiktools_provider_sdk::api::frame::PROTOCOL
        );
    }
}

#[cfg(test)]
mod loopback;
