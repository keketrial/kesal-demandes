//! Serveur web : API JSON + interface intégrée au binaire.

use crate::config::{Config, Secrets};
use crate::library::{self, Index, Item};
use crate::qbit::{self, Qbit, Tor};
use crate::store::{self, key, AdultMark, ManualLink, Media, Phase, Request, Session, Status, Store, Torrent, SESSION_TTL};
use crate::tmdb::{Hit, Tmdb};
use crate::{notify, transfer};
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request as HttpRequest, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Jeton aléatoire (hexadécimal) de `n` octets, tiré du système.
pub fn random_token(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).expect("générateur aléatoire indisponible");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct Pin {
    code: String,
    secret: String,
    created: Instant,
}

#[derive(Default, Clone)]
pub struct QCache {
    pub at: u64,
    pub tors: Vec<Tor>,
    pub error: Option<String>,
    pub version: String,
    pub connection: String,
}

struct CopyProg {
    bytes: u64,
    started: Instant,
}

pub struct App {
    cfg_path: std::path::PathBuf,
    cfg: RwLock<Config>,
    secrets: RwLock<Secrets>,
    store: Store,
    tmdb: RwLock<Arc<Tmdb>>,
    qbit: RwLock<Arc<Qbit>>,
    /// Index du serveur multimédia choisi (Plex ou Jellyfin).
    lib: RwLock<Index>,
    /// Échecs de connexion Jellyfin par identifiant (anti-devinette).
    login_fails: StdMutex<HashMap<String, (u32, Instant)>>,
    pins: StdMutex<HashMap<u64, Pin>>,
    qcache: RwLock<QCache>,
    copies: StdMutex<HashMap<u64, CopyProg>>,
    http: reqwest::Client,
    tmdb_base: String,
}

type A = Arc<App>;
type Res = Result<Json<Value>, ApiErr>;

pub struct ApiErr(StatusCode, String);
impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}
fn bad(m: impl Into<String>) -> ApiErr {
    ApiErr(StatusCode::BAD_REQUEST, m.into())
}
fn unavailable(m: impl Into<String>) -> ApiErr {
    ApiErr(StatusCode::SERVICE_UNAVAILABLE, m.into())
}

impl App {
    pub async fn new(cfg_path: std::path::PathBuf) -> anyhow::Result<Arc<App>> {
        let cfg = Config::load(&cfg_path)?;
        let sec = Secrets::load(&cfg.data_dir);
        let store = Store::open(&cfg.data_dir)?;
        // Une copie interrompue par un arrêt repart de zéro (les fichiers déjà complets sont sautés).
        store.update(|s| {
            for t in s.torrents.iter_mut().filter(|t| t.phase == Phase::Copying) {
                t.phase = Phase::Waiting;
            }
        });
        let tmdb_base = std::env::var("KESAL_TMDB_URL").unwrap_or_else(|_| "https://api.themoviedb.org/3".into());
        let app = App {
            tmdb: RwLock::new(Arc::new(Tmdb::new(&tmdb_base, &sec.tmdb, &cfg.language))),
            qbit: RwLock::new(Arc::new(Qbit::new(&cfg.qbittorrent.url, &cfg.qbittorrent.username, &sec.qbittorrent))),
            cfg_path,
            cfg: RwLock::new(cfg),
            secrets: RwLock::new(sec),
            store,
            lib: RwLock::new(Index::default()),
            login_fails: StdMutex::new(HashMap::new()),
            pins: StdMutex::new(HashMap::new()),
            qcache: RwLock::new(QCache::default()),
            copies: StdMutex::new(HashMap::new()),
            http: reqwest::Client::builder().timeout(Duration::from_secs(15)).redirect(reqwest::redirect::Policy::none()).build().unwrap(),
            tmdb_base,
        };
        Ok(Arc::new(app))
    }

    async fn rebuild_clients(&self) {
        let (cfg, sec) = (self.cfg.read().await.clone(), self.secrets.read().await.clone());
        *self.tmdb.write().await = Arc::new(Tmdb::new(&self.tmdb_base, &sec.tmdb, &cfg.language));
        *self.qbit.write().await = Arc::new(Qbit::new(&cfg.qbittorrent.url, &cfg.qbittorrent.username, &sec.qbittorrent));
    }

    /// Relit Plex et Jellyfin.
    pub async fn refresh_libraries(&self) {
        let (cfg, sec) = (self.cfg.read().await.clone(), self.secrets.read().await.clone());
        let built = if cfg.media_server == "jellyfin" { library::build_jellyfin(&cfg.jellyfin.url, &sec.jellyfin).await } else { library::build_plex(&cfg, &sec.plex).await };
        match built {
            Ok(i) => *self.lib.write().await = i,
            Err(e) => self.lib.write().await.error = Some(e),
        }
        self.sync_requests().await;
    }

    /// Une demande passe à « disponible » quand le titre apparaît sur le serveur multimédia.
    async fn sync_requests(&self) {
        let reqs: Vec<(u64, Media, u64, String, Option<u16>)> = self
            .store
            .read(|s| s.requests.iter().filter(|r| matches!(r.status, Status::Pending | Status::Accepted)).map(|r| (r.id, r.media, r.tmdb_id, r.title.clone(), r.year)).collect());
        let mut done = vec![];
        for (id, media, tid, title, year) in reqs {
            if self.is_complete_on_server(media, tid, &title, year).await {
                done.push(id);
            }
        }
        if !done.is_empty() {
            self.store.update(|s| {
                for r in s.requests.iter_mut().filter(|r| done.contains(&r.id)) {
                    r.status = Status::Available;
                }
                for t in s.torrents.iter_mut().filter(|t| t.request_id.map(|i| done.contains(&i)).unwrap_or(false) && t.phase != Phase::Error) {
                    t.phase = Phase::Done;
                }
            });
        }
    }

    async fn is_complete_on_server(&self, media: Media, tid: u64, title: &str, year: Option<u16>) -> bool {
        let Some(item) = self.find(&self.lib, media, tid, &[title], year).await else { return false };
        if media == Media::Movie {
            return true;
        }
        match self.tmdb.read().await.clone().detail(media, tid).await {
            Ok(d) => d.seasons.iter().all(|s| item.seasons.contains(s)),
            Err(_) => true,
        }
    }

