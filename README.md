# kesal-demandes

Une petite appli web de **demandes de films et de séries** pour la famille et les amis qui ont un compte sur votre **Plex** (un « Overseerr maison », en Rust, un seul programme).

1. Les invités se connectent avec **leur compte Plex** et cherchent un titre.
2. L'appli leur dit **tout de suite si c'est déjà sur votre Plex** (et, pour une série, quelles saisons).
3. Sinon ils peuvent **demander** (limite par personne et par semaine) ; vous recevez une notification Home Assistant et vous décidez.
4. Une fois la demande acceptée, ils **suivent l'avancement** (téléchargement, transfert) avec l'**heure estimée** d'arrivée sur Plex.

Les titres que vous marquez **adultes** sont cachés de tous les autres utilisateurs.

## Ce que l'appli ne fait pas

- **Aucune recherche de torrents**, aucun indexeur, aucun site de téléchargement.
- Une demande **ne lance jamais de téléchargement toute seule**. Seul l'administrateur ajoute un téléchargement à qBittorrent, avec un lien ou un fichier **qu'il fournit lui-même**. Vous restez responsable de ce que vous téléchargez et de ses droits.

## Installation

### Docker

Voir `docker-compose.example.yml`, puis ouvrez `http://adresse-du-serveur:3060`.

```bash
docker run -d --name kesal-demandes -p 3060:3060 -v ./data:/data -e KESAL_CONFIG=/data/config.toml ghcr.io/keketrial/kesal-demandes:latest
```

### Windows, Linux, macOS

Téléchargez le programme de votre système dans les [publications](../../releases), décompressez, puis **double-cliquez** (Windows) ou lancez `./kesal-demandes`. L'interface est sur `http://localhost:3060` ; les réglages et l'état sont rangés dans le dossier `data/` à côté du programme.

### Depuis les sources

```bash
cargo build --release   # le programme est dans target/release/kesal-demandes
cargo test              # tests unitaires + test de bout en bout avec de faux Plex / TMDB / qBittorrent
```

## Premier démarrage

0. Donnez à l'appli le **jeton de votre Plex** (sans lui, personne ne peut se connecter) et votre clé TMDB. La valeur est lue sur l'entrée standard, jamais en argument :
   ```bash
   ./kesal-demandes secret plex   # puis collez le jeton, Entrée
   ./kesal-demandes secret tmdb
   # Docker : docker exec -i kesal-demandes kesal-demandes secret plex
   ```
   (ou les variables `KESAL_PLEX_TOKEN` / `KESAL_TMDB_KEY`). Le jeton se trouve dans la page « Informations » d'un média Plex → Afficher le XML (`X-Plex-Token`).
1. Ouvrez l'appli et connectez-vous avec **votre** compte Plex (le propriétaire du serveur est administrateur automatiquement).
2. Onglet **Réglages** : serveur multimédia (Plex ou Jellyfin) et ses accès, clé TMDB (gratuite sur themoviedb.org), adresse de qBittorrent et mot de passe, dossiers de transfert. Les clés sont rangées dans `data/secrets.json` (droits restreints), jamais dans `config.toml`.
3. Les invités se connectent de la même façon ; avec Plex, seuls les comptes qui ont accès à **votre** serveur entrent.

Si l'appli est derrière un nom de domaine (tunnel, reverse proxy), ajoutez ce nom dans « Noms de domaine autorisés ».

## Suivi et heure estimée

Pour chaque demande liée à un téléchargement, l'invité voit une barre d'avancement : téléchargement (qBittorrent) → transfert vers le dossier d'arrivée → analyse par Plex. L'heure estimée additionne le temps de téléchargement restant (donné par qBittorrent), la copie (débit mesuré, sinon supposé), le délai d'attente de kesal-rangeur et une marge d'analyse (réglables).

## qBittorrent, VPN et transfert

- **Si qBittorrent est injoignable, ou n'a aucune connexion (VPN tombé), l'appli n'envoie rien** et le dit. Un contrôle de VPN supplémentaire est possible (par exemple l'API de gluetun).
- Quand un téléchargement est terminé, l'appli **copie** les vidéos et sous-titres vers le **dossier d'arrivée de kesal-rangeur** (lien physique si possible, sinon copie). La source n'est jamais modifiée ni supprimée (le partage continue), et un fichier existant n'est jamais écrasé.
- Les titres **adultes** vont dans un **dossier séparé**, à placer hors de vos bibliothèques partagées (ils ne sont pas annoncés comme « disponibles » aux autres).
- **Essai à blanc activé par défaut** : l'appli calcule et affiche ce qu'elle copierait, sans rien copier. Désactivez-le dans les Réglages une fois les plans vérifiés.
- Si qBittorrent tourne dans Docker, indiquez la correspondance de chemins (par exemple `/downloads => /mnt/torrents`).

## Plex ou Jellyfin

Choisissez **un serveur multimédia** dans les Réglages (`media_server = "plex"` ou `"jellyfin"`) :

| | Plex | Jellyfin |
|---|---|---|
| Connexion des utilisateurs | compte Plex (seuls les invités de votre serveur entrent) | identifiant + mot de passe Jellyfin |
| Administrateur | le propriétaire du serveur | un administrateur Jellyfin |
| Disponibilité des titres | lue sur Plex (jeton du propriétaire) | lue sur Jellyfin (clé API : Tableau de bord → Clés API) |

Jellyfin : le mot de passe n'est jamais gardé, la session Jellyfin ouverte pour la vérification est refermée aussitôt, et 5 échecs sur un identifiant bloquent les essais 10 minutes.

## Sécurité

- Connexion par plex.tv (OAuth) ou par compte Jellyfin ; la session est un cookie `HttpOnly`. Les actions d'administration sont réservées au propriétaire du serveur (et aux noms listés dans `admins`).
- Rien ne se fait depuis un autre site (contrôle de l'origine).
- Exposez l'appli sur Internet seulement derrière HTTPS (tunnel, reverse proxy).

## Licence

GPL-3.0-or-later. Ce produit utilise l'API TMDB mais n'est ni approuvé ni certifié par TMDB.
