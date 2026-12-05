//! Copie des fichiers terminés vers le dossier d'arrivée de kesal-rangeur (ou le dossier adulte séparé),
//! et estimation de l'heure d'arrivée sur Plex.
//!
//! Règles : essai à blanc par défaut (on calcule le plan, on ne copie rien) ; la source n'est JAMAIS
//! modifiée ni supprimée (le partage continue) ; une destination qui existe déjà n'est jamais écrasée.

use crate::config::Config;
use crate::store::PlanFile;
use std::path::{Component, Path, PathBuf};

const KEEP: &[&str] = &["mkv", "mp4", "avi", "m4v", "mov", "ts", "wmv", "mpg", "mpeg", "webm", "srt", "ass", "ssa", "sub", "idx", "sup", "vtt"];

/// Traduit un chemin vu par qBittorrent (souvent dans Docker) en chemin vu par cette appli.
pub fn map_path(cfg: &Config, p: &str) -> PathBuf {
    for (from, to) in &cfg.qbittorrent.path_map {
        let from = from.trim_end_matches('/');
        if p == from || p.starts_with(&format!("{from}/")) {
            return PathBuf::from(format!("{}{}", to.trim_end_matches('/'), &p[from.len()..]));
        }
    }
    PathBuf::from(p)
}

/// Un nom relatif sûr : pas de « .. », pas de chemin absolu.
fn safe_rel(p: &Path) -> bool {
    p.components().all(|c| matches!(c, Component::Normal(_)))
}

fn wanted(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| KEEP.contains(&e.to_lowercase().as_str())).unwrap_or(false)
}

/// Plan de copie pour un téléchargement terminé. `content` = chemin du fichier ou du dossier (vu de cette appli).
pub fn plan(content: &Path, dest_root: &Path) -> Result<Vec<PlanFile>, String> {
    let meta = std::fs::metadata(content).map_err(|e| format!("{} introuvable : {e} (disque démonté ou chemin à faire correspondre dans les Réglages ?)", content.display()))?;
    let mut out = vec![];
    if meta.is_file() {
        if wanted(content) {
            let name = content.file_name().ok_or("nom de fichier vide")?;
            out.push(PlanFile { src: content.to_string_lossy().into(), dst: dest_root.join(name).to_string_lossy().into(), size: meta.len() });
        }
    } else {
        let top = content.file_name().ok_or("nom de dossier vide")?;
        let mut stack = vec![content.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
                let p = e.path();
                let ft = e.file_type().map_err(|e| e.to_string())?;
                if ft.is_symlink() {
                    continue; // jamais de lien symbolique : il pourrait pointer ailleurs
                }
                if ft.is_dir() {
                    stack.push(p);
                } else if wanted(&p) {
                    let rel = p.strip_prefix(content).map_err(|e| e.to_string())?;
                    if !safe_rel(rel) {
                        return Err(format!("chemin suspect refusé : {}", rel.display()));
                    }
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push(PlanFile { src: p.to_string_lossy().into(), dst: dest_root.join(top).join(rel).to_string_lossy().into(), size });
                }
            }
        }
    }
    out.sort_by(|a, b| a.src.cmp(&b.src));
    if out.is_empty() {
        return Err("aucun fichier vidéo ou sous-titre à copier".into());
    }
    Ok(out)
}

/// Copie réelle (à appeler dans un thread bloquant). `progress` reçoit le nombre d'octets copiés au total.
/// Ne remplace jamais un fichier existant ; essaie d'abord un lien physique (instantané, même disque).
pub fn run_copy(files: &[PlanFile], mut progress: impl FnMut(u64)) -> Result<(), String> {
    use std::io::{Read, Write};
    let mut done = 0u64;
    for f in files {
        let (src, dst) = (Path::new(&f.src), Path::new(&f.dst));
        if dst.exists() {
            // Reprise après un arrêt : un fichier déjà copié en entier (même taille) est simplement sauté.
            if std::fs::metadata(dst).map(|m| m.is_file() && m.len() == f.size).unwrap_or(false) {
                done += f.size;
                progress(done);
                continue;
            }
            return Err(format!("{} existe déjà avec un contenu différent : rien n'est écrasé", dst.display()));
        }
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{} : {e}", d.display()))?;
        }
        if std::fs::hard_link(src, dst).is_ok() {
            done += f.size;
            progress(done);
            continue;
        }
        // Copie vers un fichier temporaire puis renommage : un arrêt en cours de route ne laisse jamais un fichier tronqué
        // que kesal-rangeur pourrait prendre pour un fichier complet.
        let tmp = dst.with_file_name(format!("{}.kd-partiel", dst.file_name().and_then(|n| n.to_str()).unwrap_or("fichier")));
        let res = (|| -> std::io::Result<()> {
            let mut i = std::fs::File::open(src)?;
            let mut o = std::fs::File::create(&tmp)?;
            let mut buf = vec![0u8; 4 * 1024 * 1024];
            loop {
                let n = i.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                o.write_all(&buf[..n])?;
                done += n as u64;
                progress(done);
            }
            o.sync_all()?;
            Ok(())
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("copie de {} : {e}", f.src));
        }
        std::fs::rename(&tmp, dst).map_err(|e| format!("{} : {e}", dst.display()))?;
    }
    Ok(())
}