    async fn find(&self, idx: &RwLock<Index>, media: Media, tid: u64, titles: &[&str], year: Option<u16>) -> Option<Item> {
        let idx = idx.read().await;
        if let Some(l) = self.store.read(|s| s.links.get(&key(media, tid)).cloned()) {
            let by_id = idx.movies.values().chain(idx.tv.values()).chain(idx.unmatched.iter().map(|(_, _, i)| i)).find(|i| i.id == l.rating_key);
            if let Some(i) = by_id {
                return Some(i.clone());
            }
        }
        idx.find(media, tid, titles, year).cloned()
    }
}

// ───────────────────────── authentification ─────────────────────────

fn cookie_value(h: &HeaderMap, name: &str) -> Option<String> {
    h.get(header::COOKIE)?.to_str().ok()?.split(';').filter_map(|c| c.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
}

fn session(app: &App, h: &HeaderMap) -> Option<Session> {
    let tok = cookie_value(h, "kd")?;
    let t = now();
    app.store.read(|s| s.sessions.get(&tok).filter(|s| s.exp > t).cloned())
}

fn need_user(app: &App, h: &HeaderMap) -> Result<Session, ApiErr> {
    session(app, h).ok_or(ApiErr(StatusCode::UNAUTHORIZED, "Connectez-vous avec votre compte Plex.".into()))
}

fn need_admin(app: &App, h: &HeaderMap) -> Result<Session, ApiErr> {
    let s = need_user(app, h)?;
    if s.admin {
        Ok(s)
    } else {
        Err(ApiErr(StatusCode::FORBIDDEN, "Réservé à l'administrateur.".into()))
    }
}

/// Refuse les requêtes qui modifient quelque chose et qui viennent d'un autre site (CSRF).
async fn origin_guard(State(app): State<A>, req: HttpRequest, next: Next) -> Response {
    if !matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS) {
        if let Some(o) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
            let oh = o.split("://").nth(1).unwrap_or("");
            let extra = app.cfg.read().await.allowed_hosts.clone();
            if oh != host && !extra.iter().any(|h| h == oh) {
                return ApiErr(StatusCode::FORBIDDEN, "Origine refusée.".into()).into_response();
            }
        }
    }
    next.run(req).await
}

fn set_cookie(h: &HeaderMap, value: &str, max_age: u64) -> String {
    let secure = h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    format!("kd={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}{}", if secure { "; Secure" } else { "" })
}

async fn auth_start(State(app): State<A>) -> Res {
    let cfg = app.cfg.read().await.clone();
    if cfg.media_server != "plex" {
        return Err(bad("La connexion se fait avec un compte Jellyfin."));
    }
    let cid = app.store.read(|s| s.client_id.clone());
    let r = app
        .http
        .post(format!("{}/api/v2/pins?strong=true", cfg.plex.tv_url.trim_end_matches('/')))
        .header("Accept", "application/json")
        .header("X-Plex-Client-Identifier", &cid)
        .header("X-Plex-Product", "Kesal Demandes")
        .send()
        .await
        .map_err(|e| unavailable(format!("plex.tv injoignable : {}", e.without_url())))?;
    let v: Value = r.json().await.map_err(|e| unavailable(e.without_url().to_string()))?;
    let (id, code) = (v["id"].as_u64().ok_or_else(|| unavailable("réponse plex.tv inattendue"))?, v["code"].as_str().unwrap_or("").to_string());
    let secret = random_token(16);
    {
        let mut p = app.pins.lock().unwrap();
        p.retain(|_, v| v.created.elapsed() < Duration::from_secs(900));
        p.insert(id, Pin { code: code.clone(), secret: secret.clone(), created: Instant::now() });
    }
    let app_url = if cfg.plex.tv_url.contains("plex.tv") { "https://app.plex.tv/auth".to_string() } else { format!("{}/auth", cfg.plex.tv_url.trim_end_matches('/')) };
    let url = format!("{app_url}#?clientID={cid}&code={code}&context%5Bdevice%5D%5Bproduct%5D=Kesal%20Demandes");
    Ok(Json(json!({ "pin": id, "secret": secret, "url": url })))
}

#[derive(Deserialize)]
struct PollQ {
    pin: u64,
    secret: String,
}

async fn auth_poll(State(app): State<A>, h: HeaderMap, Query(q): Query<PollQ>) -> Result<Response, ApiErr> {
    let code = {
        let p = app.pins.lock().unwrap();
        match p.get(&q.pin) {
            Some(p) if p.secret == q.secret => p.code.clone(),
            _ => return Err(bad("Connexion expirée, recommencez.")),
        }
    };
    let cfg = app.cfg.read().await.clone();
    let tv = cfg.plex.tv_url.trim_end_matches('/').to_string();
    let cid = app.store.read(|s| s.client_id.clone());
    let get = |u: String, tok: Option<String>| {
        let mut r = app.http.get(u).header("Accept", "application/json").header("X-Plex-Client-Identifier", cid.clone()).header("X-Plex-Product", "Kesal Demandes");
        if let Some(t) = tok {
            r = r.header("X-Plex-Token", t);
        }
        r
    };
    let pin: Value = get(format!("{tv}/api/v2/pins/{}?code={code}", q.pin), None).send().await.map_err(|e| unavailable(e.without_url().to_string()))?.json().await.map_err(|e| unavailable(e.without_url().to_string()))?;
    let Some(token) = pin["authToken"].as_str().filter(|t| !t.is_empty()).map(String::from) else {
        return Ok(Json(json!({ "status": "waiting" })).into_response());
    };
    app.pins.lock().unwrap().remove(&q.pin);
    let user: Value = get(format!("{tv}/api/v2/user"), Some(token.clone())).send().await.map_err(|e| unavailable(e.without_url().to_string()))?.json().await.map_err(|e| unavailable(e.without_url().to_string()))?;
    let (uid, uname) = (user["id"].to_string(), user["username"].as_str().or(user["title"].as_str()).unwrap_or("?").to_string());
    // Le compte doit avoir accès à MON serveur Plex (invité ou propriétaire).
    let mut machine = app.lib.read().await.machine_id.clone();
    if machine.is_empty() {
        machine = library::plex_machine_id(&cfg, &app.secrets.read().await.plex).await.map_err(unavailable)?;
    }
    let res: Value = get(format!("{tv}/api/v2/resources?includeHttps=1&includeRelay=1"), Some(token)).send().await.map_err(|e| unavailable(e.without_url().to_string()))?.json().await.map_err(|e| unavailable(e.without_url().to_string()))?;
    let mine = res.as_array().into_iter().flatten().find(|r| !machine.is_empty() && r["clientIdentifier"].as_str() == Some(machine.as_str()));
    let Some(srv) = mine else {
        return Ok(Json(json!({ "status": "refused", "error": "Ce compte Plex n'a pas accès à ce serveur. Demandez une invitation à l'administrateur." })).into_response());
    };
    let admin = srv["owned"].as_bool().unwrap_or(false) || cfg.admins.iter().any(|a| a.eq_ignore_ascii_case(&uname));
    let tok = random_token(32);
    app.store.update(|s| {
        let t = now();
        s.sessions.retain(|_, v| v.exp > t);
        s.sessions.insert(tok.clone(), Session { user_id: uid, name: uname.clone(), admin, exp: t + SESSION_TTL });
    });
    let mut resp = Json(json!({ "status": "ok", "name": uname, "admin": admin })).into_response();
    resp.headers_mut().insert(header::SET_COOKIE, set_cookie(&h, &tok, SESSION_TTL).parse().unwrap());
    Ok(resp)
}

