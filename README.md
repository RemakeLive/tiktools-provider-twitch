# Twitch LIVE provider for TikTools

Standalone guest chat provider using the [shared LIVE SDK](https://github.com/RemakeLive/tiktools-provider-sdk). It reads Twitch IRC over TLS WebSockets and maps messages, Bits and subscriptions to host events. It does not require a TikTok provider or a plugin runtime.

## Local development

Run `cargo test --locked` and `cargo build --locked`. Copy provider.json next to target/debug/tiktools-provider-twitch (with .exe on Windows), then run `tiktools provider link /absolute/path/to/target/debug`. A link trusts local executable changes. Use Connections to connect by Twitch channel name.

The anonymous IRC transport is experimental and may stop working. It has no write or moderation access. The host starts one process per stream and owns storage, automations and analytics. This implementation adapts the MIT-licensed Twitch reference plugin from TikTools-app.
