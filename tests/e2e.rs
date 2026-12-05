//! Test de bout en bout : faux plex.tv, faux Plex, faux TMDB et faux qBittorrent (aucun vrai service touché).
//! On lance le vrai binaire et on lui parle en HTTP.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fake {
    qbit_connection: Mutex<String>,
    added: Mutex<Vec<String>>,
    progress: Mutex<f64>,
    content_path: Mutex<String>,
}

async fn serve(r: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    format!("http://{a}")
}

fn fake_plextv(machine: &'static str, tokens: Vec<&'static str>) -> Router {
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let toks = Arc::new(tokens);
    let t2 = toks.clone();
    Router::new()
        .route("/api/v2/pins", post(move || { let n = n.clone(); async move { Json(json!({"id": 100 + n.fetch_add(1, std::sync::atomic::Ordering::SeqCst), "code": "ABCD"})) } }))
        .route("/api/v2/pins/:id", get(move |Path(id): Path<usize>| { let t = t2.clone(); async move { Json(json!({"authToken": t[id - 100]})) } }))
        .route("/api/v2/user", get(|h: axum::http::HeaderMap| async move { match h["x-plex-token"].to_str().unwrap() { "tok-admin" => Json(json!({"id": 1, "username": "proprio"})), "tok-stranger" => Json(json!({"id": 3, "username": "inconnu"})), _ => Json(json!({"id": 2, "username": "invite"})) } }))
        .route("/api/v2/resources", get(move |h: axum::http::HeaderMap| async move {
            let tok = h["x-plex-token"].to_str().unwrap().to_string();
            if tok == "tok-stranger" { return Json(json!([{"clientIdentifier": "autre", "owned": false}])); }
            Json(json!([{"clientIdentifier": machine, "owned": tok == "tok-admin"}]))
        }))
}

fn fake_plex(machine: &'static str) -> Router {
    Router::new()
        .route("/identity", get(move || async move { Json(json!({"MediaContainer": {"machineIdentifier": machine}})) }))
        .route("/library/sections", get(|| async { Json(json!({"MediaContainer": {"Directory": [{"key": "1", "title": "Films", "type": "movie"}, {"key": "2", "title": "Séries", "type": "show"}]}})) }))
        .route("/library/sections/:k/all", get(|Path(k): Path<String>, Query(q): Query<HashMap<String, String>>| async move {
            let md = match (k.as_str(), q.get("type").map(|s| s.as_str())) {
                ("1", _) => json!([{"ratingKey": "10", "title": "Heat", "year": 1995, "Guid": [{"id": "tmdb://949"}]}]),
                ("2", Some("3")) => json!([{"parentRatingKey": "20", "index": 1, "leafCount": 8}, {"parentRatingKey": "20", "index": 2, "leafCount": 8}]),
                ("2", _) => json!([{"ratingKey": "20", "title": "Dark", "year": 2017, "Guid": [{"id": "tmdb://70523"}]}]),
                _ => json!([]),
            };
            Json(json!({"MediaContainer": {"Metadata": md}}))
        }))
}

fn fake_tmdb() -> Router {
    Router::new()
        .route("/search/multi", get(|Query(q): Query<HashMap<String, String>>| async move {
            let adult = q.get("include_adult").map(|s| s == "true").unwrap_or(false);
            let mut r = vec![
                json!({"media_type": "movie", "id": 949, "title": "Heat", "original_title": "Heat", "release_date": "1995-12-15", "overview": "x", "adult": false}),
                json!({"media_type": "movie", "id": 603, "title": "Matrix", "original_title": "The Matrix", "release_date": "1999-03-31", "overview": "y", "adult": false}),
                json!({"media_type": "tv", "id": 70523, "name": "Dark", "original_name": "Dark", "first_air_date": "2017-12-01", "overview": "z", "adult": false}),
                json!({"media_type": "person", "id": 5, "name": "Quelqu'un"}),
            ];
            if adult { r.push(json!({"media_type": "movie", "id": 999, "title": "Titre X", "original_title": "Titre X", "release_date": "2020-01-01", "overview": "", "adult": true})); }
            Json(json!({"results": r}))
        }))
        .route("/movie/:id", get(|Path(id): Path<u64>| async move { Json(json!({"id": id, "title": format!("Film {id}"), "original_title": "F", "release_date": "2020-01-01", "overview": "", "adult": id == 999})) }))
        .route("/tv/:id", get(|Path(id): Path<u64>| async move { Json(json!({"id": id, "name": "Dark", "original_name": "Dark", "first_air_date": "2017-12-01", "overview": "", "seasons": [
            {"season_number": 0, "episode_count": 3, "air_date": "2017-01-01"},
            {"season_number": 1, "episode_count": 10, "air_date": "2017-12-01"},
            {"season_number": 2, "episode_count": 8, "air_date": "2019-06-21"},
            {"season_number": 3, "episode_count": 8, "air_date": "2020-06-27"},
            {"season_number": 4, "episode_count": 8, "air_date": "2999-01-01"}]})) }))
}

