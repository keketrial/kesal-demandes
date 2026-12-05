//! Client TMDB : recherche et fiches (affiche, année, résumé, saisons), avec un petit cache mémoire.

use crate::store::Media;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub media: Media,
    pub id: u64,
    pub title: String,
    pub original_title: String,
    pub year: Option<u16>,
    pub poster: Option<String>,
    pub overview: String,
    /// Indicateur « adulte » de TMDB (sert seulement à proposer le marquage : l'administrateur décide).
    pub adult: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Detail {
    pub hit: Hit,
    /// Saisons « normales » (numéro ≥ 1) déjà diffusées ; vide pour un film.
    pub seasons: Vec<u32>,
}

pub struct Tmdb {
    http: reqwest::Client,
    base: String,
    key: String,
    lang: String,
    cache: Mutex<HashMap<String, (Instant, Value)>>,
}

fn year_of(date: &str) -> Option<u16> {
    date.get(..4).and_then(|y| y.parse().ok()).filter(|y| *y > 1800)
}

impl Tmdb {
    pub fn new(base: &str, key: &str, lang: &str) -> Tmdb {
        Tmdb {
            http: reqwest::Client::builder().timeout(Duration::from_secs(15)).build().unwrap(),
            base: base.trim_end_matches('/').to_string(),
            key: key.trim().to_string(),
            lang: lang.to_string(),
            cache: Mutex::new(HashMap::new()),
        }
    }

    async fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Value, String> {
        let ck = format!("{path}?{params:?}");
        if let Some((t, v)) = self.cache.lock().unwrap().get(&ck) {
            if t.elapsed() < TTL {
                return Ok(v.clone());
            }
        }
        if self.key.is_empty() {
            return Err("clé TMDB non renseignée (Réglages)".into());
        }
        let mut rq = self.http.get(format!("{}{}", self.base, path)).query(&[("language", self.lang.as_str())]).query(params);
        // Clé v3 (32 caractères hexadécimaux) ou jeton v4 (long, en en-tête).
        if self.key.len() > 40 {
            rq = rq.bearer_auth(&self.key);
        } else {
            rq = rq.query(&[("api_key", self.key.as_str())]);
        }
        let r = rq.send().await.map_err(|e| format!("TMDB injoignable : {}", e.without_url()))?;
        if !r.status().is_success() {
            return Err(format!("TMDB a répondu {}", r.status()));
        }
        let v: Value = r.json().await.map_err(|e| e.without_url().to_string())?;
        let mut c = self.cache.lock().unwrap();
        if c.len() > 2000 {
            c.clear();
        }
        c.insert(ck, (Instant::now(), v.clone()));
        Ok(v)
    }

    fn hit(v: &Value, media: Media) -> Hit {
        let (t, o, d) = match media {
            Media::Movie => ("title", "original_title", "release_date"),
            Media::Tv => ("name", "original_name", "first_air_date"),
        };
        Hit {
            media,
            id: v["id"].as_u64().unwrap_or(0),
            title: v[t].as_str().unwrap_or("").to_string(),
            original_title: v[o].as_str().unwrap_or("").to_string(),
            year: year_of(v[d].as_str().unwrap_or("")),
            poster: v["poster_path"].as_str().map(String::from),
            overview: v["overview"].as_str().unwrap_or("").to_string(),
            adult: v["adult"].as_bool().unwrap_or(false),
        }
    }

    /// Recherche de films et de séries (les personnes sont ignorées).
    pub async fn search(&self, q: &str, include_adult: bool) -> Result<Vec<Hit>, String> {
        let v = self.get("/search/multi", &[("query", q), ("include_adult", if include_adult { "true" } else { "false" })]).await?;
        Ok(v["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let m = Media::parse(r["media_type"].as_str()?)?;
                Some(Self::hit(r, m))
            })
            .filter(|h| h.id != 0 && !h.title.is_empty())
            .take(20)
            .collect())
    }

    pub async fn detail(&self, media: Media, id: u64) -> Result<Detail, String> {
        let v = self.get(&format!("/{}/{}", media.as_str(), id), &[]).await?;
        let seasons = if media == Media::Tv {
            v["seasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["season_number"].as_u64().unwrap_or(0) >= 1 && s["episode_count"].as_u64().unwrap_or(0) > 0)
                // Une saison sans date de diffusion, ou à venir, n'est pas « manquante » : on ne la compte pas.
                .filter(|s| s["air_date"].as_str().map(|d| d <= today().as_str()).unwrap_or(false))
                .filter_map(|s| s["season_number"].as_u64().map(|n| n as u32))
                .collect()
        } else {
            vec![]
        };
        Ok(Detail { hit: Self::hit(&v, media), seasons })
    }
}

/// Date du jour au format AAAA-MM-JJ (UTC), sans dépendance de calendrier.
pub fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let z = secs / 86400 + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn year_parsing() {
        assert_eq!(year_of("1999-03-31"), Some(1999));
        assert_eq!(year_of(""), None);
        assert_eq!(year_of("abcd"), None);
    }

    #[test]
    fn today_has_iso_shape() {
        let t = today();
        assert_eq!(t.len(), 10);
        assert!(t.starts_with("20"));
        assert_eq!(&t[4..5], "-");
    }
}
