//! Navigation routes with back/forward history.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LibTab {
    Liked,
    Playlists,
    History,
    MostPlayed,
    Local,
    // ---- library/explore/stats ----
    Songs,
    Albums,
    Artists,
    RecentlyAdded,
    /// Downloaded songs + download queue (downloads module).
    Downloaded,
}

impl LibTab {
    pub const ALL: [LibTab; 10] = [
        LibTab::Songs,
        LibTab::Liked,
        LibTab::Albums,
        LibTab::Artists,
        LibTab::Playlists,
        LibTab::RecentlyAdded,
        LibTab::History,
        LibTab::MostPlayed,
        LibTab::Local,
        LibTab::Downloaded,
    ];
    pub fn label(self) -> &'static str {
        crate::ui::i18n::tr(match self {
            LibTab::Liked => "Liked songs",
            LibTab::Playlists => "Playlists",
            LibTab::History => "History",
            LibTab::MostPlayed => "Most played",
            LibTab::Local => "Local files",
            LibTab::Downloaded => "Downloaded",
            LibTab::Songs => "Songs",
            LibTab::Albums => "Albums",
            LibTab::Artists => "Artists",
            LibTab::RecentlyAdded => "Recently added",
        })
    }
}

/// The pages of the settings list, in the Android app's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    Playback,
    NowPlaying,
    Behaviour,
    Customisation,
    Storage,
    Integrations,
    Modules,
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 8] = [
        SettingsPage::Playback,
        SettingsPage::NowPlaying,
        SettingsPage::Behaviour,
        SettingsPage::Customisation,
        SettingsPage::Storage,
        SettingsPage::Integrations,
        SettingsPage::Modules,
        SettingsPage::About,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    Search,
    /// Results of a search (Android `search/{query}`).
    SearchResults(String),
    Library(LibTab),
    LocalPlaylist(String),
    Album(String),
    Artist(String),
    Playlist(String),
    AudioLab,
    /// The settings list (Android `MochySettingsScreen`).
    Settings,
    /// One page of the settings list (on a wide window it opens beside the list).
    SettingsPage(SettingsPage),
    // ---- library/explore/stats ----
    Explore,
    MoodsGenres,
    Charts,
    NewReleases,
    /// Generic YouTube Music browse page (genre / mood page, "see all").
    Browse { id: String, params: Option<String> },
    /// "See all" of an artist page shelf.
    ArtistMore { artist: String, title: String },
    /// Full list of a home shelf (`"quick_picks"`, `"recent"`, `"yt:<index>"`…).
    HomeSection(String),
    /// Artist / album page built from the local library (DB).
    LibraryArtist(String),
    LibraryAlbum(String),
    Stats,
    // ---- taste (page) ----
    /// "Your taste" profile page.
    Taste,
    // ---- profile ----
    /// The Mochy page (Android `ProfileScreen`): the profile ID card, the
    /// profile page opening out of it, listening time, about, settings.
    Mochy,
    // ---- podcasts ----
    /// Podcasts tab (topics, shows, latest episodes).
    Podcasts,
    /// A podcast show page (`MPSP…` browse id).
    PodcastShow(String),
    // ---- YouTube audio ----
    /// YouTube audio tab (stories, audiobooks, talks from youtube.com).
    Listen,
    /// A youtube.com channel (`UC…`).
    ListenChannel(String),
    /// A youtube.com playlist / series (`PL…`).
    ListenPlaylist(String),
    /// SoundCloud tab (home feed + search).
    SoundCloud,
    /// A SoundCloud uploader's profile (user id).
    SoundCloudUser(u64),
    /// A SoundCloud playlist: id, or system playlist urn (`soundcloud:system-playlists:…`).
    SoundCloudSet(String),
}

impl Route {
    /// Sidebar section the route belongs to.
    pub fn section(&self) -> u8 {
        match self {
            Route::Home | Route::Album(_) | Route::Artist(_) | Route::Playlist(_) | Route::ArtistMore { .. } | Route::HomeSection(_) => 0,
            Route::Search | Route::SearchResults(_) => 1,
            Route::Library(_) | Route::LocalPlaylist(_) | Route::LibraryArtist(_) | Route::LibraryAlbum(_) => 2,
            Route::AudioLab => 3,
            Route::Settings | Route::SettingsPage(_) => 4,
            Route::Explore | Route::MoodsGenres | Route::Charts | Route::NewReleases | Route::Browse { .. } => 5,
            Route::Stats => 6,
            Route::Taste => 7,
            Route::Mochy => 8,
            Route::Podcasts | Route::PodcastShow(_) => 9,
            Route::SoundCloud | Route::SoundCloudUser(_) | Route::SoundCloudSet(_) => 10,
            Route::Listen | Route::ListenChannel(_) | Route::ListenPlaylist(_) => 11,
        }
    }
}

pub struct Nav {
    stack: Vec<Route>,
    pos: usize,
}

impl Default for Nav {
    fn default() -> Self {
        Self { stack: vec![Route::Home], pos: 0 }
    }
}

impl Nav {
    pub fn current(&self) -> &Route {
        &self.stack[self.pos]
    }

    pub fn go(&mut self, r: Route) {
        if *self.current() == r {
            return;
        }
        self.stack.truncate(self.pos + 1);
        self.stack.push(r);
        if self.stack.len() > 100 {
            self.stack.remove(0);
        }
        self.pos = self.stack.len() - 1;
    }

    /// Replace the current route without adding history (tab switches).
    pub fn replace(&mut self, r: Route) {
        self.stack[self.pos] = r;
    }

    /// Position in the history (grows going forward, shrinks going back).
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// The route before the current one, if any.
    pub fn previous(&self) -> Option<&Route> {
        self.pos.checked_sub(1).map(|i| &self.stack[i])
    }

    pub fn can_back(&self) -> bool {
        self.pos > 0
    }
    pub fn can_forward(&self) -> bool {
        self.pos + 1 < self.stack.len()
    }
    pub fn back(&mut self) {
        if self.can_back() {
            self.pos -= 1;
        }
    }
    pub fn forward(&mut self) {
        if self.can_forward() {
            self.pos += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_forward_and_truncate() {
        let mut n = Nav::default();
        n.go(Route::Search);
        n.go(Route::Album("a".into()));
        n.back();
        assert_eq!(n.current(), &Route::Search);
        n.forward();
        assert_eq!(n.current(), &Route::Album("a".into()));
        n.back();
        n.go(Route::Settings);
        assert!(!n.can_forward());
        n.go(Route::Settings);
        n.back();
        assert_eq!(n.current(), &Route::Search);
    }
}
