//! Ce qui est déjà présent sur Plex (et Jellyfin) : index en mémoire relu régulièrement.

use crate::config::Config;
use crate::store::Media;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Clé Plex (ratingKey) ou identifiant Jellyfin.
    pub id: String,
    pub title: String,
    pub year: Option<u16>,
    /// Saisons présentes (numéro ≥ 1, au moins un épisode).
    pub seasons: BTreeSet<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Index {
    pub movies: HashMap<u64, Item>,
    pub tv: HashMap<u64, Item>,
    /// Éléments sans identifiant TMDB (anciens agents) : on les retrouve par le titre.
    pub unmatched: Vec<(Media, String, Item)>,
    pub built: u64,
    pub error: Option<String>,
    pub machine_id: String,
}

pub fn norm(s: &str) -> String {
    deunicode::deunicode(s).to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

impl Index {
    pub fn count(&self) -> usize {
        self.movies.len() + self.tv.len() + self.unmatched.len()
    }

    pub fn add(&mut self, media: Media, tmdb: Option<u64>, item: Item) {
        match (tmdb, media) {
            (Some(id), Media::Movie) => {
                self.movies.insert(id, item);
            }
            (Some(id), Media::Tv) => {
                self.tv.insert(id, item);
            }
            (None, m) => self.unmatched.push((m, norm(&item.title), item)),
        }
    }

    /// Cherche un titre : d'abord par identifiant TMDB, puis (éléments sans identifiant seulement) par titre + année.
    pub fn find(&self, media: Media, tmdb_id: u64, titles: &[&str], year: Option<u16>) -> Option<&Item> {
        let direct = match media {
            Media::Movie => self.movies.get(&tmdb_id),
            Media::Tv => self.tv.get(&tmdb_id),
        };
        if direct.is_some() {
            return direct;
        }
        let wanted: Vec<String> = titles.iter().map(|t| norm(t)).filter(|t| !t.is_empty()).collect();
        self.unmatched
            .iter()
            .find(|(m, n, it)| {
                *m == media
                    && wanted.contains(n)
                    && match (year, it.year) {
                        (Some(a), Some(b)) => a.abs_diff(b) <= 1,
                        _ => true,
                    }
            })
            .map(|(_, _, it)| it)
    }

    /// Recherche libre dans les titres (pour lier à la main).
    pub fn search_titles(&self, q: &str) -> Vec<(Media, Option<u64>, Item)> {
        let q = norm(q);
        if q.len() < 2 {
            return vec![];
        }
        let mut out = vec![];
        for (id, it) in &self.movies {
            if norm(&it.title).contains(&q) {
                out.push((Media::Movie, Some(*id), it.clone()));
            }
        }
        for (id, it) in &self.tv {
            if norm(&it.title).contains(&q) {
                out.push((Media::Tv, Some(*id), it.clone()));
            }
        }
        for (m, n, it) in &self.unmatched {
            if n.contains(&q) {
                out.push((*m, None, it.clone()));
            }
        }
        out.sort_by(|a, b| a.2.title.cmp(&b.2.title));
        out.truncate(30);
        out
    }
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(60)).redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

fn plain(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

fn tmdb_from_guids(v: &Value) -> Option<u64> {
    v["Guid"].as_array()?.iter().filter_map(|g| g["id"].as_str()).find_map(|id| id.strip_prefix("tmdb://")?.parse().ok())
}

/// Lit une page de la réponse Plex `/library/sections/N/all` : (rating_key, titre, année, tmdb).
pub fn parse_plex_page(v: &Value) -> Vec<(String, String, Option<u16>, Option<u64>)> {
    v["MediaContainer"]["Metadata"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            (
                m["ratingKey"].as_str().map(String::from).unwrap_or_else(|| m["ratingKey"].to_string()),
                m["title"].as_str().unwrap_or("").to_string(),
                m["year"].as_u64().map(|y| y as u16),
                tmdb_from_guids(m),
            )
        })
        .collect()
}

async fn plex_get(cfg: &Config, token: &str, path: &str) -> Result<Value, String> {
    let url = format!("{}{}", cfg.plex.url.trim_end_matches('/'), path);
    let r = http().get(&url).header("Accept", "application/json").header("X-Plex-Token", token).send().await.map_err(plain)?;
    if !r.status().is_success() {
        return Err(format!("Plex a répondu {}", r.status()));
    }
    r.json().await.map_err(plain)
}

/// Toutes les pages d'une requête de bibliothèque.
async fn plex_all(cfg: &Config, token: &str, path: &str) -> Result<Vec<Value>, String> {
    let mut out = vec![];
    let mut start = 0usize;
    loop {
        let sep = if path.contains('?') { '&' } else { '?' };
        let v = plex_get(cfg, token, &format!("{path}{sep}X-Plex-Container-Start={start}&X-Plex-Container-Size=300")).await?;
        let n = v["MediaContainer"]["Metadata"].as_array().map(|a| a.len()).unwrap_or(0);
        out.push(v);
        if n < 300 {
            break;
        }
        start += n;
    }
    Ok(out)
}

pub async fn plex_machine_id(cfg: &Config, token: &str) -> Result<String, String> {
    let v = plex_get(cfg, token, "/identity").await?;
    Ok(v["MediaContainer"]["machineIdentifier"].as_str().unwrap_or("").to_string())
}

pub async fn build_plex(cfg: &Config, token: &str) -> Result<Index, String> {
    if token.is_empty() {
        return Err("jeton Plex non renseigné (Réglages)".into());
    }
    let mut idx = Index { machine_id: plex_machine_id(cfg, token).await.unwrap_or_default(), ..Default::default() };
    let secs = plex_get(cfg, token, "/library/sections").await?;
    for d in secs["MediaContainer"]["Directory"].as_array().into_iter().flatten() {
        let title = d["title"].as_str().unwrap_or("");
        if cfg.plex.hide_libraries.iter().any(|h| h.eq_ignore_ascii_case(title)) {
            continue;
        }
        let key = d["key"].as_str().map(String::from).unwrap_or_else(|| d["key"].to_string());
        let media = match d["type"].as_str() {
            Some("movie") => Media::Movie,
            Some("show") => Media::Tv,
            _ => continue,
        };
        let mut shows: HashMap<String, Item> = HashMap::new();
        for page in plex_all(cfg, token, &format!("/library/sections/{key}/all?includeGuids=1")).await? {
            for (rk, t, y, tmdb) in parse_plex_page(&page) {
                let item = Item { id: rk.clone(), title: t, year: y, seasons: BTreeSet::new() };
                if media == Media::Tv {
                    shows.insert(rk, item.clone());
                }
                idx.add(media, tmdb, item);
            }
        }
        if media == Media::Tv {
            // Saisons (type=3) : une seule série de requêtes pour toute la bibliothèque.
            let mut by_show: HashMap<String, BTreeSet<u32>> = HashMap::new();
            for page in plex_all(cfg, token, &format!("/library/sections/{key}/all?type=3")).await? {
                for m in page["MediaContainer"]["Metadata"].as_array().into_iter().flatten() {
                    let parent = m["parentRatingKey"].as_str().map(String::from).unwrap_or_else(|| m["parentRatingKey"].to_string());
                    let n = m["index"].as_u64().unwrap_or(0) as u32;
                    if n >= 1 && m["leafCount"].as_u64().unwrap_or(0) > 0 {
                        by_show.entry(parent).or_default().insert(n);
                    }
                }
            }
            for it in idx.tv.values_mut().chain(idx.unmatched.iter_mut().filter(|(m, _, _)| *m == Media::Tv).map(|(_, _, it)| it)) {
                if let Some(s) = by_show.get(&it.id) {
                    it.seasons = s.clone();
                }
            }
        }
    }
    idx.built = crate::web::now();
    Ok(idx)
}

fn jf_auth(token: &str) -> String {
    format!("MediaBrowser Token=\"{}\"", token.trim())
}

/// Jellyfin 12 refuse l'ancien en-tête X-Emby-Token : on utilise `Authorization: MediaBrowser Token=…`.
pub async fn build_jellyfin(url: &str, token: &str) -> Result<Index, String> {
    if token.is_empty() {
        return Err("jeton Jellyfin non renseigné (Réglages)".into());
    }
    let base = url.trim_end_matches('/');
    let mut idx = Index { built: crate::web::now(), ..Default::default() };
    let mut seasons: HashMap<String, BTreeSet<u32>> = HashMap::new();
    for kinds in ["Movie,Series", "Season"] {
        let mut start = 0usize;
        loop {
            let u = format!("{base}/Items?Recursive=true&IncludeItemTypes={kinds}&Fields=ProviderIds,ProductionYear,ChildCount&StartIndex={start}&Limit=500");
            let r = http().get(&u).header("Authorization", jf_auth(token)).send().await.map_err(plain)?;
            if !r.status().is_success() {
                return Err(format!("Jellyfin a répondu {}", r.status()));
            }
            let v: Value = r.json().await.map_err(plain)?;
            let items = v["Items"].as_array().cloned().unwrap_or_default();
            for it in &items {
                match it["Type"].as_str() {
                    Some("Season") => {
                        let n = it["IndexNumber"].as_u64().unwrap_or(0) as u32;
                        if n >= 1 && it["ChildCount"].as_u64().unwrap_or(1) > 0 {
                            if let Some(s) = it["SeriesId"].as_str() {
                                seasons.entry(s.to_string()).or_default().insert(n);
                            }
                        }
                    }
                    t @ (Some("Movie") | Some("Series")) => {
                        let media = if t == Some("Movie") { Media::Movie } else { Media::Tv };
                        let tmdb = it["ProviderIds"]["Tmdb"].as_str().and_then(|s| s.parse().ok());
                        idx.add(
                            media,
                            tmdb,
                            Item { id: it["Id"].as_str().unwrap_or("").to_string(), title: it["Name"].as_str().unwrap_or("").to_string(), year: it["ProductionYear"].as_u64().map(|y| y as u16), seasons: BTreeSet::new() },
                        );
                    }
                    _ => {}
                }
            }
            if items.len() < 500 {
                break;
            }
            start += items.len();
        }
    }
    for it in idx.tv.values_mut().chain(idx.unmatched.iter_mut().filter(|(m, _, _)| *m == Media::Tv).map(|(_, _, it)| it)) {
        if let Some(s) = seasons.get(&it.id) {
            it.seasons = s.clone();
        }
    }
    Ok(idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, title: &str, year: Option<u16>) -> Item {
        Item { id: id.into(), title: title.into(), year, seasons: BTreeSet::new() }
    }

    #[test]
    fn plex_page_reads_tmdb_guid() {
        let v = json!({"MediaContainer":{"Metadata":[
            {"ratingKey":"12","title":"Heat","year":1995,"Guid":[{"id":"imdb://tt0113277"},{"id":"tmdb://949"}]},
            {"ratingKey":"13","title":"Sans guid","year":2001}
        ]}});
        let p = parse_plex_page(&v);
        assert_eq!(p[0], ("12".into(), "Heat".into(), Some(1995), Some(949)));
        assert_eq!(p[1].3, None);
    }

    #[test]
    fn finds_by_tmdb_id_first() {
        let mut i = Index::default();
        i.add(Media::Movie, Some(949), item("12", "Heat", Some(1995)));
        assert_eq!(i.find(Media::Movie, 949, &["autre titre"], None).unwrap().id, "12");
        // Un film et une série ayant le même identifiant TMDB ne se confondent pas.
        assert!(i.find(Media::Tv, 949, &[], None).is_none());
    }

    #[test]
    fn title_fallback_only_for_items_without_tmdb_id() {
        let mut i = Index::default();
        i.add(Media::Movie, None, item("1", "L'Été meurtrier", Some(1983)));
        i.add(Media::Movie, Some(5), item("2", "Le Parrain", Some(1972)));
        assert!(i.find(Media::Movie, 99, &["L'ete meurtrier"], Some(1983)).is_some());
        assert!(i.find(Media::Movie, 99, &["L'ete meurtrier"], Some(1990)).is_none(), "année trop différente");
        assert!(i.find(Media::Movie, 99, &["Le Parrain"], Some(1972)).is_none(), "un élément avec identifiant ne sert pas au repli par titre");
        assert!(i.find(Media::Tv, 99, &["L'ete meurtrier"], None).is_none());
    }

    #[test]
    fn search_titles_ignores_accents_and_case() {
        let mut i = Index::default();
        i.add(Media::Movie, Some(1), item("1", "Amélie", Some(2001)));
        assert_eq!(i.search_titles("AMELIE").len(), 1);
        assert!(i.search_titles("a").is_empty());
    }
}
