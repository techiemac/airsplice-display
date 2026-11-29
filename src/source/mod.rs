//! Sources: what is being sent (over OMT, Syphon or Spout), and receiving
//! one. Knows nothing of windows.
//!
//! The [`Catalog`] lists the sources there are now, each with a stable
//! [`SourceId`] (its kind and name, so a route to it survives restarts and
//! the source going and coming back). A [`Feed`] receives one source: it
//! keeps the newest picture, numbered, for whoever shows it, and passes
//! sound (OMT's) to a [`crate::sound::Input`] when one is attached.

pub mod ndi;
pub(crate) mod omt;
#[cfg(target_os = "windows")]
mod spout;
#[cfg(target_os = "macos")]
mod syphon;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::sound;

/// A source by kind and name: `omt:HOST (Name)`, `syphon:App - Name`,
/// `spout:Name`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceId(pub String);

impl SourceId {
    pub fn new(kind: Kind, name: &str) -> SourceId {
        SourceId(format!("{}:{name}", kind.key()))
    }

    pub fn kind(&self) -> Option<Kind> {
        let key = self.0.split(':').next()?;
        Kind::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The name, without the kind.
    pub fn name(&self) -> &str {
        self.0.split_once(':').map_or(&self.0, |(_, n)| n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Omt,
    Syphon,
    Spout,
    Ndi,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Omt, Kind::Syphon, Kind::Spout, Kind::Ndi];

    fn key(self) -> &'static str {
        match self {
            Kind::Omt => "omt",
            Kind::Syphon => "syphon",
            Kind::Spout => "spout",
            Kind::Ndi => "ndi",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Omt => "OMT",
            Kind::Syphon => "Syphon",
            Kind::Spout => "Spout",
            Kind::Ndi => "NDI®",
        }
    }

    /// Whether sources of this kind carry sound.
    pub fn has_sound(self) -> bool {
        matches!(self, Kind::Omt | Kind::Ndi)
    }
}

/// A picture as received: BGRA, rows packed, and its number (one more for
/// each new picture).
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
    pub seq: u64,
}

/// What a feed's receiver shares with the feed.
#[derive(Default)]
pub struct Shared {
    latest: Mutex<Option<Frame>>,
    connected: AtomicBool,
    sound: Mutex<Option<sound::Input>>,
}

impl Shared {
    /// A new picture has arrived.
    pub fn picture(&self, width: u32, height: u32, bgra: Vec<u8>) {
        let mut latest = self.latest.lock().unwrap();
        let seq = latest.as_ref().map_or(1, |f| f.seq + 1);
        *latest = Some(Frame { width, height, bgra: Arc::new(bgra), seq });
        self.connected.store(true, Ordering::Relaxed);
    }

    /// Sound has arrived: interleaved stereo at `rate`.
    pub fn sound(&self, rate: u32, stereo: &[f32]) {
        if let Some(input) = self.sound.lock().unwrap().as_ref() {
            input.push(rate, stereo);
        }
    }

    pub fn set_connected(&self, on: bool) {
        self.connected.store(on, Ordering::Relaxed);
    }
}

/// Receiving one source. Dropping it stops the receiver.
pub struct Feed {
    shared: Arc<Shared>,
    _receiver: Box<dyn Send>,
}

impl Feed {
    /// A feed whose pictures come from `shared` (the receiver holds
    /// `receiver` alive).
    pub fn new(shared: Arc<Shared>, receiver: Box<dyn Send>) -> Feed {
        Feed { shared, _receiver: receiver }
    }

    /// The newest picture, if any has arrived.
    pub fn latest(&self) -> Option<Frame> {
        self.shared.latest.lock().unwrap().clone()
    }

    pub fn connected(&self) -> bool {
        self.shared.connected.load(Ordering::Relaxed)
    }

    /// Send this source's sound to `input` (or nowhere).
    pub fn set_sound(&self, input: Option<sound::Input>) {
        *self.shared.sound.lock().unwrap() = input;
    }
}

/// A source the catalog lists.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub id: SourceId,
    pub kind: Kind,
    pub label: String,
}

/// Where sources are found: the network (OMT) and this computer (Syphon,
/// Spout). Tests use a fixed list and their own feeds.
pub enum Catalog {
    Live(Box<Live>),
    Fixed(Vec<Listing>, fn(&SourceId) -> Option<Feed>),
}

