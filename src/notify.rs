//! Notification vers Home Assistant (service notify.*).

use crate::config::{Config, Secrets};
use std::time::Duration;

/// Envoie une notification ; renvoie une erreur lisible si ça échoue (jamais bloquant pour l'appelant).
pub async fn send(cfg: &Config, sec: &Secrets, title: &str, message: &str) -> Result<(), String> {
    let (url, svc) = (cfg.homeassistant.url.trim().trim_end_matches('/'), cfg.homeassistant.notify_service.trim());
    if url.is_empty() || svc.is_empty() || sec.homeassistant.is_empty() {
        return Ok(()); // non configuré : silencieux
    }
    let svc = svc.strip_prefix("notify.").unwrap_or(svc);
    if !svc.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("nom de service notify invalide".into());
    }
    let c = reqwest::Client::builder().timeout(Duration::from_secs(8)).redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let r = c
        .post(format!("{url}/api/services/notify/{svc}"))
        .bearer_auth(&sec.homeassistant)
        .json(&serde_json::json!({"title": title, "message": message}))
        .send()
        .await
        .map_err(|e| format!("Home Assistant injoignable : {}", e.without_url()))?;
    if r.status().is_success() {
        Ok(())
    } else {
        Err(format!("Home Assistant a répondu {}", r.status()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unconfigured_is_silent_and_bad_service_refused() {
        let mut c = Config::default();
        let s = Secrets::default();
        assert!(send(&c, &s, "a", "b").await.is_ok());
        c.homeassistant.url = "http://127.0.0.1:1".into();
        c.homeassistant.notify_service = "notify.x/../y".into();
        let s = Secrets { homeassistant: "t".into(), ..Default::default() };
        assert!(send(&c, &s, "a", "b").await.unwrap_err().contains("invalide"));
    }
}
