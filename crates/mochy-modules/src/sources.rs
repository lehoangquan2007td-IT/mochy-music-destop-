//! Every module songs can play from — the built-in ones and web services —
//! behind one face (Android `SourceModule`): find a song's recording and
//! stream, search, stream a search result, check the server.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::builtin::jiosaavn::{self, JioSaavn, SaavnSong};
use crate::builtin::monochrome::{self, Monochrome};
use crate::builtin::{self, Found, Memory, Net, Resolve};
use crate::registry::{Feature, Installed};
use crate::web::{CatalogTrack, ModuleStream, StreamKind, Target, TrackQuery};

static MONOCHROME_MEMORY: LazyLock<Memory<CatalogTrack>> = LazyLock::new(Memory::default);
static JIOSAAVN_MEMORY: LazyLock<Memory<SaavnSong>> = LazyLock::new(Memory::default);
static MONOCHROME_NET: Net = Net { module_id: builtin::MONOCHROME };
static JIOSAAVN_NET: Net = Net { module_id: builtin::JIOSAAVN };

#[derive(Debug, Clone)]
pub enum Kind {
    Monochrome { servers: Vec<monochrome::Server> },
    JioSaavn { quality: Option<String> },
    Web(Box<Target>),
}

/// A module songs can play from, as it is set up now.
#[derive(Debug, Clone)]
pub struct SongSource {
    pub id: String,
    pub name: String,
    pub kind: Kind,
}

impl SongSource {
    /// The song source an added module is (`None` when it doesn't play songs).
    pub fn of(m: &Installed) -> Option<SongSource> {
        let kind = match m.id.as_str() {
            builtin::MONOCHROME if m.builtin => Kind::Monochrome { servers: monochrome::servers(&m.values) },
            builtin::JIOSAAVN if m.builtin => Kind::JioSaavn { quality: m.values.get(jiosaavn::CHOICE_QUALITY).cloned() },
            _ if m.adds(Feature::Songs) => Kind::Web(Box::new(Target {
                id: m.id.clone(),
                name: m.name(),
                base: m.base.clone()?,
                manifest: m.manifest.clone(),
                values: m.values.clone(),
            })),
            _ => return None,
        };
        Some(SongSource { id: m.id.clone(), name: m.name(), kind })
    }

    fn monochrome(servers: &[monochrome::Server]) -> Monochrome<'static, Net> {
        Monochrome { http: &MONOCHROME_NET, servers: servers.to_vec(), mem: &MONOCHROME_MEMORY }
    }

    fn jiosaavn(quality: &Option<String>) -> JioSaavn<'static, Net> {
        JioSaavn { http: &JIOSAAVN_NET, mem: &JIOSAAVN_MEMORY, quality: quality.clone() }
    }

    /// Worth asking now: a built-in module whose every server just failed
    /// is passed over for a while (Android: it isn't "signed in" then).
    pub fn usable(&self) -> bool {
        match &self.kind {
            Kind::Monochrome { servers } => Self::monochrome(servers).usable(),
            Kind::JioSaavn { quality } => Self::jiosaavn(quality).usable(),
            Kind::Web(_) => true,
        }
    }

    /// Why it's being passed over right now.
    pub fn down_reason(&self) -> Option<String> {
        match &self.kind {
            Kind::Monochrome { servers } => Self::monochrome(servers).down_reason(),
            Kind::JioSaavn { quality } => Self::jiosaavn(quality).down_reason(),
            Kind::Web(_) => None,
        }
    }

    /// Find the recording of `q` and a stream the desktop player can play.
    pub async fn resolve(&self, q: &TrackQuery) -> Resolve {
        match &self.kind {
            Kind::Monochrome { servers } => Self::monochrome(servers).resolve(q).await,
            Kind::JioSaavn { quality } => Self::jiosaavn(quality).resolve(q).await,
            Kind::Web(t) => match t.resolve(q).await {
                Ok(Some((track, stream))) if stream.kind == StreamKind::File => {
                    let confidence = crate::matcher::score(q, &track);
                    Resolve::Found(Box::new(Found { track, stream, confidence }))
                }
                Ok(Some(_)) => Resolve::Unavailable("only HLS/DASH streams".into()),
                Ok(None) => Resolve::NotFound(format!("Not on {}", t.name)),
                Err(e) => Resolve::Unavailable(e.to_string()),
            },
        }
    }

    /// Search → "From modules".
    pub async fn search(&self, query: &str) -> Result<Vec<CatalogTrack>, String> {
        match &self.kind {
            Kind::Monochrome { servers } => Self::monochrome(servers).search(query).await,
            Kind::JioSaavn { quality } => Self::jiosaavn(quality).search(query).await,
            Kind::Web(t) => t.search(query).await.map_err(|e| e.to_string()),
        }
    }

    /// The stream of a song from this module's search (`q`: its title and artists, to find it again).
    pub async fn stream_of(&self, track_id: &str, q: &TrackQuery) -> Result<Option<ModuleStream>, String> {
        match &self.kind {
            Kind::Monochrome { servers } => Self::monochrome(servers).stream_of(track_id).await.map(Some),
            Kind::JioSaavn { quality } => Self::jiosaavn(quality).stream_of(track_id, q).await.map(Some),
            Kind::Web(t) => {
                let track = CatalogTrack { id: track_id.to_owned(), title: q.title.clone(), artist: q.artists.join(", "), ..Default::default() };
                t.stream(&track).await.map_err(|e| e.to_string())
            }
        }
    }

    /// "Check server": `Ok(note)` when it answers.
    pub async fn check(&self) -> Result<String, String> {
        match &self.kind {
            Kind::Monochrome { servers } => match Self::monochrome(servers).check().await {
                (0, _) => Err("no server answered".into()),
                (_, 1) => Ok(String::new()),
                (up, all) => Ok(format!("{up}/{all}")),
            },
            Kind::JioSaavn { quality } => Self::jiosaavn(quality).check().await.map(|_| String::new()),
            Kind::Web(t) => t.ping().await.map(|_| String::new()).map_err(|e| e.to_string()),
        }
    }
}

/// The server a pasted link leads to, for Monochrome's server list.
pub async fn find_monochrome_server(values: &BTreeMap<String, String>, link: &str) -> Result<monochrome::Server, monochrome::ServerProblem> {
    SongSource::monochrome(&monochrome::servers(values)).find_server(link).await
}

/// A Monochrome server was taken off the list: what it remembered goes too.
pub fn forget_monochrome_server(url: &str) {
    MONOCHROME_MEMORY.forget(&format!("{url}|"));
    MONOCHROME_MEMORY.clear_down(url);
}