async fn logout(State(app): State<A>, h: HeaderMap) -> Response {
    if let Some(t) = cookie_value(&h, "kd") {
        app.store.update(|s| s.sessions.remove(&t));
    }
    let mut r = Json(json!({ "ok": true })).into_response();
    r.headers_mut().insert(header::SET_COOKIE, set_cookie(&h, "", 0).parse().unwrap());
    r
}

async fn me(State(app): State<A>, h: HeaderMap) -> Json<Value> {
    let login = app.cfg.read().await.media_server.clone();
    match session(&app, &h) {
        Some(s) => Json(json!({ "user": { "name": s.name, "admin": s.admin }, "login": login })),
        None => Json(json!({ "user": null, "login": login })),
    }
}

#[derive(Deserialize)]
struct JfLogin {
    username: String,
    password: String,
}

/// Connexion avec un compte Jellyfin (quand le serveur choisi est Jellyfin). Le mot de passe n'est jamais gardé.
async fn auth_jellyfin(State(app): State<A>, h: HeaderMap, Json(b): Json<JfLogin>) -> Result<Response, ApiErr> {
    let cfg = app.cfg.read().await.clone();
    if cfg.media_server != "jellyfin" || cfg.jellyfin.url.is_empty() {
        return Err(bad("Jellyfin n'est pas le serveur choisi."));
    }
    let name = b.username.trim().to_string();
    if name.is_empty() || b.password.len() > 512 || name.len() > 100 {
        return Err(bad("Identifiant ou mot de passe incorrect."));
    }
    // Anti-devinette : 5 échecs par identifiant, puis 10 minutes de pause.
    let fk = name.to_lowercase();
    {
        let mut f = app.login_fails.lock().unwrap();
        f.retain(|_, (_, t)| t.elapsed() < Duration::from_secs(600));
        if f.get(&fk).map(|(n, _)| *n >= 5).unwrap_or(false) {
            return Err(ApiErr(StatusCode::TOO_MANY_REQUESTS, "Trop d'essais. Réessayez dans quelques minutes.".into()));
        }
    }
    let cid = app.store.read(|s| s.client_id.clone());
    let base = cfg.jellyfin.url.trim_end_matches('/');
    let auth = format!("MediaBrowser Client=\"Kesal Demandes\", Device=\"Web\", DeviceId=\"{cid}\", Version=\"{}\"", env!("CARGO_PKG_VERSION"));
    let r = app
        .http
        .post(format!("{base}/Users/AuthenticateByName"))
        .header("Authorization", &auth)
        .json(&json!({ "Username": name, "Pw": b.password }))
        .send()
        .await
        .map_err(|e| unavailable(format!("Jellyfin injoignable : {}", e.without_url())))?;
    if r.status() == StatusCode::UNAUTHORIZED || r.status() == StatusCode::BAD_REQUEST || r.status() == StatusCode::FORBIDDEN {
        let mut f = app.login_fails.lock().unwrap();
        let e = f.entry(fk).or_insert((0, Instant::now()));
        e.0 += 1;
        e.1 = Instant::now();
        return Err(ApiErr(StatusCode::UNAUTHORIZED, "Identifiant ou mot de passe incorrect.".into()));
    }
    if !r.status().is_success() {
        return Err(unavailable(format!("Jellyfin a répondu {}", r.status())));
    }
    let v: Value = r.json().await.map_err(|e| unavailable(e.without_url().to_string()))?;
    app.login_fails.lock().unwrap().remove(&fk);
    // On n'a pas besoin de la session Jellyfin de l'utilisateur : on la ferme tout de suite.
    if let Some(t) = v["AccessToken"].as_str() {
        let _ = app.http.post(format!("{base}/Sessions/Logout")).header("Authorization", format!("{auth}, Token=\"{t}\"")).send().await;
    }
    let uname = v["User"]["Name"].as_str().unwrap_or(&name).to_string();
    let uid = v["User"]["Id"].as_str().unwrap_or(&name).to_string();
    let admin = v["User"]["Policy"]["IsAdministrator"].as_bool().unwrap_or(false) || cfg.admins.iter().any(|a| a.eq_ignore_ascii_case(&uname));
    let tok = random_token(32);
    app.store.update(|s| {
        let t = now();
        s.sessions.retain(|_, v| v.exp > t);
        s.sessions.insert(tok.clone(), Session { user_id: format!("jf:{uid}"), name: uname.clone(), admin, exp: t + SESSION_TTL });
    });
    let mut resp = Json(json!({ "status": "ok", "name": uname, "admin": admin })).into_response();
    resp.headers_mut().insert(header::SET_COOKIE, set_cookie(&h, &tok, SESSION_TTL).parse().unwrap());
    Ok(resp)
}

// ───────────────────────── recherche et disponibilité ─────────────────────────

fn poster_url(p: &Option<String>) -> Value {
    match p {
        Some(p) => json!(format!("https://image.tmdb.org/t/p/w342{p}")),
        None => Value::Null,
    }
}

/// Résumé de disponibilité pour un titre dans un index.
fn avail_json(item: Option<&Item>, total: &[u32], open_url: Option<String>) -> Value {
    match item {
        None => json!({ "state": "absent" }),
        Some(i) => {
            let missing: Vec<u32> = total.iter().copied().filter(|s| !i.seasons.contains(s)).collect();
            let partial = !total.is_empty() && !i.seasons.is_empty() && !missing.is_empty();
            json!({ "state": if partial { "partial" } else { "available" }, "seasons": i.seasons, "missing": if partial { json!(missing) } else { json!([]) }, "url": open_url })
        }
    }
}

