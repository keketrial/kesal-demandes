//! Réglages (fichier TOML) et secrets (fichier JSON à droits restreints, jamais dans le dépôt).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Dossier des données (état, secrets, cache). Relatif au dossier de lancement.
    /// Par défaut : le dossier qui contient config.toml.
    #[serde(default)]
    pub data_dir: PathBuf,
    /// Langue des fiches TMDB.
    #[serde(default = "d_lang")]
    pub language: String,
    /// ESSAI À BLANC : l'appli montre ce qu'elle copierait mais ne copie rien. ACTIVÉ PAR DÉFAUT.
    #[serde(default = "d_true")]
    pub essai: bool,
    /// Nombre de minutes entre deux relectures de Plex / Jellyfin.
    #[serde(default = "d_refresh")]
    pub refresh_minutes: u64,
    /// Noms d'hôte supplémentaires autorisés (ex. demande.example.org derrière un tunnel).
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Comptes Plex (noms d'utilisateur) administrateurs en plus du propriétaire du serveur.
    #[serde(default)]
    pub admins: Vec<String>,
    /// Serveur multimédia de vos utilisateurs : « plex » (par défaut) ou « jellyfin ».
    /// Il sert à la connexion, à la disponibilité des titres et à l'administration.
    #[serde(default = "d_plex_name")]
    pub media_server: String,
    #[serde(default)]
    pub plex: Plex,
    #[serde(default)]
    pub jellyfin: Jellyfin,
    #[serde(default)]
    pub requests: Requests,
    #[serde(default)]
    pub homeassistant: HomeAssistant,
    #[serde(default)]
    pub qbittorrent: Qbit,
    #[serde(default)]
    pub transfer: Transfer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plex {
    #[serde(default = "d_plex")]
    pub url: String,
    /// Adresse de plex.tv (à changer seulement pour les tests).
    #[serde(default = "d_plextv")]
    pub tv_url: String,
    /// Bibliothèques Plex à ignorer (par titre).
    #[serde(default)]
    pub hide_libraries: Vec<String>,
}
impl Default for Plex {
    fn default() -> Self {
        Plex { url: d_plex(), tv_url: d_plextv(), hide_libraries: vec![] }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Jellyfin {
    /// Adresse de Jellyfin (utilisée si media_server = "jellyfin").
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Requests {
    #[serde(default = "d_limit")]
    pub limit_per_week: u32,
}
impl Default for Requests {
    fn default() -> Self {
        Requests { limit_per_week: d_limit() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HomeAssistant {
    /// Ex. http://homeassistant.local:8123 (vide = pas de notification).
    #[serde(default)]
    pub url: String,
    /// Ex. notify.mobile_app_mon_telephone
    #[serde(default)]
    pub notify_service: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Qbit {
    #[serde(default = "d_qbit")]
    pub url: String,
    #[serde(default = "d_admin_user")]
    pub username: String,
    /// Dossier de sauvegarde imposé (vu par qBittorrent). Vide = celui de qBittorrent.
    #[serde(default)]
    pub save_path: String,
    /// Adresse d'un contrôle VPN (ex. gluetun : http://127.0.0.1:8000/v1/vpn/status). Facultatif.
    #[serde(default)]
    pub vpn_status_url: String,
    /// Refuser d'ajouter un téléchargement si qBittorrent n'a aucune connexion (VPN tombé).
    #[serde(default = "d_true")]
    pub require_connected: bool,
    /// Correspondance de chemin si qBittorrent est dans Docker : [["/downloads", "/run/media/…/Torrents"]].
    #[serde(default)]
    pub path_map: Vec<(String, String)>,
}
impl Default for Qbit {
    fn default() -> Self {
        Qbit { url: d_qbit(), username: d_admin_user(), save_path: String::new(), vpn_status_url: String::new(), require_connected: true, path_map: vec![] }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transfer {
    /// Dossier d'arrivée de kesal-rangeur (films et séries). Vide = pas de transfert par l'appli.
    #[serde(default)]
    pub arrival_dir: String,
    /// Dossier séparé pour les titres adultes, hors des bibliothèques Plex partagées.
    #[serde(default)]
    pub adult_dir: String,
    /// Délai d'attente de kesal-rangeur avant de ranger (réglage « settle_minutes »), pour l'heure estimée.
    #[serde(default = "d_settle")]
    pub settle_minutes: u64,
    /// Marge pour l'analyse de la bibliothèque par Plex.
    #[serde(default = "d_margin")]
    pub margin_minutes: u64,
    /// Débit de copie supposé (Mo/s) pour estimer la durée avant la vraie mesure.
    #[serde(default = "d_copy_speed")]
    pub copy_mb_per_s: f64,
}
impl Default for Transfer {
    fn default() -> Self {
        Transfer { arrival_dir: String::new(), adult_dir: String::new(), settle_minutes: d_settle(), margin_minutes: d_margin(), copy_mb_per_s: d_copy_speed() }
    }
}

fn d_lang() -> String {
    "fr-FR".into()
}
fn d_true() -> bool {
    true
}
fn d_refresh() -> u64 {
    10
}
fn d_plex() -> String {
    "http://127.0.0.1:32400".into()
}
fn d_plextv() -> String {
    "https://plex.tv".into()
}
fn d_plex_name() -> String {
    "plex".into()
}
fn d_limit() -> u32 {
    5
}
fn d_qbit() -> String {
    "http://127.0.0.1:8080".into()
}
fn d_admin_user() -> String {
    "admin".into()
}
fn d_settle() -> u64 {
    30
}
fn d_margin() -> u64 {
    10
}
fn d_copy_speed() -> f64 {
    40.0
}

impl Default for Config {
    fn default() -> Self {
        toml::from_str("").unwrap()
    }
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Config> {
        let mut c: Config = if path.exists() {
            let s = std::fs::read_to_string(path)?;
            toml::from_str(&s).map_err(|e| anyhow::anyhow!("{} : {e}", path.display()))?
        } else {
            Config::default()
        };
        if c.data_dir.as_os_str().is_empty() {
            c.data_dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
        }
        Ok(c)
    }
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        write_atomic(path, toml::to_string_pretty(self)?.as_bytes(), false)
    }
}

/// Clés et mots de passe : `secrets.json` dans le dossier de données (droits 600 sous Linux).
/// Variables d'environnement acceptées en secours : KESAL_TMDB_KEY, KESAL_PLEX_TOKEN, KESAL_JELLYFIN_TOKEN,
/// KESAL_QBIT_PASSWORD, KESAL_HA_TOKEN.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Secrets {
    #[serde(default)]
    pub tmdb: String,
    #[serde(default)]
    pub plex: String,
    #[serde(default)]
    pub jellyfin: String,
    #[serde(default)]
    pub qbittorrent: String,
    #[serde(default)]
    pub homeassistant: String,
}

impl Secrets {
    pub fn load(dir: &Path) -> Secrets {
        let mut s: Secrets = std::fs::read_to_string(dir.join("secrets.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let env = |k: &str, cur: &mut String| {
            if cur.is_empty() {
                if let Ok(v) = std::env::var(k) {
                    *cur = v.trim().to_string();
                }
            }
        };
        env("KESAL_TMDB_KEY", &mut s.tmdb);
        env("KESAL_PLEX_TOKEN", &mut s.plex);
        env("KESAL_JELLYFIN_TOKEN", &mut s.jellyfin);
        env("KESAL_QBIT_PASSWORD", &mut s.qbittorrent);
        env("KESAL_HA_TOKEN", &mut s.homeassistant);
        s
    }
    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        write_atomic(&dir.join("secrets.json"), serde_json::to_string_pretty(self)?.as_bytes(), true)
    }
}

/// Écrit un fichier de façon atomique (fichier temporaire puis renommage).
pub fn write_atomic(path: &Path, data: &[u8], private: bool) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = private;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_safe() {
        let c = Config::default();
        assert!(c.essai, "l'essai à blanc doit être actif par défaut");
        assert_eq!(c.requests.limit_per_week, 5);
        assert!(c.qbittorrent.require_connected);
        assert_eq!(c.media_server, "plex");
    }

    #[test]
    fn data_dir_follows_the_config_file() {
        let d = tempfile::tempdir().unwrap();
        let c = Config::load(&d.path().join("config.toml")).unwrap();
        assert_eq!(c.data_dir, d.path());
        std::fs::write(d.path().join("config.toml"), "data_dir = \"/autre\"").unwrap();
        assert_eq!(Config::load(&d.path().join("config.toml")).unwrap().data_dir, PathBuf::from("/autre"));
    }

    #[test]
    fn secrets_roundtrip_with_private_mode() {
        let d = tempfile::tempdir().unwrap();
        let s = Secrets { tmdb: "abc".into(), ..Default::default() };
        s.save(d.path()).unwrap();
        assert_eq!(Secrets::load(d.path()).tmdb, "abc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(d.path().join("secrets.json")).unwrap().permissions().mode();
            assert_eq!(m & 0o077, 0, "secrets.json ne doit être lisible que par son propriétaire");
        }
    }
}
