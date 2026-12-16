//! SoundCloud's own discovery, as soundcloud.com shows it: the Discover
//! selections (`mixed-selections`: "Artists to watch out for", "Curated by
//! SoundCloud", "Trending by genre"…), playlists with every track filled in,
//! and a track's station (its related tracks).

use std::collections::HashMap;

use serde::Deserialize;

use crate::api::SoundCloudClient;
use crate::artwork::artwork_large;
use crate::error::Result;
use crate::types::{Collection, Track, User};

/// Tracks looked up per `tracks?ids=` request.
const IDS_PER_REQUEST: usize = 50;

/// One Discover row: a titled list of playlists.
#[derive(Debug, Clone)]
pub struct Selection {
    /// `soundcloud:selections:buzzing`, …
    pub urn: String,
    pub title: String,
    pub sets: Vec<SetSummary>,
}

/// A playlist card (user playlist or SoundCloud system playlist).
#[derive(Debug, Clone)]
pub struct SetSummary {
    /// Playlist id (`1988906940`) or system playlist urn
    /// (`soundcloud:system-playlists:…`); see [`fetch_set`].
    pub key: String,
    pub title: String,
    /// Owner name, or the system playlist's short description.
    pub subtitle: String,
    /// 500×500 cover.
    pub artwork_url: Option<String>,
    pub track_count: Option<u64>,
}

/// A playlist with its tracks.
#[derive(Debug, Clone)]
pub struct SetPage {
    pub key: String,
    pub title: String,
    pub description: Option<String>,
    pub user: Option<User>,
    pub artwork_url: Option<String>,
    pub permalink_url: Option<String>,
    /// In playlist order; tracks SoundCloud no longer serves are left out.
    pub tracks: Vec<Track>,
}

#[derive(Deserialize)]
struct RawSelection {
    #[serde(default)]
    urn: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    items: Option<Collection<RawSet>>,
}

#[derive(Deserialize)]
struct RawSet {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    id: serde_json::Value,
    #[serde(default)]
    urn: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    short_description: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    artwork_url: Option<String>,
    #[serde(default)]
    calculated_artwork_url: Option<String>,
    #[serde(default)]
    permalink_url: Option<String>,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    track_count: Option<u64>,
    #[serde(default)]
    tracks: Vec<Track>,
}

impl RawSet {
    fn key(&self) -> Option<String> {
        match &self.id {
            serde_json::Value::Number(n) => Some(n.to_string()),
            serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
            _ => self.urn.clone(),
        }
    }

    fn artwork(&self) -> Option<String> {
        self.artwork_url
            .as_deref()
            .or(self.calculated_artwork_url.as_deref())
            .or_else(|| self.tracks.iter().find_map(|t| t.artwork_url.as_deref()))
            .or_else(|| self.user.as_ref().and_then(|u| u.avatar_url.as_deref()))
            .map(artwork_large)
    }

    fn summary(&self) -> Option<SetSummary> {
        let key = self.key()?;
        let is_system = self.kind.as_deref() == Some("system-playlist");
        let owner = self.user.as_ref().and_then(|u| u.username.clone());
        let subtitle = if is_system { self.short_description.clone().or(owner) } else { owner.or(self.short_description.clone()) };
        Some(SetSummary {
            key,
            title: self.title.clone().filter(|t| !t.trim().is_empty())?,
            subtitle: subtitle.unwrap_or_default(),
            artwork_url: self.artwork(),
            track_count: self.track_count.or((!self.tracks.is_empty()).then_some(self.tracks.len() as u64)),
        })
    }
}

/// The Discover rows soundcloud.com shows (empty rows dropped).
pub async fn mixed_selections(c: &SoundCloudClient) -> Result<Vec<Selection>> {
    let v = c.get_value("mixed-selections", &[("limit", "10".into())]).await?;
    let page: Collection<RawSelection> = serde_json::from_value(v)?;
    Ok(page
        .collection
        .into_iter()
        .filter_map(|s| {
            let sets: Vec<SetSummary> = s.items?.collection.iter().filter_map(RawSet::summary).collect();
            (!sets.is_empty()).then(|| Selection {
                urn: s.urn.unwrap_or_default(),
                title: s.title.unwrap_or_default(),
                sets,
            })
        })
        .collect())
}