async fn open_link(app: &App, it: &Item) -> String {
    let cfg = app.cfg.read().await;
    if cfg.media_server == "jellyfin" {
        return format!("{}/web/index.html#!/details?id={}", cfg.jellyfin.url.trim_end_matches('/'), it.id);
    }
    let m = app.lib.read().await.machine_id.clone();
    format!("https://app.plex.tv/desktop/#!/server/{m}/details?key=%2Flibrary%2Fmetadata%2F{}", it.id)
}

async fn describe(app: &App, hit: &Hit, admin: bool, uid: &str) -> Value {
    let server = if app.cfg.read().await.media_server == "jellyfin" { "Jellyfin" } else { "Plex" };
    let titles = [hit.title.as_str(), hit.original_title.as_str()];
    let item = app.find(&app.lib, hit.media, hit.id, &titles, hit.year).await;
    let total: Vec<u32> = if hit.media == Media::Tv && item.is_some() { app.tmdb.read().await.clone().detail(Media::Tv, hit.id).await.map(|d| d.seasons).unwrap_or_default() } else { vec![] };
    let avail = avail_json(item.as_ref(), &total, match &item {
        Some(i) => Some(open_link(app, i).await),
        None => None,
    });
    let mut out = json!({
        "media": hit.media, "id": hit.id, "title": hit.title, "year": hit.year, "poster": poster_url(&hit.poster), "overview": hit.overview,
        "server": server, "avail": avail,
    });
    let req = app.store.read(|s| s.request_for(hit.media, hit.id).cloned());
    if let Some(r) = req {
        out["request"] = json!({ "id": r.id, "status": r.status, "mine": r.user_id == uid });
    }
    if admin {
        out["adult"] = json!(app.store.read(|s| s.is_adult(hit.media, hit.id)));
        out["tmdb_adult"] = json!(hit.adult);
    }
    out
}

#[derive(Deserialize)]
struct SearchQ {
    q: String,
}

async fn search(State(app): State<A>, h: HeaderMap, Query(q): Query<SearchQ>) -> Res {
    let s = need_user(&app, &h)?;
    let q = q.q.trim();
    if q.chars().count() < 2 {
        return Ok(Json(json!({ "results": [] })));
    }
    let hits = app.tmdb.read().await.clone().search(q, s.admin).await.map_err(unavailable)?;
    let mut out = vec![];
    for hit in hits {
        // Les titres adultes sont invisibles pour tout le monde sauf l'administrateur.
        if !s.admin && (hit.adult || app.store.read(|st| st.is_adult(hit.media, hit.id))) {
            continue;
        }
        out.push(describe(&app, &hit, s.admin, &s.user_id).await);
    }
    Ok(Json(json!({ "results": out })))
}

async fn title(State(app): State<A>, h: HeaderMap, Path((media, id)): Path<(String, u64)>) -> Res {
    let s = need_user(&app, &h)?;
    let media = Media::parse(&media).ok_or_else(|| bad("type inconnu"))?;
    let d = app.tmdb.read().await.clone().detail(media, id).await.map_err(unavailable)?;
    if !s.admin && (d.hit.adult || app.store.read(|st| st.is_adult(media, id))) {
        return Err(ApiErr(StatusCode::NOT_FOUND, "Titre introuvable.".into()));
    }
    let mut v = describe(&app, &d.hit, s.admin, &s.user_id).await;
    v["total_seasons"] = json!(d.seasons);
    Ok(Json(v))
}

// ───────────────────────── demandes ─────────────────────────

#[derive(Deserialize)]
struct NewRequest {
    media: String,
    id: u64,
}

async fn create_request(State(app): State<A>, h: HeaderMap, Json(b): Json<NewRequest>) -> Res {
    let s = need_user(&app, &h)?;
    let media = Media::parse(&b.media).ok_or_else(|| bad("type inconnu"))?;
    let d = app.tmdb.read().await.clone().detail(media, b.id).await.map_err(unavailable)?;
    let hit = d.hit;
    if !s.admin && (hit.adult || app.store.read(|st| st.is_adult(media, b.id))) {
        return Err(ApiErr(StatusCode::NOT_FOUND, "Titre introuvable.".into()));
    }
    if app.is_complete_on_server(media, b.id, &hit.title, hit.year).await {
        return Err(bad("Ce titre est déjà disponible sur Plex."));
    }
    let limit = app.cfg.read().await.requests.limit_per_week;
    let t = now();
    let res: Result<Request, ApiErr> = app.store.update(|st| {
        if let Some(r) = st.request_for(media, b.id) {
            return Err(bad(format!("Déjà demandé par {} ({}).", if r.user_id == s.user_id { "vous".to_string() } else { r.user_name.clone() }, match r.status { Status::Pending => "en attente", Status::Accepted => "acceptée", _ => "disponible" })));
        }
        if !s.admin {
            let n = st.recent_requests(&s.user_id, t) as u32;
            if n >= limit {
                let oldest = st.requests.iter().filter(|r| r.user_id == s.user_id && t.saturating_sub(r.created) < store::WEEK).map(|r| r.created).min().unwrap_or(t);
                let days = ((oldest + store::WEEK).saturating_sub(t) + 86399) / 86400;
                return Err(ApiErr(StatusCode::TOO_MANY_REQUESTS, format!("Vous avez atteint la limite de {limit} demandes par semaine. Réessayez dans {days} jour(s).")));
            }
        }
        let r = Request { id: st.new_id(), user_id: s.user_id.clone(), user_name: s.name.clone(), media, tmdb_id: b.id, title: hit.title.clone(), year: hit.year, poster: hit.poster.clone(), created: t, status: Status::Pending, message: String::new(), decided: None };
        st.requests.push(r.clone());
        Ok(r)
    });
    let r = res?;
    let (cfg, sec) = (app.cfg.read().await.clone(), app.secrets.read().await.clone());
    let msg = format!("{} demande « {} »{}", r.user_name, r.title, r.year.map(|y| format!(" ({y})")).unwrap_or_default());
    if let Err(e) = notify::send(&cfg, &sec, "Nouvelle demande Plex", &msg).await {
        eprintln!("notification : {e}");
    }
    Ok(Json(json!({ "ok": true, "id": r.id })))
}