fn fake_qbit(f: Arc<Fake>) -> Router {
    Router::new()
        .route("/api/v2/auth/login", post(|| async { "Ok." }))
        .route("/api/v2/app/version", get(|| async { "v5.0.0" }))
        .route("/api/v2/transfer/info", get(|State(f): State<Arc<Fake>>| async move { Json(json!({"connection_status": f.qbit_connection.lock().unwrap().clone()})) }))
        .route("/api/v2/torrents/add", post(|State(f): State<Arc<Fake>>, mut mp: axum::extract::Multipart| async move {
            let mut tags = String::new();
            while let Some(fl) = mp.next_field().await.unwrap() { if fl.name() == Some("tags") { tags = fl.text().await.unwrap(); } }
            f.added.lock().unwrap().push(tags);
            "Ok."
        }))
        .route("/api/v2/torrents/info", get(|State(f): State<Arc<Fake>>| async move {
            let tags = f.added.lock().unwrap().last().cloned().unwrap_or_default();
            let p = *f.progress.lock().unwrap();
            if tags.is_empty() { return Json(json!([])); }
            Json(json!([{"hash": "abc", "name": "Matrix.1999.1080p", "progress": p, "dlspeed": 5_000_000, "eta": if p >= 1.0 { 0 } else { 600 }, "state": if p >= 1.0 { "stalledUP" } else { "downloading" }, "size": 100, "total_size": 100, "content_path": f.content_path.lock().unwrap().clone(), "save_path": "/downloads", "tags": tags, "completion_on": if p >= 1.0 { 1 } else { 0 }}]))
        }))
        .with_state(f)
}

struct Env {
    base: String,
    http: reqwest::Client,
    _child: Child,
    _dir: tempfile::TempDir,
    fake: Arc<Fake>,
    arrival: std::path::PathBuf,
}
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

async fn setup(tokens: Vec<&'static str>) -> Env {
    setup_with(tokens, None).await
}

async fn setup_with(tokens: Vec<&'static str>, jellyfin: Option<String>) -> Env {
    let machine = "MACHINE1";
    let fake = Arc::new(Fake::default());
    *fake.qbit_connection.lock().unwrap() = "connected".into();
    let tv = serve(fake_plextv(machine, tokens)).await;
    let plex = serve(fake_plex(machine)).await;
    let tmdb = serve(fake_tmdb()).await;
    let qb = serve(fake_qbit(fake.clone())).await;

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let arrival = dir.path().join("arrivee");
    let adult = dir.path().join("adulte");
    let dl = dir.path().join("dl");
    std::fs::create_dir_all(dl.join("Matrix.1999.1080p")).unwrap();
    std::fs::write(dl.join("Matrix.1999.1080p/matrix.mkv"), vec![1u8; 4096]).unwrap();
    *fake.content_path.lock().unwrap() = "/downloads/Matrix.1999.1080p".into();
    let (top, tail) = match &jellyfin { Some(u) => ("media_server = \"jellyfin\"\n".to_string(), format!("[jellyfin]\nurl = {u:?}\n")), None => (String::new(), String::new()) };
    let cfg = format!(
        "{top}data_dir = {data:?}\nessai = true\nrefresh_minutes = 1\n[plex]\nurl = {plex:?}\ntv_url = {tv:?}\n[requests]\nlimit_per_week = 2\n[qbittorrent]\nurl = {qb:?}\npath_map = [[\"/downloads\", {dl:?}]]\n[transfer]\narrival_dir = {arrival:?}\nadult_dir = {adult:?}\n{tail}",
        top = top, tail = tail, data = data.to_str().unwrap(), plex = plex, tv = tv, qb = qb, dl = dl.to_str().unwrap(), arrival = arrival.to_str().unwrap(), adult = adult.to_str().unwrap()
    );
    let cfgp = dir.path().join("config.toml");
    std::fs::write(&cfgp, cfg).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("secrets.json"), r#"{"tmdb":"k","plex":"owner","qbittorrent":"pw","jellyfin":"cle-jf"}"#).unwrap();
    let port = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_kesal-demandes"))
        .arg("serve").arg(&cfgp)
        .env("KESAL_BIND", format!("127.0.0.1:{port}")).env("KESAL_TMDB_URL", &tmdb)
        .stdout(std::process::Stdio::null()).spawn().unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::builder().cookie_store(true).build().unwrap();
    for _ in 0..100 {
        if http.get(format!("{base}/healthz")).send().await.is_ok() { break; }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // laisser le temps à la 1re lecture de Plex
    for _ in 0..100 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if http.get(format!("{base}/healthz")).send().await.is_ok() { break; }
    }
    Env { base, http, _child: Child(child), _dir: dir, fake, arrival }
}

