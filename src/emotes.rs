use serde_json::{json, Value};

/// Twitch groups inclusive character ranges by ID. The host expects
/// non-overlapping occurrences in text order with UTF-16 offsets.
pub(super) fn occurrences(comment: &str, tag: &str) -> Vec<Value> {
    if tag.is_empty() || comment.is_empty() {
        return Vec::new();
    }
    let (text, prefix) = comment
        .strip_prefix("\x01ACTION ")
        .and_then(|s| s.strip_suffix('\x01'))
        .map_or((comment, 0), |s| (s, 8));
    let mut units = prefix;
    let mut positions = Vec::new();
    for (byte, ch) in text.char_indices() {
        positions.push((byte, units));
        units += ch.len_utf16();
    }
    positions.push((text.len(), units));
    let mut ranges = Vec::new();
    for group in tag.split('/') {
        let Some((id, spans)) = group.split_once(':') else {
            continue;
        };
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            continue;
        }
        for span in spans.split(',') {
            let Some((left, right)) = span.split_once('-') else {
                continue;
            };
            if !left
                .bytes()
                .chain(right.bytes())
                .all(|b| b.is_ascii_digit())
            {
                continue;
            }
            let (Ok(start), Ok(end)) = (left.parse::<usize>(), right.parse::<usize>()) else {
                continue;
            };
            if start > end || end >= positions.len() - 1 {
                continue;
            }
            let (byte, index) = positions[start];
            let token = &text[byte..positions[end + 1].0];
            if token.len() > 128 || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
                continue;
            }
            ranges.push((start, end, index, token, id));
        }
    }
    ranges.sort_by_key(|r| r.0);
    let mut next = 0;
    let mut out = Vec::new();
    for (start, end, index, token, id) in ranges {
        if start < next {
            continue;
        }
        next = end + 1;
        out.push(json!({
            "id": id, "shortcode": token, "index": index,
            "imageUrl": format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/3.0"),
        }));
        if out.len() == 64 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_and_grouped_ranges_are_sorted_after_unicode() {
        let items = occurrences("🎵 hi Kappa hi", "25:5-9/301512758_TK:2-3,11-12");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["index"], 3);
        assert_eq!(items[1]["shortcode"], "Kappa");
        assert_eq!(items[2]["index"], 12);
        assert_eq!(items[2]["id"], "301512758_TK");
    }

    #[test]
    fn ignores_invalid_ids_ranges_and_overlaps() {
        let items = occurrences("Kappa", "../:0-4/1:2-1,+0-1,0-99,0-4,1-3");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["shortcode"], "Kappa");
        assert_eq!(occurrences("\x01ACTION Kappa\x01", "25:0-4")[0]["index"], 8);
    }
}
