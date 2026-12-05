//! Client de l'API Web de qBittorrent (v2). Réservé à l'administrateur.
//! Rien n'est jamais envoyé si qBittorrent est injoignable ou sans connexion (VPN tombé).

use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;
use tokio::sync::Mutex;

#[derive(Debug)]
pub enum QErr {
    Unreachable(String),
    Auth,
    Refused(String),
}
impl fmt::Display for QErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QErr::Unreachable(e) => write!(f, "qBittorrent est injoignable (le VPN est peut-être tombé ou le conteneur arrêté) : {e}"),
            QErr::Auth => write!(f, "qBittorrent refuse l'identifiant ou le mot de passe (Réglages)"),
            QErr::Refused(e) => write!(f, "qBittorrent a refusé : {e}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tor {
    pub hash: String,
    pub name: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub dlspeed: u64,
    #[serde(default)]
    pub eta: u64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub total_size: u64,
    #[serde(default)]
    pub content_path: String,
    #[serde(default)]
    pub save_path: String,
    #[serde(default)]
    pub tags: String,
    #[serde(default)]
    pub completion_on: i64,
}

impl Tor {
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.split(',').any(|t| t.trim() == tag)
    }
    /// Téléchargement terminé (même si le partage continue).
    pub fn complete(&self) -> bool {
        self.progress >= 0.9999 || self.completion_on > 0 && self.progress >= 1.0
    }
    /// Durée restante connue ? (qBittorrent renvoie 8 640 000 quand il ne sait pas.)
    pub fn eta_secs(&self) -> Option<u64> {
        if self.eta >= 8_640_000 {
            None
        } else {
            Some(self.eta)
        }
    }
}

/// Libellé français de l'état qBittorrent.
pub fn state_label(s: &str) -> &'static str {
    match s {
        "downloading" | "forcedDL" | "metaDL" | "forcedMetaDL" => "Téléchargement",
        "stalledDL" => "En attente de sources",
        "queuedDL" | "queuedUP" => "En file d'attente",
        "checkingDL" | "checkingUP" | "checkingResumeData" => "Vérification",
        "pausedDL" | "stoppedDL" => "En pause",
        "pausedUP" | "stoppedUP" | "uploading" | "forcedUP" | "stalledUP" => "Terminé",
        "allocating" | "moving" => "Préparation",
        "error" | "missingFiles" => "Erreur",
        _ => "Inconnu",
    }
}

/// Seuls les liens magnet et les adresses http(s) sont acceptés (jamais file:// ni autre).
pub fn validate_source(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.starts_with("magnet:?") && s.contains("xt=urn:btih:") {
        return Ok(s.to_string());
    }
    if (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_whitespace) {
        return Ok(s.to_string());
    }
    Err("Collez un lien magnet ou l'adresse d'un fichier .torrent (http/https), ou envoyez le fichier.".into())
}

pub struct Qbit {
    base: String,
    user: String,
    pass: String,
    http: reqwest::Client,
    logged: Mutex<bool>,
}

fn net(e: reqwest::Error) -> QErr {
    QErr::Unreachable(e.without_url().to_string())
}

impl Qbit {
    pub fn new(base: &str, user: &str, pass: &str) -> Qbit {
        Qbit {
            base: base.trim_end_matches('/').to_string(),
            user: user.to_string(),
            pass: pass.to_string(),
            http: reqwest::Client::builder().cookie_store(true).timeout(Duration::from_secs(15)).connect_timeout(Duration::from_secs(4)).redirect(reqwest::redirect::Policy::none()).build().unwrap(),
            logged: Mutex::new(false),
        }
    }

    async fn login(&self) -> Result<(), QErr> {
        let r = self.http.post(format!("{}/api/v2/auth/login", self.base)).form(&[("username", &self.user), ("password", &self.pass)]).send().await.map_err(net)?;
        let ok = r.status().is_success() && r.text().await.map(|t| t.trim().starts_with("Ok")).unwrap_or(false);
        *self.logged.lock().await = ok;
        if ok {
            Ok(())
        } else {
            Err(QErr::Auth)
        }
    }

    /// Envoie la requête ; se reconnecte une fois si la session a expiré (403).
    async fn send(&self, build: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder) -> Result<reqwest::Response, QErr> {
        if !*self.logged.lock().await {
            self.login().await?;
        }
        let r = build(&self.http).send().await.map_err(net)?;
        if r.status() == reqwest::StatusCode::FORBIDDEN || r.status() == reqwest::StatusCode::UNAUTHORIZED {
            self.login().await?;
            return build(&self.http).send().await.map_err(net);
        }
        Ok(r)
    }

    /// (version, connection_status) — « connected », « firewalled » ou « disconnected ».
    pub async fn status(&self) -> Result<(String, String), QErr> {
        let v = self.send(|c| c.get(format!("{}/api/v2/app/version", self.base))).await?;
        if !v.status().is_success() {
            return Err(QErr::Refused(format!("HTTP {}", v.status())));
        }
        let version = v.text().await.map_err(net)?;
        let t = self.send(|c| c.get(format!("{}/api/v2/transfer/info", self.base))).await?;
        let j: serde_json::Value = t.json().await.map_err(net)?;
        Ok((version.trim().to_string(), j["connection_status"].as_str().unwrap_or("").to_string()))
    }

