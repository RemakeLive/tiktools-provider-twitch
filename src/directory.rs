use std::time::Duration;
use tiktools_provider_sdk::api::discovery::{
    DiscoveryFailure, DiscoveryFailureKind as Kind, LiveRoom,
};

fn failure(kind: Kind) -> DiscoveryFailure {
    DiscoveryFailure {
        kind,
        message: "Unable to load the public live directory".into(),
    }
}

fn check_status(status: u16) -> Result<(), DiscoveryFailure> {
    match status {
        200 => Ok(()),
        429 => Err(failure(Kind::RateLimited)),
        _ => Err(failure(Kind::Refused)),
    }
}

#[test]
fn guest_directory_denials_never_request_credentials() {
    for status in [401, 403] {
        assert!(matches!(
            check_status(status).unwrap_err().kind,
            Kind::Refused
        ));
    }
    assert!(matches!(
        check_status(429).unwrap_err().kind,
        Kind::RateLimited
    ));
    assert!(check_status(200).is_ok());
}

pub(super) async fn browse(
    cookie: &str,
    keyword: &str,
    offset: usize,
) -> Result<Vec<LiveRoom>, DiscoveryFailure> {
    if !cookie.is_empty() || keyword.len() > 256 {
        return Err(failure(Kind::Refused));
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("TikTools/1.0 (+https://github.com/RemakeLive/TikTools-app)")
        .timeout(Duration::from_secs(7))
        .build()
        .map_err(|_| failure(Kind::Transport))?;
    let mut response = client
        .get(URL)
        .send()
        .await
        .map_err(|_| failure(Kind::Transport))?;
    check_status(response.status().as_u16())?;
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| failure(Kind::Transport))?
    {
        if data.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(failure(Kind::InvalidResponse));
        }
        data.extend_from_slice(&chunk);
    }
    let text = std::str::from_utf8(&data).map_err(|_| failure(Kind::InvalidResponse))?;
    select(text, keyword, offset)
}

fn select(text: &str, keyword: &str, offset: usize) -> Result<Vec<LiveRoom>, DiscoveryFailure> {
    let rooms = parse(text).ok_or_else(|| failure(Kind::InvalidResponse))?;
    let needle = keyword.trim().to_lowercase();
    let mut seen = std::collections::HashSet::new();
    Ok(rooms
        .into_iter()
        .filter(|room| {
            seen.insert(room.unique_id.clone())
                && [&room.unique_id, &room.nickname, &room.title]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&needle))
        })
        .skip(offset)
        .take(50)
        .collect())
}
const URL: &str = "https://twitchtracker.com/channels/live";

// Public directory rows contain a channel login and an audience count.
// Use the login for selection only. IRC supplies the authoritative room ID.
fn parse(html: &str) -> Option<Vec<LiveRoom>> {
    let rows: Vec<_> = html
        .split("<tr>")
        .skip(1)
        .filter_map(|line| {
            let row = line.split_once("</tr>")?.0;
            let login = row
                .split_once("href=\"/")?
                .1
                .split_once('"')?
                .0
                .to_ascii_lowercase();
            if !super::valid_login(&login) {
                return None;
            }
            let viewers = row
                .split_once("class=\"viewers-value to-number\">")?
                .1
                .split_once('<')?
                .0
                .trim()
                .parse()
                .ok()?;
            let category = row
                .split_once("<div class=\"meta\">")
                .and_then(|(_, s)| s.split_once('<'))
                .map_or("", |(s, _)| s);
            Some(LiveRoom {
                nickname: login.clone(),
                room_id: login.clone(),
                unique_id: login,
                title: category.replace("&amp;", "&").chars().take(160).collect(),
                viewers,
            })
        })
        .collect();
    (!rows.is_empty()).then_some(rows)
}

#[test]
fn filters_duplicate_and_malformed_rows() {
    let row = r#"<tr><a href="/Demo">Demo</a><div class="meta">Games</div><span class="viewers-value to-number">123</span></tr>"#;
    let html = format!("{row}{row}{}", row.replace("Demo", "invalid/path"));
    let result = select(&html, "games", 0).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].unique_id, "demo");
    assert_eq!(result[0].viewers, 123);
    assert!(select(&html, "", 1).unwrap().is_empty());
    assert!(select("invalid", "", 0).is_err());
}
