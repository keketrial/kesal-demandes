mod config;
mod library;
mod notify;
mod qbit;
mod store;
mod tmdb;
mod transfer;
mod web;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("version") | Some("--version") | Some("-V") => println!("kesal-demandes {}", env!("CARGO_PKG_VERSION")),
        Some("secret") => {
            // kesal-demandes secret <plex|tmdb|jellyfin|qbittorrent|homeassistant> [config.toml]  — la valeur est lue sur l'entrée
            // standard (jamais en argument : elle resterait dans l'historique du terminal).
            let name = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let cfg = config::Config::load(std::path::Path::new(args.get(3).map(|s| s.as_str()).unwrap_or("data/config.toml")))?;
            let mut value = String::new();
            std::io::stdin().read_line(&mut value)?;
            let value = value.trim().to_string();
            anyhow::ensure!(!value.is_empty(), "valeur vide (envoyez-la sur l'entrée standard)");
            let mut sec = config::Secrets::load(&cfg.data_dir);
            match name {
                "plex" => sec.plex = value,
                "tmdb" => sec.tmdb = value,
                "jellyfin" => sec.jellyfin = value,
                "qbittorrent" => sec.qbittorrent = value,
                "homeassistant" => sec.homeassistant = value,
                _ => anyhow::bail!("nom inconnu : plex, tmdb, jellyfin, qbittorrent ou homeassistant"),
            }
            sec.save(&cfg.data_dir)?;
            println!("« {name} » enregistré dans {}", cfg.data_dir.join("secrets.json").display());
        }
        Some("help") | Some("--help") | Some("-h") => {
            println!("kesal-demandes [serve] [config.toml]   démarre l'appli (port 3060, KESAL_BIND pour changer)\nkesal-demandes version\nkesal-demandes secret <plex|tmdb|jellyfin|qbittorrent|homeassistant> [config.toml]   enregistre une clé lue sur l'entrée standard");
        }
        // Sans argument = serve : un double-clic sous Windows suffit.
        Some("serve") | None => {
            let cfg = std::path::PathBuf::from(args.get(2).cloned().or_else(|| std::env::var("KESAL_CONFIG").ok()).unwrap_or("data/config.toml".into()));
            let bind = std::env::var("KESAL_BIND").unwrap_or("0.0.0.0:3060".into());
            web::serve(cfg, bind).await?;
        }
        Some(x) => anyhow::bail!("commande inconnue : {x} (essayez « help »)"),
    }
    Ok(())
}