    pub async fn list(&self) -> Result<Vec<Tor>, QErr> {
        let r = self.send(|c| c.get(format!("{}/api/v2/torrents/info", self.base))).await?;
        if !r.status().is_success() {
            return Err(QErr::Refused(format!("HTTP {}", r.status())));
        }
        r.json().await.map_err(net)
    }

    /// Ajoute un lien (magnet / .torrent en ligne) ou un fichier .torrent, avec les étiquettes données.
    pub async fn add(&self, link: Option<&str>, file: Option<(&str, Vec<u8>)>, tags: &str, save_path: &str) -> Result<(), QErr> {
        let r = self
            .send(|c| {
                let mut f = Form::new().text("tags", tags.to_string());
                if !save_path.is_empty() {
                    f = f.text("savepath", save_path.to_string());
                }
                if let Some(l) = link {
                    f = f.text("urls", l.to_string());
                }
                if let Some((name, bytes)) = &file {
                    f = f.part("torrents", Part::bytes(bytes.clone()).file_name(name.to_string()).mime_str("application/x-bittorrent").unwrap());
                }
                c.post(format!("{}/api/v2/torrents/add", self.base)).multipart(f)
            })
            .await?;
        let ok = r.status().is_success();
        let body = r.text().await.unwrap_or_default();
        if ok && !body.to_lowercase().contains("fail") {
            Ok(())
        } else {
            Err(QErr::Refused(if body.is_empty() { "ajout refusé".into() } else { body }))
        }
    }

    async fn post_hashes(&self, paths: &[&str], hash: &str, extra: &[(&str, &str)]) -> Result<(), QErr> {
        for (i, p) in paths.iter().enumerate() {
            let mut form: Vec<(&str, &str)> = vec![("hashes", hash)];
            form.extend_from_slice(extra);
            let r = self.send(|c| c.post(format!("{}/api/v2/torrents/{p}", self.base)).form(&form)).await?;
            // qBittorrent 5 a renommé pause/resume en stop/start : on essaie l'autre nom si l'ancien n'existe pas.
            if r.status() == reqwest::StatusCode::NOT_FOUND && i + 1 < paths.len() {
                continue;
            }
            return if r.status().is_success() { Ok(()) } else { Err(QErr::Refused(format!("HTTP {}", r.status()))) };
        }
        Ok(())
    }
    pub async fn pause(&self, hash: &str) -> Result<(), QErr> {
        self.post_hashes(&["pause", "stop"], hash, &[]).await
    }
    pub async fn resume(&self, hash: &str) -> Result<(), QErr> {
        self.post_hashes(&["resume", "start"], hash, &[]).await
    }
    /// Retire de la liste de qBittorrent. Les fichiers téléchargés ne sont JAMAIS supprimés.
    pub async fn remove(&self, hash: &str) -> Result<(), QErr> {
        self.post_hashes(&["delete"], hash, &[("deleteFiles", "false")]).await
    }
}

/// Contrôle facultatif du VPN (ex. gluetun) : Ok(()) si l'adresse répond « running » ou un code 200 sans « stopped ».
pub async fn vpn_check(url: &str) -> Result<(), String> {
    if url.trim().is_empty() {
        return Ok(());
    }
    let c = reqwest::Client::builder().timeout(Duration::from_secs(4)).build().unwrap();
    let r = c.get(url).send().await.map_err(|e| format!("le contrôle du VPN ne répond pas : {}", e.without_url()))?;
    if !r.status().is_success() {
        return Err(format!("le contrôle du VPN a répondu {}", r.status()));
    }
    let t = r.text().await.unwrap_or_default().to_lowercase();
    if t.contains("stopped") || t.contains("crashed") || t.contains("\"down\"") {
        return Err("le VPN est arrêté".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_magnets_and_http() {
        assert!(validate_source("magnet:?xt=urn:btih:abcdef&dn=x").is_ok());
        assert!(validate_source("https://exemple.org/a.torrent").is_ok());
        assert!(validate_source("file:///etc/passwd").is_err());
        assert!(validate_source("ftp://x/a.torrent").is_err());
        assert!(validate_source("magnet:?dn=sans-hash").is_err());
        assert!(validate_source("http://a b").is_err());
    }

    #[test]
    fn eta_unknown_is_none() {
        let mut t = Tor { hash: "h".into(), name: "n".into(), progress: 0.5, dlspeed: 0, eta: 8_640_000, state: "downloading".into(), size: 1, total_size: 1, content_path: String::new(), save_path: String::new(), tags: "a, kd-3".into(), completion_on: 0 };
        assert_eq!(t.eta_secs(), None);
        t.eta = 90;
        assert_eq!(t.eta_secs(), Some(90));
        assert!(t.has_tag("kd-3") && !t.has_tag("kd"));
    }

    #[test]
    fn state_labels() {
        assert_eq!(state_label("stalledDL"), "En attente de sources");
        assert_eq!(state_label("stalledUP"), "Terminé");
    }
}
