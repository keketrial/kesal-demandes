//! État de l'appli : demandes, titres adultes, liens manuels, téléchargements suivis, sessions.
//! Un seul fichier JSON (`state.json`), écrit de façon atomique. Largement suffisant pour une famille.

use crate::config::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub const WEEK: u64 = 7 * 24 * 3600;
pub const SESSION_TTL: u64 = 30 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Media {
    Movie,
    Tv,
}
impl Media {
    pub fn as_str(&self) -> &'static str {
        match self {
            Media::Movie => "movie",
            Media::Tv => "tv",
        }
    }
    pub fn parse(s: &str) -> Option<Media> {
        match s {
            "movie" => Some(Media::Movie),
            "tv" => Some(Media::Tv),
            _ => None,
        }
    }
}

/// Clé d'un titre : « movie:123 » ou « tv:456 » (identifiants TMDB).
pub fn key(media: Media, id: u64) -> String {
    format!("{}:{}", media.as_str(), id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Accepted,
    Refused,
    Available,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub user_id: String,
    pub user_name: String,
    pub media: Media,
    pub tmdb_id: u64,
    pub title: String,
    pub year: Option<u16>,
    pub poster: Option<String>,
    pub created: u64,
    pub status: Status,
    /// Message de l'administrateur (surtout pour un refus).
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub decided: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdultMark {
    pub title: String,
    pub at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualLink {
    pub rating_key: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// qBittorrent télécharge.
    Download,
    /// Téléchargé ; la copie n'est pas (encore) faite.
    Waiting,
    /// Copie vers le dossier d'arrivée en cours.
    Copying,
    /// Copié ; en attente du rangement et de l'analyse par Plex.
    Copied,
    /// Retrouvé dans Plex / Jellyfin.
    Done,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanFile {
    pub src: String,
    pub dst: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Torrent {
    pub id: u64,
    /// Étiquette posée dans qBittorrent (« kd-<id> ») : c'est elle qui permet de retrouver le téléchargement.
    pub tag: String,
    pub request_id: Option<u64>,
    pub media: Option<Media>,
    pub tmdb_id: Option<u64>,
    pub title: String,
    pub adult: bool,
    pub added: u64,
    pub hash: Option<String>,
    pub phase: Phase,
    /// Ce que la copie ferait (essai à blanc) ou a fait.
    #[serde(default)]
    pub plan: Vec<PlanFile>,
    #[serde(default)]
    pub copied_bytes: u64,
    #[serde(default)]
    pub copy_started: Option<u64>,
    #[serde(default)]
    pub copy_finished: Option<u64>,
    #[serde(default)]
    pub error: String,
    /// La copie a-t-elle vraiment eu lieu (et non seulement été simulée) ?
    #[serde(default)]
    pub copied_for_real: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub user_id: String,
    pub name: String,
    pub admin: bool,
    pub exp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct State {
    #[serde(default)]
    pub next_id: u64,
    /// Identifiant de cette appli auprès de plex.tv (stable).
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub requests: Vec<Request>,
    #[serde(default)]
    pub adult: BTreeMap<String, AdultMark>,
    #[serde(default)]
    pub links: BTreeMap<String, ManualLink>,
    #[serde(default)]
    pub torrents: Vec<Torrent>,
    #[serde(default)]
    pub sessions: BTreeMap<String, Session>,
}

impl State {
    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Demandes d'une personne dans les 7 derniers jours (les refusées comptent aussi : sinon on peut spammer).
    pub fn recent_requests(&self, user_id: &str, now: u64) -> usize {
        self.requests.iter().filter(|r| r.user_id == user_id && now.saturating_sub(r.created) < WEEK).count()
    }

    pub fn request_for(&self, media: Media, tmdb_id: u64) -> Option<&Request> {
        // Une demande refusée ne bloque pas : on peut redemander plus tard.
        self.requests.iter().find(|r| r.media == media && r.tmdb_id == tmdb_id && r.status != Status::Refused)
    }

    pub fn is_adult(&self, media: Media, tmdb_id: u64) -> bool {
        self.adult.contains_key(&key(media, tmdb_id))
    }
}

pub struct Store {
    path: PathBuf,
    pub state: Mutex<State>,
}

impl Store {
    pub fn open(dir: &std::path::Path) -> anyhow::Result<Store> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("state.json");
        let state: State = match std::fs::read_to_string(&path) {
            Ok(t) => serde_json::from_str(&t).map_err(|e| anyhow::anyhow!("{} illisible : {e}", path.display()))?,
            Err(_) => State::default(),
        };
        let store = Store { path, state: Mutex::new(state) };
        if store.state.lock().unwrap().client_id.is_empty() {
            let id = crate::web::random_token(12);
            store.update(|s| s.client_id = format!("kesal-demandes-{id}"));
        }
        Ok(store)
    }

    /// Modifie l'état puis l'écrit sur disque.
    pub fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut g = self.state.lock().unwrap();
        let r = f(&mut g);
        if let Ok(j) = serde_json::to_vec_pretty(&*g) {
            if let Err(e) = write_atomic(&self.path, &j, true) {
                eprintln!("écriture de l'état impossible : {e}");
            }
        }
        r
    }

    pub fn read<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.state.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(id: u64, user: &str, created: u64, status: Status) -> Request {
        Request { id, user_id: user.into(), user_name: user.into(), media: Media::Movie, tmdb_id: id, title: "t".into(), year: None, poster: None, created, status, message: String::new(), decided: None }
    }

    #[test]
    fn weekly_limit_counts_only_last_seven_days() {
        let now = 10 * WEEK;
        let mut s = State::default();
        s.requests.push(req(1, "a", now - 1000, Status::Pending));
        s.requests.push(req(2, "a", now - WEEK - 1, Status::Pending)); // trop vieille
        s.requests.push(req(3, "a", now - 5, Status::Refused)); // un refus compte quand même
        s.requests.push(req(4, "b", now - 5, Status::Pending));
        assert_eq!(s.recent_requests("a", now), 2);
        assert_eq!(s.recent_requests("b", now), 1);
    }

    #[test]
    fn refused_request_does_not_block_a_new_one() {
        let mut s = State::default();
        s.requests.push(req(1, "a", 0, Status::Refused));
        assert!(s.request_for(Media::Movie, 1).is_none());
        s.requests.push(req(2, "b", 0, Status::Pending));
        s.requests[1].tmdb_id = 1;
        assert!(s.request_for(Media::Movie, 1).is_some());
    }

    #[test]
    fn state_persists_and_client_id_is_stable() {
        let d = tempfile::tempdir().unwrap();
        let id1 = {
            let st = Store::open(d.path()).unwrap();
            st.update(|s| s.adult.insert("movie:1".into(), AdultMark { title: "x".into(), at: 1 }));
            st.read(|s| s.client_id.clone())
        };
        let st = Store::open(d.path()).unwrap();
        assert_eq!(st.read(|s| s.client_id.clone()), id1);
        assert!(st.read(|s| s.is_adult(Media::Movie, 1)));
    }
}