/// A playlist (`key` = id) or system playlist (`key` = urn) with every
/// track filled in (SoundCloud sends most of them as bare ids).
pub async fn fetch_set(c: &SoundCloudClient, key: &str) -> Result<SetPage> {
    let endpoint = if key.bytes().all(|b| b.is_ascii_digit()) { format!("playlists/{key}") } else { format!("system-playlists/{key}") };
    let raw: RawSet = serde_json::from_value(c.get_value(&endpoint, &[]).await?)?;
    let artwork_url = raw.artwork();
    let tracks = hydrate(c, raw.tracks).await?;
    Ok(SetPage {
        key: key.to_owned(),
        title: raw.title.unwrap_or_default(),
        description: raw.description.filter(|d| !d.trim().is_empty()),
        user: raw.user,
        artwork_url,
        permalink_url: raw.permalink_url,
        tracks,
    })
}

/// Fill in bare `{ id }` tracks, keeping the order.
async fn hydrate(c: &SoundCloudClient, tracks: Vec<Track>) -> Result<Vec<Track>> {
    let missing: Vec<u64> = tracks.iter().filter(|t| t.title.is_none()).map(|t| t.id).collect();
    let mut found: HashMap<u64, Track> = HashMap::new();
    for chunk in missing.chunks(IDS_PER_REQUEST) {
        for t in c.get_tracks(chunk).await? {
            found.insert(t.id, t);
        }
    }
    Ok(tracks
        .into_iter()
        .filter_map(|t| if t.title.is_some() { Some(t) } else { found.remove(&t.id) })
        .collect())
}

/// A track's station: the tracks SoundCloud plays after it.
pub async fn related_tracks(c: &SoundCloudClient, track_id: u64, limit: u32) -> Result<Vec<Track>> {
    let v = c.get_value(&format!("tracks/{track_id}/related"), &[("limit", limit.to_string())]).await?;
    let page: Collection<Track> = serde_json::from_value(v)?;
    Ok(page.collection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_parse() {
        let v = serde_json::json!({ "collection": [
            { "kind": "selection", "urn": "soundcloud:selections:trending-by-genre-playlists", "title": "Trending by genre",
              "items": { "collection": [
                { "kind": "system-playlist", "id": "soundcloud:system-playlists:trending-by-genre:pop", "title": "Pop",
                  "short_description": "Trending", "calculated_artwork_url": "https://i1.sndcdn.com/artworks-a-large.jpg",
                  "tracks": [{ "id": 1, "kind": "track" }, { "id": 2, "kind": "track" }] },
                { "kind": "playlist", "id": 734469195, "title": "Emerging Indie", "track_count": 102,
                  "user": { "id": 9, "username": "SoundCloud" } },
                { "kind": "playlist", "id": 5, "title": "" }
              ] } },
            { "kind": "selection", "urn": "empty", "title": "Nothing", "items": { "collection": [] } }
        ]});
        let page: Collection<RawSelection> = serde_json::from_value(v).unwrap();
        let rows: Vec<Selection> = page
            .collection
            .into_iter()
            .filter_map(|s| {
                let sets: Vec<SetSummary> = s.items?.collection.iter().filter_map(RawSet::summary).collect();
                (!sets.is_empty()).then(|| Selection { urn: s.urn.unwrap_or_default(), title: s.title.unwrap_or_default(), sets })
            })
            .collect();
        assert_eq!(rows.len(), 1);
        let sets = &rows[0].sets;
        assert_eq!(sets.len(), 2, "untitled sets are dropped");
        assert_eq!(sets[0].key, "soundcloud:system-playlists:trending-by-genre:pop");
        assert_eq!(sets[0].subtitle, "Trending");
        assert_eq!(sets[0].track_count, Some(2));
        assert!(sets[0].artwork_url.as_deref().unwrap().contains("t500x500"));
        assert_eq!((sets[1].key.as_str(), sets[1].subtitle.as_str(), sets[1].track_count), ("734469195", "SoundCloud", Some(102)));
    }
}