/// Avancement d'une demande : téléchargement, copie, heure estimée sur Plex.
async fn progress_of(app: &App, cfg: &Config, t: &Torrent, tors: &QCache) -> Value {
    let tor = tors.tors.iter().find(|x| x.has_tag(&t.tag));
    let copy = app.copies.lock().unwrap().get(&t.id).map(|c| (c.bytes, c.started.elapsed().as_secs_f64().max(0.5)));
    let total: u64 = t.plan.iter().map(|p| p.size).sum();
    let copied = copy.map(|c| c.0).unwrap_or(t.copied_bytes);
    let (percent, label, download_left) = match t.phase {
        Phase::Download => {
            let p = tor.map(|x| x.progress).unwrap_or(0.0);
            (p * 0.9, if tor.is_none() { "En attente de qBittorrent".to_string() } else { qbit::state_label(&tor.unwrap().state).to_string() }, tor.and_then(|x| x.eta_secs()))
        }
        Phase::Waiting => (0.9, "Téléchargé, transfert à venir".into(), Some(0)),
        Phase::Copying => (0.9 + 0.1 * if total > 0 { copied as f64 / total as f64 } else { 0.0 }, "Transfert vers la bibliothèque".into(), Some(0)),
        Phase::Copied => (1.0, if t.adult { "Transféré (dossier séparé)".into() } else { "Transféré, analyse par la bibliothèque".into() }, Some(0)),
        Phase::Done => (1.0, "Disponible".into(), Some(0)),
        Phase::Error => (0.0, "Problème".into(), None),
    };
    let eta = if matches!(t.phase, Phase::Done | Phase::Error) {
        None
    } else {
        transfer::eta_plex(cfg, &transfer::EtaInput { now: now(), download_left, copy_left: total.saturating_sub(copied), copy_rate: copy.map(|c| c.0 as f64 / c.1), copied_at: t.copy_finished })
    };
    json!({ "phase": t.phase, "label": label, "percent": (percent * 1000.0).round() / 10.0, "eta_plex": eta, "speed": tor.map(|x| x.dlspeed) })
}

async fn my_requests(State(app): State<A>, h: HeaderMap) -> Res {
    let s = need_user(&app, &h)?;
    let (cfg, q) = (app.cfg.read().await.clone(), app.qcache.read().await.clone());
    let (reqs, tors, limit_used) = app.store.read(|st| (st.requests.iter().filter(|r| r.user_id == s.user_id).cloned().collect::<Vec<_>>(), st.torrents.clone(), st.recent_requests(&s.user_id, now())));
    let mut out = vec![];
    for r in reqs.iter().rev() {
        let mut v = json!({ "id": r.id, "media": r.media, "tmdb_id": r.tmdb_id, "title": r.title, "year": r.year, "poster": poster_url(&r.poster), "created": r.created, "status": r.status, "message": r.message });
        // L'utilisateur ne voit jamais le nom du fichier ni les détails de qBittorrent : seulement l'avancement.
        if let Some(t) = tors.iter().find(|t| t.request_id == Some(r.id) && t.phase != Phase::Done) {
            v["progress"] = progress_of(&app, &cfg, t, &q).await;
        }
        out.push(v);
    }
    Ok(Json(json!({ "requests": out, "limit": cfg.requests.limit_per_week, "used": limit_used })))
}

// ───────────────────────── administration ─────────────────────────

async fn admin_requests(State(app): State<A>, h: HeaderMap) -> Res {
    need_admin(&app, &h)?;
    let (reqs, tors) = app.store.read(|st| (st.requests.clone(), st.torrents.clone()));
    let out: Vec<Value> = reqs
        .iter()
        .rev()
        .map(|r| json!({ "id": r.id, "user": r.user_name, "media": r.media, "tmdb_id": r.tmdb_id, "title": r.title, "year": r.year, "poster": poster_url(&r.poster), "created": r.created, "status": r.status, "message": r.message, "adult": app.store.read(|s| s.is_adult(r.media, r.tmdb_id)), "has_torrent": tors.iter().any(|t| t.request_id == Some(r.id)) }))
        .collect();
    Ok(Json(json!({ "requests": out })))
}

#[derive(Deserialize)]
struct Decide {
    status: String,
    #[serde(default)]
    message: String,
}

async fn decide(State(app): State<A>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<Decide>) -> Res {
    need_admin(&app, &h)?;
    let st = match b.status.as_str() {
        "accepted" => Status::Accepted,
        "refused" => Status::Refused,
        _ => return Err(bad("statut inconnu")),
    };
    let ok = app.store.update(|s| match s.requests.iter_mut().find(|r| r.id == id) {
        Some(r) if r.status != Status::Available => {
            r.status = st;
            r.message = b.message.trim().chars().take(300).collect();
            r.decided = Some(now());
            true
        }
        _ => false,
    });
    if ok {
        Ok(Json(json!({ "ok": true })))
    } else {
        Err(bad("Demande introuvable ou déjà disponible."))
    }
}

#[derive(Deserialize)]
struct AdultBody {
    media: String,
    id: u64,
    adult: bool,
}

async fn set_adult(State(app): State<A>, h: HeaderMap, Json(b): Json<AdultBody>) -> Res {
    need_admin(&app, &h)?;
    let media = Media::parse(&b.media).ok_or_else(|| bad("type inconnu"))?;
    let d = app.tmdb.read().await.clone().detail(media, b.id).await.map_err(unavailable)?;
    app.store.update(|s| {
        if b.adult {
            s.adult.insert(key(media, b.id), AdultMark { title: d.hit.title.clone(), at: now() });
        } else {
            s.adult.remove(&key(media, b.id));
        }
    });
    Ok(Json(json!({ "ok": true })))
}

async fn list_adult(State(app): State<A>, h: HeaderMap) -> Res {
    need_admin(&app, &h)?;
    let v: Vec<Value> = app.store.read(|s| s.adult.iter().map(|(k, m)| json!({ "key": k, "title": m.title, "at": m.at })).collect());
    Ok(Json(json!({ "adult": v })))
}

async fn admin_refresh(State(app): State<A>, h: HeaderMap) -> Res {
    need_admin(&app, &h)?;
    app.refresh_libraries().await;
    Ok(Json(json!({ "ok": true })))
}

async fn plex_search(State(app): State<A>, h: HeaderMap, Query(q): Query<SearchQ>) -> Res {
    need_admin(&app, &h)?;
    let idx = app.lib.read().await;
    let v: Vec<Value> = idx.search_titles(&q.q).into_iter().map(|(m, tmdb, i)| json!({ "media": m, "tmdb": tmdb, "rating_key": i.id, "title": i.title, "year": i.year })).collect();
    Ok(Json(json!({ "items": v })))
}

#[derive(Deserialize)]
struct LinkBody {
    media: String,
    id: u64,
    #[serde(default)]
    rating_key: String,
    #[serde(default)]
    title: String,
}

