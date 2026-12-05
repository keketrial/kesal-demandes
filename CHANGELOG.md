# Notes de version / Changelog

## 0.1.0 — 05/12/2026

Première version.

**Pour les invités**
- Connexion avec **son compte Plex** (seuls les comptes invités sur votre serveur entrent) ou, si vous utilisez Jellyfin, avec **son compte Jellyfin**.
- Recherche de films et séries (fiches TMDB en français) avec l'état **sur votre serveur (Plex ou Jellyfin)** : disponible (avec lien), partiel (saisons manquantes) ou absent.
- Bouton **Demander**, avec une **limite par personne et par semaine** (5 par défaut), pas de doublon, suivi de ses demandes (en attente, acceptée, refusée avec message, disponible).
- **Avancement** d'une demande acceptée (téléchargement puis transfert) avec l'**heure estimée** de mise en ligne.

**Pour l'administrateur**
- Accepter / refuser les demandes, **notification Home Assistant** à chaque nouvelle demande.
- Marquer un titre **adulte** : caché de tous les autres utilisateurs (recherche, fiche, demande), copié dans un dossier séparé.
- **Lier à la main** un titre à un élément Plex mal identifié.
- **qBittorrent** : ajout d'un lien magnet / adresse .torrent / fichier .torrent que vous fournissez, suivi, pause, reprise, retrait (les fichiers ne sont jamais supprimés). Rien n'est envoyé si qBittorrent est injoignable ou sans connexion (VPN tombé).
- **Transfert** des fichiers terminés vers le dossier d'arrivée de kesal-rangeur (ou un dossier adulte séparé), **en essai à blanc par défaut**. Jamais d'écrasement, jamais de suppression de la source.
- **Plex ou Jellyfin**, au choix dans les Réglages : connexion, administration et disponibilité des titres sur le serveur choisi.
- Programme unique : Linux, **Windows**, macOS et **Docker**.

**Ce que l'appli ne fait pas, volontairement** : aucune recherche de torrents, aucun indexeur, aucun téléchargement automatique d'une demande.