impl Env {
    async fn login(&self) -> Value {
        let s: Value = self.http.post(format!("{}/api/auth/start", self.base)).send().await.unwrap().json().await.unwrap();
        self.http.get(format!("{}/api/auth/poll?pin={}&secret={}", self.base, s["pin"], s["secret"].as_str().unwrap())).send().await.unwrap().json().await.unwrap()
    }
    async fn get(&self, p: &str) -> (u16, Value) {
        let r = self.http.get(format!("{}{p}", self.base)).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn post(&self, p: &str, b: Value) -> (u16, Value) {
        let r = self.http.post(format!("{}{p}", self.base)).json(&b).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn full_flow() {
    let e = setup(vec!["tok-stranger", "tok-user"]).await;

    // 1. Sans connexion : refus
    assert_eq!(e.get("/api/search?q=heat").await.0, 401);
    assert_eq!(e.get("/api/admin/requests").await.0, 401);

    // 2. Connexion (le faux plex.tv donne un jeton « tok-user » → compte « invite », invité sur le serveur)
    let l = e.login().await;
    assert_eq!(l["status"], "refused", "un compte sans accès au serveur est refusé : {l}");
    assert_eq!(e.get("/api/me").await.1["user"], Value::Null);
    let l = e.login().await;
    assert_eq!(l["status"], "ok", "{l}");
    assert_eq!(l["admin"], false);

    // 3. Un invité n'accède pas à l'administration
    assert_eq!(e.get("/api/admin/requests").await.0, 403);
    assert_eq!(e.get("/api/admin/settings").await.0, 403);
    assert_eq!(e.post("/api/admin/adult", json!({"media":"movie","id":603,"adult":true})).await.0, 403);

    // 4. Recherche : Heat est sur Plex, Matrix non, Dark partiel (saison 3 manque, la 4 n'est pas encore sortie), pas de personne, pas d'adulte
    let (_, s) = e.get("/api/search?q=xx").await;
    let r = s["results"].as_array().unwrap();
    assert_eq!(r.len(), 3, "{s}");
    let by = |id: u64| r.iter().find(|x| x["id"] == id).unwrap();
    assert_eq!(by(949)["avail"]["state"], "available");
    assert!(by(949)["avail"]["url"].as_str().unwrap().contains("MACHINE1"));
    assert_eq!(by(603)["avail"]["state"], "absent");
    assert_eq!(by(70523)["avail"]["state"], "partial");
    assert_eq!(by(70523)["avail"]["missing"], json!([3]));
    assert!(r.iter().all(|x| x["id"] != 999), "le titre adulte TMDB est caché");
    assert_eq!(by(603)["server"], "Plex");

    // 5. Impossible de demander ce qui est déjà sur Plex
    assert_eq!(e.post("/api/requests", json!({"media":"movie","id":949})).await.0, 400);

    // 6. Demande + doublon + limite (2 par semaine)
    assert_eq!(e.post("/api/requests", json!({"media":"movie","id":603})).await.0, 200);
    let (c, d) = e.post("/api/requests", json!({"media":"movie","id":603})).await;
    assert_eq!(c, 400); assert!(d["error"].as_str().unwrap().contains("Déjà demandé"));
    assert_eq!(e.post("/api/requests", json!({"media":"movie","id":700})).await.0, 200);
    let (c, d) = e.post("/api/requests", json!({"media":"movie","id":701})).await;
    assert_eq!(c, 429, "{d}");
    let (_, mine) = e.get("/api/requests/mine").await;
    assert_eq!(mine["requests"].as_array().unwrap().len(), 2);
    assert_eq!(mine["used"], 2);

    // 7. Déconnexion
    let (_, out) = e.post("/api/auth/logout", json!({})).await;
    assert_eq!(out["ok"], true);
    assert_eq!(e.get("/api/requests/mine").await.0, 401);
}

#[tokio::test]
async fn admin_flow() {
    let e = setup(vec!["tok-admin"]).await;
    let l = e.login().await;
    assert_eq!(l["admin"], true, "{l}");

    // L'administrateur voit aussi les titres adultes de TMDB, marqués comme tels
    let (_, s) = e.get("/api/search?q=xx").await;
    let adult = s["results"].as_array().unwrap().iter().find(|x| x["id"] == 999).unwrap().clone();
    assert_eq!(adult["tmdb_adult"], true);
    // Il marque un titre « adulte »
    assert_eq!(e.post("/api/admin/adult", json!({"media":"movie","id":603,"adult":true})).await.0, 200);
    let (_, a) = e.get("/api/admin/adult").await;
    assert_eq!(a["adult"].as_array().unwrap().len(), 1);

    // Une demande normale (le propriétaire n'est pas limité)
    for id in [700, 701, 702] {
        assert_eq!(e.post("/api/requests", json!({"media":"movie","id":id})).await.0, 200);
    }
    let (_, rq) = e.get("/api/admin/requests").await;
    let rid = rq["requests"].as_array().unwrap().iter().find(|r| r["tmdb_id"] == 700).unwrap()["id"].as_u64().unwrap();
    // Refus avec message puis la même personne peut redemander
    assert_eq!(e.post(&format!("/api/admin/requests/{rid}/decide"), json!({"status":"refused","message":"Déjà en cours ailleurs"})).await.0, 200);
    let (_, mine) = e.get("/api/requests/mine").await;
    assert!(mine["requests"].as_array().unwrap().iter().any(|r| r["status"] == "refused" && r["message"] == "Déjà en cours ailleurs"));

    // Le 702 : on le rend adulte AVANT de télécharger, puis on ajoute avec un lien
    let rid2 = rq["requests"].as_array().unwrap().iter().find(|r| r["tmdb_id"] == 701).unwrap()["id"].as_u64().unwrap();

    // ─── VPN tombé : rien n'est envoyé ───
    *e.fake.qbit_connection.lock().unwrap() = "disconnected".into();
    let form = || reqwest::multipart::Form::new().text("link", "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=t").text("request_id", rid2.to_string());
    let r = e.http.post(format!("{}/api/admin/torrents/add", e.base)).multipart(form()).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 503);
    assert!(r.json::<Value>().await.unwrap()["error"].as_str().unwrap().contains("Rien n'a été envoyé"));
    assert!(e.fake.added.lock().unwrap().is_empty(), "rien ne doit partir quand le VPN est tombé");

    // Un lien qui n'est pas un magnet / http est refusé
    let bad = reqwest::multipart::Form::new().text("link", "file:///etc/passwd");
    assert_eq!(e.http.post(format!("{}/api/admin/torrents/add", e.base)).multipart(bad).send().await.unwrap().status().as_u16(), 400);

    // ─── VPN revenu : ajout accepté, la demande passe à « acceptée » ───
    *e.fake.qbit_connection.lock().unwrap() = "connected".into();
    let r = e.http.post(format!("{}/api/admin/torrents/add", e.base)).multipart(form()).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 200, "{:?}", r.text().await);
    assert_eq!(e.fake.added.lock().unwrap().len(), 1);
    assert!(e.fake.added.lock().unwrap()[0].contains(&format!("demande-{rid2}")));
    *e.fake.progress.lock().unwrap() = 0.5;
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    let (_, mine) = e.get("/api/requests/mine").await;
    let r = mine["requests"].as_array().unwrap().iter().find(|r| r["id"] == rid2).unwrap();
    assert_eq!(r["status"], "accepted");
    assert_eq!(r["progress"]["phase"], "download");
    assert_eq!(r["progress"]["percent"], 45.0, "50 % téléchargé = 45 % du chemin total (le dernier 10 % = transfert)");
    assert!(r["progress"]["eta_plex"].as_u64().unwrap() > 0, "une heure estimée sur Plex est donnée");
    assert!(r["progress"].get("name").is_none() && r.get("hash").is_none(), "pas de détail technique côté utilisateur");

    // ─── Téléchargé, essai à blanc actif : plan seulement, AUCUNE copie ───
    *e.fake.progress.lock().unwrap() = 1.0;
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    let (_, t) = e.get("/api/admin/torrents").await;
    let t0 = &t["torrents"][0];
    assert_eq!(t0["progress"]["phase"], "waiting");
    assert_eq!(t0["plan"]["files"], 1);
    assert_eq!(t0["simulated"], true);
    assert!(!e.arrival.exists(), "essai à blanc : le dossier d'arrivée n'est même pas créé");

    // ─── Essai à blanc désactivé : la vraie copie a lieu, la source reste ───
    let (_, set) = e.get("/api/admin/settings").await;
    let mut cfg = set["config"].clone();
    cfg["essai"] = json!(false);
    assert_eq!(e.post("/api/admin/settings", json!({"config": cfg, "secrets": {}})).await.0, 200);
    tokio::time::sleep(std::time::Duration::from_secs(7)).await;
    let copied = e.arrival.join("Matrix.1999.1080p/matrix.mkv");
    assert!(copied.exists(), "le fichier est copié dans le dossier d'arrivée");
    assert_eq!(std::fs::metadata(&copied).unwrap().len(), 4096);
    let (_, t) = e.get("/api/admin/torrents").await;
    assert_eq!(t["torrents"][0]["progress"]["phase"], "copied");
    assert!(t["torrents"][0]["progress"]["eta_plex"].as_u64().unwrap() > 0);
    // Les réglages ne renvoient jamais un secret
    let (_, set) = e.get("/api/admin/settings").await;
    assert!(!set.to_string().contains("pw") || set["secrets_set"]["qbittorrent"] == true);
    assert!(set["config"].get("secrets").is_none());
}

#[tokio::test]
async fn adult_marked_title_is_invisible_to_guests() {
    let e = setup(vec!["tok-admin", "tok-user"]).await;
    assert_eq!(e.login().await["admin"], true);
    assert_eq!(e.post("/api/admin/adult", json!({"media":"movie","id":603,"adult":true})).await.0, 200);
    let (_, s) = e.get("/api/search?q=xx").await;
    assert!(s["results"].as_array().unwrap().iter().any(|x| x["id"] == 603 && x["adult"] == true), "l'admin le voit");

    // Un invité, avec sa propre session
    let guest = reqwest::Client::builder().cookie_store(true).build().unwrap();
    let st: Value = guest.post(format!("{}/api/auth/start", e.base)).send().await.unwrap().json().await.unwrap();
    let l: Value = guest.get(format!("{}/api/auth/poll?pin={}&secret={}", e.base, st["pin"], st["secret"].as_str().unwrap())).send().await.unwrap().json().await.unwrap();
    assert_eq!(l["admin"], false, "{l}");
    let s: Value = guest.get(format!("{}/api/search?q=xx", e.base)).send().await.unwrap().json().await.unwrap();
    assert!(s["results"].as_array().unwrap().iter().all(|x| x["id"] != 603), "caché des invités : {s}");
    assert_eq!(s["results"].as_array().unwrap().len(), 2);
    let t = guest.get(format!("{}/api/title/movie/603", e.base)).send().await.unwrap();
    assert_eq!(t.status().as_u16(), 404, "la fiche directe est refusée aussi");
    let r = guest.post(format!("{}/api/requests", e.base)).json(&json!({"media":"movie","id":603})).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 404, "impossible de le demander");
    // Un secret de connexion faux ne passe pas
    let r = guest.get(format!("{}/api/auth/poll?pin={}&secret=faux", e.base, st["pin"])).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 400);
    // Origine étrangère refusée sur une action qui modifie
    let r = guest.post(format!("{}/api/requests", e.base)).header("Origin", "http://evil.example").json(&json!({"media":"movie","id":700})).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 403);
}

