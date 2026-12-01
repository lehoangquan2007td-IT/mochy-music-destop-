//! Song order of the user's own playlists (Android `PlaylistSongSortType`,
//! `LocalPlaylistViewModel`): the custom order (the playlist's own, which
//! can be rearranged), date added, name, artist or play time.
//!
//! Android f9370113: picking "Date added" starts newest-first; the
//! direction button can still flip it.

use std::collections::{HashMap, VecDeque};

use mochy_core::models::Song;

use crate::ui::i18n::tr;
use crate::widgets::artists_line;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum PlaylistSongSort {
    /// The playlist's own order (positions), rearrangeable.
    #[default]
    Custom,
    Added,
    Name,
    Artist,
    PlayTime,
}

impl PlaylistSongSort {
    pub const ALL: [PlaylistSongSort; 5] =
        [PlaylistSongSort::Custom, PlaylistSongSort::Added, PlaylistSongSort::Name, PlaylistSongSort::Artist, PlaylistSongSort::PlayTime];

    pub fn label(self) -> &'static str {
        match self {
            PlaylistSongSort::Custom => tr("Custom order"),
            PlaylistSongSort::Added => tr("Date added"),
            PlaylistSongSort::Name => tr("Name"),
            PlaylistSongSort::Artist => tr("Artist"),
            PlaylistSongSort::PlayTime => tr("Play time"),
        }
    }

    /// The custom order has no direction.
    pub fn has_direction(self) -> bool {
        self != PlaylistSongSort::Custom
    }
}

/// Sort + direction of the playlist pages (kept for the session, like the
/// other library sorts). `ascending` is false by default: newest / most
/// first, as on Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlaylistSongView {
    pub sort: PlaylistSongSort,
    pub ascending: bool,
}

impl PlaylistSongView {
    /// Pick a sort. "Date added" always starts newest-first.
    pub fn select(&mut self, sort: PlaylistSongSort) {
        self.sort = sort;
        if sort == PlaylistSongSort::Added {
            self.ascending = false;
        }
    }

    /// Can the rows be moved (only the custom order is the stored one)?
    pub fn reorderable(&self) -> bool {
        self.sort == PlaylistSongSort::Custom
    }
}

/// `songs` (the playlist's custom order) in the order `view` asks for.
/// `added` is the playlist's song ids oldest-added first (a song added twice
/// is listed twice); without it "date added" keeps the custom order.
pub fn sorted(songs: &[Song], added: Option<&[String]>, view: PlaylistSongView) -> Vec<Song> {
    let mut out: Vec<Song> = songs.to_vec();
    match view.sort {
        PlaylistSongSort::Custom => return out,
        PlaylistSongSort::Added => {
            let Some(added) = added else { return out };
            // Each entry takes the next unused add rank of its song.
            let mut ranks: HashMap<&str, VecDeque<usize>> = HashMap::new();
            for (i, id) in added.iter().enumerate() {
                ranks.entry(id.as_str()).or_default().push_back(i);
            }
            let mut keyed: Vec<(usize, Song)> = out
                .into_iter()
                .map(|s| {
                    let r = ranks.get_mut(s.id.as_str()).and_then(|q| q.pop_front()).unwrap_or(usize::MAX);
                    (r, s)
                })
                .collect();
            keyed.sort_by_key(|(r, _)| *r);
            out = keyed.into_iter().map(|(_, s)| s).collect();
        }
        PlaylistSongSort::Name => out.sort_by_cached_key(|s| s.title.to_lowercase()),
        PlaylistSongSort::Artist => {
            out.sort_by_cached_key(|s| (artists_line(s).to_lowercase(), s.album_name.clone().unwrap_or_default().to_lowercase(), s.title.to_lowercase()))
        }
        PlaylistSongSort::PlayTime => out.sort_by(|a, b| a.total_play_time.total_cmp(&b.total_play_time)),
    }
    if !view.ascending {
        out.reverse();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochy_core::models::ArtistRef;

    fn s(id: &str, title: &str, artist: &str, play: f64) -> Song {
        Song { artists: vec![ArtistRef::new(artist)], total_play_time: play, ..Song::remote(id, title) }
    }

    fn ids(v: &[Song]) -> Vec<&str> {
        v.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn date_added_starts_newest_first() {
        let mut v = PlaylistSongView::default();
        assert_eq!(v.sort, PlaylistSongSort::Custom);
        v.ascending = true;
        v.select(PlaylistSongSort::Name);
        assert!(v.ascending, "other sorts keep the direction");
        v.select(PlaylistSongSort::Added);
        assert!(!v.ascending, "date added resets to newest first");
        assert!(!v.reorderable());
        v.select(PlaylistSongSort::Custom);
        assert!(v.reorderable());
    }

    #[test]
    fn sorts_by_each_key() {
        // Custom order after a rearrangement: c, a, b (added a, b, c).
        let songs = vec![s("c", "charlie", "Zed", 5.0), s("a", "Alpha", "bob", 50.0), s("b", "bravo", "Amy", 20.0)];
        let added: Vec<String> = ["a", "b", "c"].iter().map(|x| x.to_string()).collect();
        let view = |sort, ascending| PlaylistSongView { sort, ascending };
        assert_eq!(ids(&sorted(&songs, Some(&added), view(PlaylistSongSort::Custom, false))), ["c", "a", "b"]);
        assert_eq!(ids(&sorted(&songs, Some(&added), view(PlaylistSongSort::Added, false))), ["c", "b", "a"], "newest first");
        assert_eq!(ids(&sorted(&songs, Some(&added), view(PlaylistSongSort::Added, true))), ["a", "b", "c"]);
        assert_eq!(ids(&sorted(&songs, None, view(PlaylistSongSort::Added, false))), ["c", "a", "b"], "no order yet: as stored");
        assert_eq!(ids(&sorted(&songs, None, view(PlaylistSongSort::Name, true))), ["a", "b", "c"], "case-insensitive");
        assert_eq!(ids(&sorted(&songs, None, view(PlaylistSongSort::Artist, true))), ["b", "a", "c"]);
        assert_eq!(ids(&sorted(&songs, None, view(PlaylistSongSort::PlayTime, false))), ["a", "b", "c"], "most played first");
    }

    #[test]
    fn a_song_added_twice_keeps_both_entries() {
        let songs = vec![s("x", "X", "A", 0.0), s("y", "Y", "A", 0.0), s("x", "X", "A", 0.0)];
        let added: Vec<String> = ["y", "x", "x"].iter().map(|x| x.to_string()).collect();
        let out = sorted(&songs, Some(&added), PlaylistSongView { sort: PlaylistSongSort::Added, ascending: true });
        assert_eq!(ids(&out), ["y", "x", "x"]);
    }
}
