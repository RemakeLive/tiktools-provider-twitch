# Twitch LIVE provider for TikTools

Standalone guest chat provider using the [shared LIVE SDK](https://github.com/RemakeLive/tiktools-provider-sdk). It reads Twitch IRC over TLS WebSockets and maps messages, Bits and subscriptions to host events. It does not require a TikTok provider or a plugin runtime.

## Local development

Run `cargo test --locked` and `cargo build --locked`. Copy provider.json next to target/debug/tiktools-provider-twitch (with .exe on Windows), then run `tiktools provider link /absolute/path/to/target/debug`. A link trusts local executable changes. Use Connections to connect by Twitch channel name.

The anonymous IRC transport is experimental and may stop working. It has no write or moderation access. The host starts one process per stream and owns storage, automations and analytics. This implementation adapts the MIT-licensed Twitch reference plugin from TikTools-app.

### Guest directory

A protocol v1 Browse request with an empty session cookie reads the public
directory at [TwitchTracker](https://twitchtracker.com/channels/live). The optional keyword filters that page by channel
or title. This is a snapshot of public listings, not an exhaustive search.
The page can change format or become unavailable. No browser cookie or API
key is needed. Manual chat entry remains available independently.

With a compatible running TikTools host and this provider linked, use
`tiktools --json provider channels org.remakelive.twitch`. Choose a
`uniqueId` and connect explicitly. Directory identifiers are hints only.
The live transport supplies the authoritative chat room.