/// Lie à la main un titre TMDB à un élément Plex mal identifié (ou supprime le lien si `rating_key` est vide).
async fn link(State(app): State<A>, h: HeaderMap, Json(b): Json<LinkBody>) -> Res {
    need_admin(&app, &h)?;
    let media = Media::parse(&b.media).ok_or_else(|| bad("type inconnu"))?;
    app.store.update(|s| {
        if b.rating_key.is_empty() {
            s.links.remove(&key(media, b.id));
        } else {
            s.links.insert(key(media, b.id), ManualLink { rating_key: b.rating_key.clone(), title: b.title.clone() });
        }
    });
    app.sync_requests().await;
    Ok(Json(json!({ "ok": true })))
}

// ───────────────────────── qBittorrent ─────────────────────────

/// Relit qBittorrent et fait avancer les téléchargements suivis. Appelé en tâche de fond.
pub async fn poll_torrents(app: &A) {
    let (cfg, q) = (app.cfg.read().await.clone(), app.qbit.read().await.clone());
    let tracked = app.store.read(|s| s.torrents.iter().any(|t| !matches!(t.phase, Phase::Done | Phase::Error)));
    let mut cache = app.qcache.read().await.clone();
    // Sans suivi en cours, on ne relit que de temps en temps (page d'administration ouverte).
    if !tracked && now().saturating_sub(cache.at) < 20 {
        return;
    }
    match q.list().await {
        Ok(t) => {
            cache.tors = t;
            cache.error = None;
            if let Ok((v, c)) = q.status().await {
                cache.version = v;
                cache.connection = c;
            }
        }
        Err(e) => cache.error = Some(e.to_string()),
    }
    cache.at = now();
    *app.qcache.write().await = cache.clone();
    if cache.error.is_some() {
        return;
    }

    let ids: Vec<u64> = app.store.read(|s| s.torrents.iter().filter(|t| matches!(t.phase, Phase::Download | Phase::Waiting | Phase::Copying | Phase::Copied)).map(|t| t.id).collect());
    for id in ids {
        let Some(t) = app.store.read(|s| s.torrents.iter().find(|t| t.id == id).cloned()) else { continue };
        let tor = cache.tors.iter().find(|x| x.has_tag(&t.tag)).cloned();
        match t.phase {
            Phase::Download => {
                let Some(tor) = tor else {
                    // Retiré à la main dans qBittorrent : on le signale au lieu d'attendre indéfiniment.
                    if now().saturating_sub(t.added) > 120 {
                        app.store.update(|s| {
                            if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
                                x.phase = Phase::Error;
                                x.error = "Ce téléchargement n'existe plus dans qBittorrent.".into();
                            }
                        });
                    }
                    continue;
                };
                app.store.update(|s| {
                    if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
                        x.hash = Some(tor.hash.clone());
                    }
                });
                if tor.complete() {
                    prepare_transfer(app, &cfg, id, &t, &tor).await;
                }
            }
            Phase::Waiting if !cfg.essai && t.error.is_empty() => {
                if let Some(tor) = tor {
                    prepare_transfer(app, &cfg, id, &t, &tor).await;
                }
            }
            Phase::Copying => {
                let b = app.copies.lock().unwrap().get(&id).map(|c| c.bytes);
                if let Some(b) = b {
                    app.store.update(|s| {
                        if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
                            x.copied_bytes = b;
                        }
                    });
                }
            }
            Phase::Copied => {
                let mark_done = match (t.media, t.tmdb_id) {
                    // Un titre adulte est rangé hors de la bibliothèque partagée : il ne « devient » jamais disponible.
                    (Some(m), Some(tid)) if !t.adult => app.find(&app.lib, m, tid, &[t.title.as_str()], None).await.is_some(),
                    _ => false,
                };
                if mark_done {
                    app.store.update(|s| {
                        if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
                            x.phase = Phase::Done;
                        }
                    });
                }
            }
            _ => {}
        }
    }
}

/// Téléchargement terminé : calcule le plan de copie ; copie pour de vrai seulement hors essai à blanc.
async fn prepare_transfer(app: &A, cfg: &Config, id: u64, t: &Torrent, tor: &Tor) {
    let dest = if t.adult { cfg.transfer.adult_dir.clone() } else { cfg.transfer.arrival_dir.clone() };
    let set_err = |app: &A, msg: String| {
        app.store.update(|s| {
            if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
                x.phase = Phase::Waiting;
                x.error = msg;
            }
        })
    };
    if dest.is_empty() {
        let msg = if t.adult { "Dossier adulte non réglé (Réglages)." } else { "Dossier d'arrivée de kesal-rangeur non réglé (Réglages)." };
        set_err(app, msg.into());
        return;
    }
    let content = transfer::map_path(cfg, &tor.content_path);
    let plan = match transfer::plan(&content, std::path::Path::new(&dest)) {
        Ok(p) => p,
        Err(e) => return set_err(app, e),
    };
    let start = !cfg.essai;
    app.store.update(|s| {
        if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
            x.plan = plan.clone();
            x.error.clear();
            x.phase = if start { Phase::Copying } else { Phase::Waiting };
            if start {
                x.copy_started = Some(now());
                x.copied_bytes = 0;
            }
        }
    });
    if !start {
        return;
    }
    app.copies.lock().unwrap().insert(id, CopyProg { bytes: 0, started: Instant::now() });
    let app2 = app.clone();
    tokio::task::spawn_blocking(move || {
        let res = transfer::run_copy(&plan, |n| {
            if let Some(c) = app2.copies.lock().unwrap().get_mut(&id) {
                c.bytes = n;
            }
        });
        app2.copies.lock().unwrap().remove(&id);
        app2.store.update(|s| {
            if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
                match res {
                    Ok(()) => {
                        x.phase = Phase::Copied;
                        x.copy_finished = Some(now());
                        x.copied_bytes = x.plan.iter().map(|p| p.size).sum();
                        x.copied_for_real = true;
                    }
                    Err(e) => {
                        x.phase = Phase::Waiting;
                        x.error = e;
                    }
                }
            }
        });
    });
}