pub struct Live {
    omt: Option<airsplice_omt::Discovery>,
    /// NDI's runtime, or why it is not there.
    ndi: Result<Arc<ndi::Ndi>, String>,
    #[cfg(target_os = "macos")]
    syphon: airsplice_syphon::Directory,
}

impl Catalog {
    /// Start looking for sources.
    pub fn start() -> Catalog {
        let omt = airsplice_omt::Discovery::start().map_err(|e| log::warn!("OMT discovery: {e:#}")).ok();
        let ndi = ndi::Ndi::load().map_err(|e| {
            log::info!("NDI: {e:#}");
            format!("{e:#}")
        });
        Catalog::Live(Box::new(Live {
            omt,
            ndi,
            #[cfg(target_os = "macos")]
            syphon: airsplice_syphon::Directory::start(),
        }))
    }

    /// The sources there are now, by kind then name.
    pub fn list(&self) -> Vec<Listing> {
        let mut out = match self {
            Catalog::Fixed(list, _) => list.clone(),
            Catalog::Live(live) => {
                let mut out: Vec<Listing> = Vec::new();
                if let Some(d) = &live.omt {
                    out.extend(d.sources().into_iter().map(|s| Listing { id: SourceId::new(Kind::Omt, &s.name), kind: Kind::Omt, label: s.name }));
                }
                if let Ok(n) = &live.ndi {
                    out.extend(n.sources().into_iter().map(|s| Listing { id: SourceId::new(Kind::Ndi, &s), kind: Kind::Ndi, label: s }));
                }
                #[cfg(target_os = "macos")]
                out.extend(live.syphon.servers().into_iter().map(|d| Listing { id: SourceId::new(Kind::Syphon, &d.label()), kind: Kind::Syphon, label: d.label() }));
                #[cfg(target_os = "windows")]
                out.extend(airsplice_spout::senders().into_iter().map(|n| Listing { id: SourceId::new(Kind::Spout, &n), kind: Kind::Spout, label: n }));
                out
            }
        };
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out.dedup_by(|a, b| a.id == b.id);
        out
    }

    /// Why NDI sources cannot be listed, when its runtime is not there.
    pub fn ndi_problem(&self) -> Option<&str> {
        match self {
            Catalog::Live(live) => live.ndi.as_ref().err().map(String::as_str),
            Catalog::Fixed(..) => None,
        }
    }

    /// Start receiving `id`, if it is there now.
    pub fn open(&self, id: &SourceId, sound: bool) -> Option<Feed> {
        match self {
            Catalog::Fixed(_, open) => open(id),
            Catalog::Live(live) => match id.kind()? {
                Kind::Omt => {
                    let source = live.omt.as_ref()?.sources().into_iter().find(|s| s.name == id.name())?;
                    Some(omt::open(&source, sound))
                }
                #[cfg(target_os = "macos")]
                Kind::Syphon => {
                    let server = live.syphon.servers().into_iter().find(|d| d.label() == id.name())?;
                    syphon::open(&server.uuid)
                }
                #[cfg(target_os = "windows")]
                Kind::Spout => spout::open(id.name()),
                Kind::Ndi => ndi::open(live.ndi.as_ref().ok()?, id.name()),
                #[allow(unreachable_patterns)]
                _ => None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_keep_the_kind_and_name() {
        let id = SourceId::new(Kind::Omt, "MAC (AirSplice Player)");
        assert_eq!(id.0, "omt:MAC (AirSplice Player)");
        assert_eq!((id.kind(), id.name()), (Some(Kind::Omt), "MAC (AirSplice Player)"));
        assert_eq!(SourceId("ndi:HOST (Show)".into()).kind(), Some(Kind::Ndi));
        assert_eq!(SourceId("syphon:OBS - Main: Out".into()).name(), "OBS - Main: Out", "colons in names are kept");
        assert_eq!(SourceId("rtsp:x".into()).kind(), None);
    }

    #[test]
    fn a_feed_keeps_the_newest_picture_numbered() {
        let shared = Arc::new(Shared::default());
        let feed = Feed::new(shared.clone(), Box::new(()));
        assert!(feed.latest().is_none() && !feed.connected());
        shared.picture(2, 1, vec![0; 8]);
        shared.picture(4, 2, vec![1; 32]);
        let f = feed.latest().unwrap();
        assert_eq!((f.width, f.height, f.seq), (4, 2, 2));
        assert!(feed.connected());
    }
}