/// Heure estimée (secondes Unix) à laquelle le titre sera visible sur Plex.
pub struct EtaInput {
    pub now: u64,
    /// Secondes de téléchargement restantes (None = inconnu ; 0 = terminé).
    pub download_left: Option<u64>,
    /// Octets restant à copier.
    pub copy_left: u64,
    /// Débit de copie mesuré (octets/s) s'il y en a un.
    pub copy_rate: Option<f64>,
    /// La copie est faite à cette date (si déjà finie).
    pub copied_at: Option<u64>,
}

pub fn eta_plex(cfg: &Config, i: &EtaInput) -> Option<u64> {
    let tail = (cfg.transfer.settle_minutes + cfg.transfer.margin_minutes) * 60;
    if let Some(t) = i.copied_at {
        return Some((t + tail).max(i.now));
    }
    let dl = i.download_left?;
    let rate = i.copy_rate.filter(|r| *r > 1.0).unwrap_or(cfg.transfer.copy_mb_per_s.max(1.0) * 1_000_000.0);
    let copy = (i.copy_left as f64 / rate) as u64;
    Some(i.now + dl + copy + tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_keeps_only_videos_and_subs_and_never_touches_source() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("Film.2020.1080p");
        std::fs::create_dir_all(src.join("Subs")).unwrap();
        std::fs::write(src.join("film.mkv"), vec![0u8; 100]).unwrap();
        std::fs::write(src.join("Subs/fr.srt"), b"1").unwrap();
        std::fs::write(src.join("lisez-moi.txt"), b"x").unwrap();
        std::fs::write(src.join("installer.exe"), b"x").unwrap();
        let dest = d.path().join("arrivee");
        let p = plan(&src, &dest).unwrap();
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|f| Path::new(&f.dst).starts_with(&dest)));
        assert!(p.iter().any(|f| Path::new(&f.dst).ends_with(Path::new("Film.2020.1080p").join("Subs").join("fr.srt"))));
        // essai à blanc : le plan ne crée rien
        assert!(!dest.exists());
    }

    #[test]
    fn plan_single_file_and_empty_folder() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.mp4");
        std::fs::write(&f, b"data").unwrap();
        assert_eq!(plan(&f, &d.path().join("x")).unwrap().len(), 1);
        let empty = d.path().join("vide");
        std::fs::create_dir(&empty).unwrap();
        assert!(plan(&empty, &d.path().join("x")).is_err());
        assert!(plan(&d.path().join("absent"), &d.path().join("x")).is_err());
    }

    #[test]
    fn copy_never_overwrites_and_keeps_source() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("s");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a.mkv"), vec![7u8; 5000]).unwrap();
        let dest = d.path().join("dest");
        let p = plan(&src, &dest).unwrap();
        let mut last = 0;
        run_copy(&p, |n| last = n).unwrap();
        assert_eq!(last, 5000);
        assert_eq!(std::fs::read(dest.join("s/a.mkv")).unwrap().len(), 5000);
        assert!(src.join("a.mkv").exists(), "la source reste");
        // 2e passage (reprise) : déjà copié en entier → sauté sans erreur
        run_copy(&p, |_| {}).unwrap();
        // Une destination différente n'est jamais écrasée
        std::fs::write(dest.join("s/a.mkv"), b"autre").unwrap();
        assert!(run_copy(&p, |_| {}).unwrap_err().contains("existe déjà"));
        assert_eq!(std::fs::read(dest.join("s/a.mkv")).unwrap(), b"autre");
    }

    #[test]
    fn copy_fallback_when_hardlink_impossible_leaves_no_partial() {
        // Copie « vraie » (pas de lien physique) : on simule en copiant un fichier vers un nom déjà pris par un dossier.
        let d = tempfile::tempdir().unwrap();
        let s = d.path().join("a.mkv");
        std::fs::write(&s, b"abc").unwrap();
        let dst = d.path().join("out/a.mkv");
        std::fs::create_dir_all(&dst).unwrap(); // un dossier occupe le nom de destination
        let f = PlanFile { src: s.to_string_lossy().into(), dst: dst.to_string_lossy().into(), size: 3 };
        assert!(run_copy(&[f], |_| {}).is_err());
        assert!(!d.path().join("out/a.mkv.kd-partiel").exists());
    }

    #[test]
    fn path_mapping() {
        let mut c = Config::default();
        c.qbittorrent.path_map = vec![("/downloads".into(), "/mnt/t".into())];
        assert_eq!(map_path(&c, "/downloads/x/y.mkv"), PathBuf::from("/mnt/t/x/y.mkv"));
        assert_eq!(map_path(&c, "/downloadsX/y"), PathBuf::from("/downloadsX/y"));
        assert_eq!(map_path(&c, "/autre/y"), PathBuf::from("/autre/y"));
    }

    #[test]
    fn eta_adds_download_copy_and_rangeur_delay() {
        let mut c = Config::default();
        c.transfer.settle_minutes = 30;
        c.transfer.margin_minutes = 10;
        c.transfer.copy_mb_per_s = 50.0;
        let base = EtaInput { now: 1000, download_left: Some(600), copy_left: 5_000_000_000, copy_rate: None, copied_at: None };
        // 600 s de téléchargement + 100 s de copie (5 Go à 50 Mo/s) + 40 min
        assert_eq!(eta_plex(&c, &base), Some(1000 + 600 + 100 + 2400));
        let unknown = EtaInput { download_left: None, ..base };
        assert_eq!(eta_plex(&c, &unknown), None);
        let done = EtaInput { now: 5000, download_left: Some(0), copy_left: 0, copy_rate: None, copied_at: Some(2000) };
        assert_eq!(eta_plex(&c, &done), Some(5000), "jamais dans le passé");
    }
}