async fn admin_torrents(State(app): State<A>, h: HeaderMap) -> Res {
    need_admin(&app, &h)?;
    let (cfg, q) = (app.cfg.read().await.clone(), app.qcache.read().await.clone());
    let tors = app.store.read(|s| s.torrents.clone());
    let mut out = vec![];
    for t in tors.iter().rev() {
        let tor = q.tors.iter().find(|x| x.has_tag(&t.tag));
        let mut v = json!({
            "id": t.id, "title": t.title, "adult": t.adult, "request_id": t.request_id, "added": t.added, "error": t.error,
            "name": tor.map(|x| x.name.clone()), "state": tor.map(|x| qbit::state_label(&x.state)), "hash": t.hash,
            "plan": { "files": t.plan.len(), "bytes": t.plan.iter().map(|p| p.size).sum::<u64>(), "list": t.plan.iter().take(30).map(|p| json!({"src": p.src, "dst": p.dst, "size": p.size})).collect::<Vec<_>>() },
            "simulated": cfg.essai && matches!(t.phase, Phase::Waiting),
        });
        v["progress"] = progress_of(&app, &cfg, t, &q).await;
        out.push(v);
    }
    Ok(Json(json!({ "torrents": out, "qbit": { "error": q.error, "version": q.version, "connection": q.connection, "at": q.at }, "essai": cfg.essai })))
}

/// Vérifie que qBittorrent répond ET a des connexions (sinon : VPN tombé, on n'envoie rien).
async fn guard_vpn(app: &App) -> Result<(), ApiErr> {
    let (cfg, q) = (app.cfg.read().await.clone(), app.qbit.read().await.clone());
    let (_, conn) = q.status().await.map_err(|e| unavailable(format!("Rien n'a été envoyé. {e}")))?;
    if cfg.qbittorrent.require_connected && conn == "disconnected" {
        return Err(unavailable("Rien n'a été envoyé : qBittorrent n'a aucune connexion (le VPN est tombé ?). Réessayez quand le VPN est revenu."));
    }
    qbit::vpn_check(&cfg.qbittorrent.vpn_status_url).await.map_err(|e| unavailable(format!("Rien n'a été envoyé : {e}.")))?;
    Ok(())
}

async fn add_torrent(State(app): State<A>, h: HeaderMap, mut mp: Multipart) -> Res {
    need_admin(&app, &h)?;
    let (mut link, mut file, mut request_id, mut media, mut tmdb_id, mut title, mut adult) = (None::<String>, None::<(String, Vec<u8>)>, None::<u64>, None::<Media>, None::<u64>, String::new(), false);
    while let Some(f) = mp.next_field().await.map_err(|e| bad(e.to_string()))? {
        let name = f.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                let fname = f.file_name().unwrap_or("fichier.torrent").to_string();
                let bytes = f.bytes().await.map_err(|e| bad(e.to_string()))?;
                if !bytes.is_empty() {
                    if bytes.len() > 5_000_000 || bytes[0] != b'd' {
                        return Err(bad("Ce fichier n'est pas un .torrent valide."));
                    }
                    file = Some((fname, bytes.to_vec()));
                }
            }
            _ => {
                let t = f.text().await.map_err(|e| bad(e.to_string()))?;
                match name.as_str() {
                    "link" if !t.trim().is_empty() => link = Some(qbit::validate_source(&t).map_err(bad)?),
                    "request_id" => request_id = t.trim().parse().ok(),
                    "media" => media = Media::parse(t.trim()),
                    "tmdb_id" => tmdb_id = t.trim().parse().ok(),
                    "title" => title = t.trim().chars().take(200).collect(),
                    "adult" => adult = t == "true" || t == "on" || t == "1",
                    _ => {}
                }
            }
        }
    }
    if link.is_none() && file.is_none() {
        return Err(bad("Collez un lien magnet / une adresse .torrent, ou choisissez un fichier .torrent."));
    }
    // Les informations d'une demande l'emportent sur ce que le formulaire dit.
    if let Some(rid) = request_id {
        let r = app.store.read(|s| s.requests.iter().find(|r| r.id == rid).cloned()).ok_or_else(|| bad("Demande introuvable."))?;
        media = Some(r.media);
        tmdb_id = Some(r.tmdb_id);
        title = r.title.clone();
        adult = adult || app.store.read(|s| s.is_adult(r.media, r.tmdb_id));
    } else if let (Some(m), Some(i)) = (media, tmdb_id) {
        adult = adult || app.store.read(|s| s.is_adult(m, i));
    }
    if title.is_empty() {
        title = "Sans titre".into();
    }
    guard_vpn(&app).await?;
    let (cfg, q) = (app.cfg.read().await.clone(), app.qbit.read().await.clone());
    let id = app.store.update(|s| s.new_id());
    let tag = format!("kd-{id}");
    let mut tags = tag.clone();
    if let Some(r) = request_id {
        tags.push_str(&format!(",demande-{r}"));
    }
    if adult {
        tags.push_str(",adulte");
    }
    q.add(link.as_deref(), file.as_ref().map(|(n, b)| (n.as_str(), b.clone())), &tags, &cfg.qbittorrent.save_path).await.map_err(|e| unavailable(e.to_string()))?;
    app.store.update(|s| {
        s.torrents.push(Torrent { id, tag, request_id, media, tmdb_id, title, adult, added: now(), hash: None, phase: Phase::Download, plan: vec![], copied_bytes: 0, copy_started: None, copy_finished: None, error: String::new(), copied_for_real: false });
        if let Some(r) = s.requests.iter_mut().find(|r| Some(r.id) == request_id) {
            if r.status == Status::Pending {
                r.status = Status::Accepted;
            }
        }
    });
    Ok(Json(json!({ "ok": true, "id": id })))
}

#[derive(Deserialize)]
struct Action {
    action: String,
}

async fn torrent_action(State(app): State<A>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<Action>) -> Res {
    need_admin(&app, &h)?;
    let t = app.store.read(|s| s.torrents.iter().find(|t| t.id == id).cloned()).ok_or_else(|| bad("Introuvable."))?;
    let q = app.qbit.read().await.clone();
    let hash = || t.hash.clone().ok_or_else(|| bad("qBittorrent n'a pas encore pris ce téléchargement."));
    match b.action.as_str() {
        "pause" => q.pause(&hash()?).await.map_err(|e| unavailable(e.to_string()))?,
        "resume" => q.resume(&hash()?).await.map_err(|e| unavailable(e.to_string()))?,
        "remove" => {
            // Retire de qBittorrent (fichiers conservés) et de notre suivi.
            if let Some(h) = &t.hash {
                q.remove(h).await.map_err(|e| unavailable(e.to_string()))?;
            }
            app.store.update(|s| s.torrents.retain(|x| x.id != id));
        }
        "forget" => app.store.update(|s| s.torrents.retain(|x| x.id != id)),
        "retry" => app.store.update(|s| {
            if let Some(x) = s.torrents.iter_mut().find(|x| x.id == id) {
                x.error.clear();
                if x.phase == Phase::Error {
                    x.phase = Phase::Download;
                    x.added = now();
                }
            }
        }),
        _ => return Err(bad("action inconnue")),
    }
    poll_torrents(&app).await;
    Ok(Json(json!({ "ok": true })))
}

