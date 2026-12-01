//! Last.fm / Libre.fm / ListenBrainz scrobbling (Android `scrobble/*` + `providers/lastfm`).

pub mod audioscrobbler;
pub mod listenbrainz;
pub mod queue;
pub mod scrobbler;
pub mod timer;

pub use audioscrobbler::{Audioscrobbler, ScrobbleError, ScrobbleTrack, Session};
pub use listenbrainz::ListenBrainz;
pub use queue::{PendingScrobble, ScrobbleQueue, ScrobbleSite};
pub use scrobbler::{Backend, Scrobbler, ScrobblerEvent};
pub use timer::{ScrobbleRules, ScrobbleTimer, scrobble_track};
