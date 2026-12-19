//! Reads a YouTube / YouTube Music watch history export (Google Takeout `watch-history.json`).
//!
//! Export from https://takeout.google.com (choose YouTube and YouTube Music, history, JSON).

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct RawEntry {
    pub header: String,
    pub title: String,
    #[serde(rename = "titleUrl")]
    pub title_url: String,
    pub time: String,
    pub subtitles: Vec<Subtitle>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Subtitle {
    pub name: String,
}

/// One watched video after filtering and de-duplication.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryItem {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub when: DateTime<Utc>,
    pub music: bool,
}

pub fn parse(text: &str) -> Result<Vec<RawEntry>, serde_json::Error> {
    serde_json::from_str(text)
}

/// Keeps entries from the last `days` days (or all time), optionally only music,
/// removes repeats (keeping the most recent watch), and sorts newest first.
pub fn select(entries: &[RawEntry], days: Option<i64>, music_only: bool, now: DateTime<Utc>) -> Vec<HistoryItem> {
    let cutoff = days.map(|d| now - ChronoDuration::days(d));
    let mut items: Vec<HistoryItem> = entries
        .iter()
        .filter_map(|e| {
            let music = is_music(e);
            if music_only && !music {
                return None;
            }
            let video_id = video_id(&e.title_url)?;
            let when = DateTime::parse_from_rfc3339(&e.time).ok()?.with_timezone(&Utc);
            if cutoff.is_some_and(|c| when < c) {
                return None;
            }
            Some(HistoryItem {
                video_id,
                title: e.title.strip_prefix("Watched ").unwrap_or(&e.title).to_string(),
                artist: e.subtitles.first().map(|s| s.name.clone()).unwrap_or_default(),
                when,
                music,
            })
        })
        .collect();

    items.sort_by(|a, b| b.when.cmp(&a.when));
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.video_id.clone()));
    items
}

fn is_music(e: &RawEntry) -> bool {
    e.header == "YouTube Music" || e.title_url.contains("music.youtube.com")
}

/// Extracts the video id from a watch URL (`?v=`, `&v=`, or `youtu.be/`).
pub fn video_id(url: &str) -> Option<String> {
    let take = |rest: &str| -> Option<String> {
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        (!id.is_empty()).then_some(id)
    };
    if let Some(i) = url.find("v=") {
        if url[..i].ends_with(['?', '&']) {
            if let Some(id) = take(&url[i + 2..]) {
                return Some(id);
            }
        }
    }
    url.find("youtu.be/").and_then(|i| take(&url[i + "youtu.be/".len()..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"[
      {"header":"YouTube Music","title":"Watched Song A","titleUrl":"https://www.youtube.com/watch?v=AAAAAAAAAAA","subtitles":[{"name":"Artist A"}],"time":"2026-12-01T10:00:00.000Z"},
      {"header":"YouTube","title":"Watched Some Vlog","titleUrl":"https://www.youtube.com/watch?v=BBBBBBBBBBB","time":"2026-12-02T10:00:00.000Z"},
      {"header":"YouTube Music","title":"Watched Song A again","titleUrl":"https://music.youtube.com/watch?v=AAAAAAAAAAA&list=x","time":"2026-12-05T10:00:00.000Z"},
      {"header":"YouTube Music","title":"Watched Old Song","titleUrl":"https://www.youtube.com/watch?v=CCCCCCCCCCC","time":"2020-01-01T10:00:00.000Z"},
      {"header":"YouTube","title":"Removed video","time":"2026-12-03T10:00:00.000Z"}
    ]"#;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-18T00:00:00Z").unwrap().with_timezone(&Utc)
    }

    #[test]
    fn music_only_last_year_deduplicated() {
        let entries = parse(SAMPLE).unwrap();
        let items = select(&entries, Some(365), true, now());
        let ids: Vec<_> = items.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(ids, vec!["AAAAAAAAAAA"]);
        assert_eq!(items[0].title, "Song A again");
        assert_eq!(items[0].artist, "");
    }

    #[test]
    fn all_videos_all_time() {
        let entries = parse(SAMPLE).unwrap();
        let items = select(&entries, None, false, now());
        let ids: Vec<_> = items.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(ids, vec!["AAAAAAAAAAA", "BBBBBBBBBBB", "CCCCCCCCCCC"]);
    }

    #[test]
    fn extracts_video_ids() {
        assert_eq!(video_id("https://www.youtube.com/watch?v=abc_-123").as_deref(), Some("abc_-123"));
        assert_eq!(video_id("https://www.youtube.com/watch?feature=x&v=Zz9").as_deref(), Some("Zz9"));
        assert_eq!(video_id("https://youtu.be/QQQ?t=5").as_deref(), Some("QQQ"));
        assert_eq!(video_id("https://www.youtube.com/watch?nv=nope"), None);
    }
}