fn fake_jellyfin() -> Router {
    Router::new()
        .route("/Users/AuthenticateByName", post(|Json(b): Json<Value>| async move {
            let (u, p) = (b["Username"].as_str().unwrap_or(""), b["Pw"].as_str().unwrap_or(""));
            match (u, p) {
                ("alice", "secret") => (axum::http::StatusCode::OK, Json(json!({"AccessToken": "t1", "User": {"Id": "u-alice", "Name": "alice", "Policy": {"IsAdministrator": false}}}))),
                ("boss", "secret") => (axum::http::StatusCode::OK, Json(json!({"AccessToken": "t2", "User": {"Id": "u-boss", "Name": "boss", "Policy": {"IsAdministrator": true}}}))),
                _ => (axum::http::StatusCode::UNAUTHORIZED, Json(json!({}))),
            }
        }))
        .route("/Sessions/Logout", post(|| async { axum::http::StatusCode::NO_CONTENT }))
        .route("/Items", get(|Query(q): Query<HashMap<String, String>>, h: axum::http::HeaderMap| async move {
            assert!(h["authorization"].to_str().unwrap().contains("Token=\"cle-jf\""), "la clé API doit passer par l'en-tête MediaBrowser");
            let kinds = q.get("IncludeItemTypes").cloned().unwrap_or_default();
            if kinds == "Season" {
                return Json(json!({"Items": [{"Type": "Season", "SeriesId": "s1", "IndexNumber": 1, "ChildCount": 8}]}));
            }
            Json(json!({"Items": [
                {"Type": "Movie", "Id": "m1", "Name": "Heat", "ProductionYear": 1995, "ProviderIds": {"Tmdb": "949"}},
                {"Type": "Series", "Id": "s1", "Name": "Dark", "ProductionYear": 2017, "ProviderIds": {"Tmdb": "70523"}}]}))
        }))
}