// ───────────────────────── réglages ─────────────────────────

async fn get_settings(State(app): State<A>, h: HeaderMap) -> Res {
    need_admin(&app, &h)?;
    let cfg = app.cfg.read().await.clone();
    let s = app.secrets.read().await.clone();
    Ok(Json(json!({
        "config": cfg,
        "secrets_set": { "tmdb": !s.tmdb.is_empty(), "plex": !s.plex.is_empty(), "jellyfin": !s.jellyfin.is_empty(), "qbittorrent": !s.qbittorrent.is_empty(), "homeassistant": !s.homeassistant.is_empty() },
    })))
}

#[derive(Deserialize)]
struct SettingsBody {
    config: Config,
    #[serde(default)]
    secrets: HashMap<String, String>,
}

async fn save_settings(State(app): State<A>, h: HeaderMap, Json(b): Json<SettingsBody>) -> Res {
    need_admin(&app, &h)?;
    let mut cfg = b.config;
    // Le dossier de données ne se change pas depuis l'interface (il contient les secrets).
    cfg.data_dir = app.cfg.read().await.data_dir.clone();
    cfg.requests.limit_per_week = cfg.requests.limit_per_week.clamp(0, 1000);
    let mut sec = app.secrets.read().await.clone();
    for (k, v) in b.secrets {
        let v = v.trim().to_string();
        if v.is_empty() {
            continue; // vide = on garde l'ancien
        }
        match k.as_str() {
            "tmdb" => sec.tmdb = v,
            "plex" => sec.plex = v,
            "jellyfin" => sec.jellyfin = v,
            "qbittorrent" => sec.qbittorrent = v,
            "homeassistant" => sec.homeassistant = v,
            _ => {}
        }
    }
    if cfg.media_server != "jellyfin" {
        cfg.media_server = "plex".into();
    }
    if cfg.media_server != app.cfg.read().await.media_server {
        *app.lib.write().await = Index::default(); // plus rien de l'ancien serveur
    }
    cfg.save(&app.cfg_path).map_err(|e| bad(e.to_string()))?;
    sec.save(&cfg.data_dir).map_err(|e| bad(e.to_string()))?;
    *app.cfg.write().await = cfg;
    *app.secrets.write().await = sec;
    app.rebuild_clients().await;
    app.refresh_libraries().await;
    Ok(Json(json!({ "ok": true })))
}

async fn admin_status(State(app): State<A>, h: HeaderMap) -> Res {
    need_admin(&app, &h)?;
    let cfg = app.cfg.read().await.clone();
    let p = app.lib.read().await.clone();
    let q = app.qbit.read().await.clone();
    let qs = match q.status().await {
        Ok((v, c)) => json!({ "ok": true, "version": v, "connection": c }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    };
    let dir = |d: &str| -> Value {
        if d.is_empty() {
            json!({ "set": false })
        } else {
            json!({ "set": true, "exists": std::path::Path::new(d).is_dir() })
        }
    };
    Ok(Json(json!({
        "library": { "server": cfg.media_server, "count": p.count(), "built": p.built, "error": p.error },
        "qbittorrent": qs,
        "arrival_dir": dir(&cfg.transfer.arrival_dir), "adult_dir": dir(&cfg.transfer.adult_dir),
        "essai": cfg.essai,
    })))
}

// ───────────────────────── fichiers de l'interface ─────────────────────────

async fn index_html() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}
async fn app_js() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/app.js"))
}
async fn style_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../web/style.css"))
}
async fn healthz() -> &'static str {
    "ok"
}

pub fn router(app: A) -> Router {
    Router::new()
        .route("/", get(index_html))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/healthz", get(healthz))
        .route("/api/auth/start", post(auth_start))
        .route("/api/auth/poll", get(auth_poll))
        .route("/api/auth/jellyfin", post(auth_jellyfin))
        .route("/api/auth/logout", post(logout))
        .route("/api/me", get(me))
        .route("/api/search", get(search))
        .route("/api/title/:media/:id", get(title))
        .route("/api/requests", post(create_request))
        .route("/api/requests/mine", get(my_requests))
        .route("/api/admin/requests", get(admin_requests))
        .route("/api/admin/requests/:id/decide", post(decide))
        .route("/api/admin/adult", get(list_adult).post(set_adult))
        .route("/api/admin/refresh", post(admin_refresh))
        .route("/api/admin/plex-search", get(plex_search))
        .route("/api/admin/link", post(link))
        .route("/api/admin/torrents", get(admin_torrents))
        .route("/api/admin/torrents/add", post(add_torrent).layer(DefaultBodyLimit::max(6_000_000)))
        .route("/api/admin/torrents/:id/action", post(torrent_action))
        .route("/api/admin/settings", get(get_settings).post(save_settings))
        .route("/api/admin/status", get(admin_status))
        .layer(middleware::from_fn_with_state(app.clone(), origin_guard))
        .layer(middleware::map_response(|mut r: Response| async move {
            let h = r.headers_mut();
            h.insert("x-content-type-options", "nosniff".parse().unwrap());
            h.insert("x-frame-options", "DENY".parse().unwrap());
            h.insert("referrer-policy", "same-origin".parse().unwrap());
            h.entry(header::CACHE_CONTROL).or_insert("no-store".parse().unwrap());
            r
        }))
        .with_state(app)
}

pub async fn serve(cfg_path: std::path::PathBuf, bind: String) -> anyhow::Result<()> {
    let app = App::new(cfg_path).await?;
    let a = app.clone();
    tokio::spawn(async move {
        let mut last_lib = 0u64;
        loop {
            let every = a.cfg.read().await.refresh_minutes.max(1) * 60;
            if now().saturating_sub(last_lib) >= every {
                a.refresh_libraries().await;
                last_lib = now();
            }
            poll_torrents(&a).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
    let listener = tokio::net::TcpListener::bind(&bind).await.map_err(|e| anyhow::anyhow!("impossible d'écouter sur {bind} : {e}"))?;
    println!("kesal-demandes {} — http://{bind}", env!("CARGO_PKG_VERSION"));
    axum::serve(listener, router(app)).await?;
    Ok(())
}