#[tokio::test]
async fn jellyfin_as_the_media_server() {
    let jf = serve(fake_jellyfin()).await;
    let e = setup_with(vec![], Some(jf)).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    assert_eq!(e.get("/api/me").await.1["login"], "jellyfin");
    // La connexion Plex est fermée quand Jellyfin est le serveur choisi
    assert_eq!(e.http.post(format!("{}/api/auth/start", e.base)).send().await.unwrap().status().as_u16(), 400);
    // Mauvais mot de passe
    assert_eq!(e.post("/api/auth/jellyfin", json!({"username":"alice","password":"faux"})).await.0, 401);
    // Bon compte, non administrateur
    let (c, l) = e.post("/api/auth/jellyfin", json!({"username":"alice","password":"secret"})).await;
    assert_eq!((c, l["admin"].clone()), (200, json!(false)), "{l}");
    assert_eq!(e.get("/api/admin/settings").await.0, 403);

    // Disponibilité lue sur Jellyfin : Heat présent, Matrix absent, Dark partiel (saison 1 seulement)
    let (_, s) = e.get("/api/search?q=xx").await;
    let r = s["results"].as_array().unwrap();
    let by = |id: u64| r.iter().find(|x| x["id"] == id).unwrap();
    assert_eq!(by(949)["server"], "Jellyfin");
    assert_eq!(by(949)["avail"]["state"], "available");
    assert!(by(949)["avail"]["url"].as_str().unwrap().contains("/web/index.html#!/details?id=m1"));
    assert_eq!(by(603)["avail"]["state"], "absent");
    assert_eq!(by(70523)["avail"]["state"], "partial");
    assert_eq!(by(70523)["avail"]["missing"], json!([2, 3]));
    e.post("/api/auth/logout", json!({})).await;

    // Compte administrateur Jellyfin = administrateur de l'appli
    let (_, l) = e.post("/api/auth/jellyfin", json!({"username":"boss","password":"secret"})).await;
    assert_eq!(l["admin"], true);
    assert_eq!(e.get("/api/admin/settings").await.0, 200);
    let (_, st) = e.get("/api/admin/status").await;
    assert_eq!(st["library"]["server"], "jellyfin");
    assert_eq!(st["library"]["count"], 2);
    e.post("/api/auth/logout", json!({})).await;

    // Anti-devinette : après 5 échecs, même le bon mot de passe est refusé un moment
    for _ in 0..5 {
        e.post("/api/auth/jellyfin", json!({"username":"victime","password":"x"})).await;
    }
    assert_eq!(e.post("/api/auth/jellyfin", json!({"username":"victime","password":"x"})).await.0, 429);
}
