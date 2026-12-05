'use strict';
// Interface : DOM construit avec textContent (jamais innerHTML sur des données reçues).
const $ = (s) => document.querySelector(s);
function h(tag, attrs, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (k === 'class') e.className = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (v === true) e.setAttribute(k, '');
    else if (v !== false && v != null) e.setAttribute(k, v);
  }
  for (const k of kids.flat()) if (k != null && k !== false) e.append(k.nodeType ? k : document.createTextNode(String(k)));
  return e;
}
function toast(m) { const t = $('#toast'); t.textContent = m; t.classList.add('on'); clearTimeout(toast.t); toast.t = setTimeout(() => t.classList.remove('on'), 4500); }
async function api(path, opt = {}) {
  const o = { credentials: 'same-origin', ...opt };
  if (o.json !== undefined) { o.method = o.method || 'POST'; o.headers = { 'Content-Type': 'application/json' }; o.body = JSON.stringify(o.json); }
  const r = await fetch(path, o);
  let d = {}; try { d = await r.json(); } catch (e) {}
  if (!r.ok) { const err = new Error(d.error || ('Erreur ' + r.status)); err.status = r.status; throw err; }
  return d;
}
const fmtTime = (ts) => {
  if (!ts) return null;
  const d = new Date(ts * 1000), n = new Date();
  const day0 = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day0(d) - day0(n)) / 86400000);
  const hm = d.toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
  if (diff === 0) return 'aujourd’hui vers ' + hm;
  if (diff === 1) return 'demain vers ' + hm;
  return d.toLocaleDateString('fr-FR', { weekday: 'long', day: 'numeric', month: 'long' }) + ' vers ' + hm;
};
const fmtSize = (b) => b >= 1e9 ? (b / 1e9).toFixed(1) + ' Go' : (b / 1e6).toFixed(0) + ' Mo';
const fmtSpeed = (b) => b > 1e6 ? (b / 1e6).toFixed(1) + ' Mo/s' : (b / 1e3).toFixed(0) + ' Ko/s';

let me = null, loginMode = 'plex', page = 'recherche', timer = null, cfgCache = null;
const STATUS = { pending: ['En attente', 'warn'], accepted: ['Acceptée', 'blue'], refused: ['Refusée', 'bad'], available: ['Disponible', 'ok'] };

async function start() {
  try { const d = await api('/api/me'); me = d.user; loginMode = d.login || 'plex'; } catch (e) { me = null; }
  renderShell();
  route();
}
function renderShell() {
  const nav = $('#nav'); nav.replaceChildren();
  if (me) {
    const tabs = [['recherche', 'Recherche'], ['mes', 'Mes demandes']];
    if (me.admin) tabs.push(['demandes', 'Demandes reçues'], ['telechargements', 'Téléchargements'], ['adulte', 'Adulte'], ['reglages', 'Réglages']);
    for (const [k, l] of tabs) nav.append(h('a', { class: page === k ? 'on' : '', onclick: () => go(k) }, l));
  }
  const w = $('#who'); w.replaceChildren();
  if (me) w.append(me.name + (me.admin ? ' (administrateur) ' : ' '), h('button', { onclick: async () => { await api('/api/auth/logout', { method: 'POST' }); me = null; renderShell(); route(); } }, 'Se déconnecter'));
}
function go(p) { page = p; renderShell(); route(); }
function route() {
  clearInterval(timer);
  const m = $('#main'); m.replaceChildren();
  if (!me) return loginMode === 'jellyfin' ? loginJellyfin(m) : login(m);
  const pages = { recherche, mes, demandes, telechargements, adulte, reglages };
  (pages[page] || recherche)(m);
}

// ───── connexion ─────
function login(m) {
  const msg = h('p', { class: 'mut' }, 'Utilisez le compte Plex avec lequel vous avez été invité.');
  const b = h('button', { class: 'primary', onclick: async () => {
    b.disabled = true; msg.textContent = 'Ouverture de Plex…';
    const win = window.open('', '_blank'); // ouvert tout de suite : sinon le navigateur bloque la fenêtre
    try {
      const s = await api('/api/auth/start', { method: 'POST' });
      if (win) win.location = s.url; else msg.append(' ', h('a', { href: s.url, target: '_blank', rel: 'noopener' }, 'Cliquez ici pour ouvrir Plex.'));
      msg.textContent = 'Autorisez l’accès dans la fenêtre Plex, puis revenez ici…';
      for (let i = 0; i < 150; i++) {
        await new Promise((r) => setTimeout(r, 2000));
        const p = await api(`/api/auth/poll?pin=${s.pin}&secret=${s.secret}`);
        if (p.status === 'ok') { if (win) win.close(); return start(); }
        if (p.status === 'refused') { if (win) win.close(); msg.textContent = p.error; b.disabled = false; return; }
      }
      msg.textContent = 'Délai dépassé, recommencez.'; b.disabled = false;
    } catch (e) { if (win) win.close(); msg.textContent = e.message; b.disabled = false; }
  } }, 'Se connecter avec Plex');
  m.append(h('div', { class: 'login' }, h('h2', {}, 'Demandez vos films et séries'), msg, b));
}

function loginJellyfin(m) {
  const msg = h('p', { class: 'mut' }, 'Utilisez votre compte Jellyfin.');
  const u = h('input', { type: 'text', placeholder: 'Identifiant', autocomplete: 'username', autofocus: true });
  const p = h('input', { type: 'password', placeholder: 'Mot de passe', autocomplete: 'current-password' });
  const go = async (ev) => {
    ev.preventDefault();
    try { await api('/api/auth/jellyfin', { json: { username: u.value, password: p.value } }); start(); } catch (e) { msg.textContent = e.message; p.value = ''; }
  };
  m.append(h('form', { class: 'login', onsubmit: go }, h('h2', {}, 'Demandez vos films et séries'), msg, h('div', { class: 'row', style: 'justify-content:center' }, u, p), h('p', {}, h('button', { class: 'primary', type: 'submit' }, 'Se connecter'))));
}

// ───── recherche ─────
function badge(label, a) {
  if (!a) return null;
  if (a.state === 'available') return h('span', { class: 'chip ok' }, '✓ ' + label + ' : disponible');
  if (a.state === 'partial') return h('span', { class: 'chip warn' }, label + ' : partiel (manque ' + a.missing.map((s) => 'saison ' + s).join(', ') + ')');
  return h('span', { class: 'chip' }, label + ' : absent');
}
function card(r) {
  const chips = [badge(r.server, r.avail)];
  if (r.request) { const [l, c] = STATUS[r.request.status]; chips.push(h('span', { class: 'chip ' + c }, (r.request.mine ? 'Votre demande' : 'Déjà demandé') + ' : ' + l.toLowerCase())); }
  if (r.adult) chips.push(h('span', { class: 'chip bad' }, 'adulte'));
  else if (r.tmdb_adult) chips.push(h('span', { class: 'chip warn' }, 'TMDB : adulte ?'));
  const acts = [];
  const plexFull = r.avail.state === 'available';
  if (r.avail.url) acts.push(h('a', { class: 'btn', href: r.avail.url, target: '_blank', rel: 'noopener' }, 'Ouvrir sur ' + r.server));
  if (!plexFull && !r.request) acts.push(h('button', { class: 'primary', onclick: async (ev) => {
    ev.target.disabled = true;
    try { await api('/api/requests', { json: { media: r.media, id: r.id } }); toast('Demande envoyée ✓'); r.request = { status: 'pending', mine: true }; ev.target.closest('.card').replaceWith(card(r)); }
    catch (e) { toast(e.message); ev.target.disabled = false; }
  } }, 'Demander'));
  if (me.admin) {
    acts.push(h('label', { class: 'mut' }, h('input', { type: 'checkbox', checked: !!r.adult, onchange: async (ev) => {
      try { await api('/api/admin/adult', { json: { media: r.media, id: r.id, adult: ev.target.checked } }); toast(ev.target.checked ? 'Marqué adulte : caché des autres' : 'Plus adulte'); } catch (e) { toast(e.message); }
    } }), ' adulte'));
    acts.push(h('button', { onclick: () => linkDialog(r) }, 'Lier à un titre de ' + r.server));
  }
  return h('div', { class: 'card' },
    r.poster ? h('img', { src: r.poster, alt: '', loading: 'lazy' }) : h('div', { class: 'noimg' }),
    h('div', { class: 'body' }, h('h3', {}, r.title + (r.year ? ' (' + r.year + ')' : '') + (r.media === 'tv' ? ' — série' : '')), h('div', { class: 'chips' }, chips), h('p', {}, r.overview || ''), h('div', { class: 'row' }, acts)));
}
function recherche(m) {
  const out = h('div', {});
  const inp = h('input', { type: 'search', placeholder: 'Titre d’un film ou d’une série…', autofocus: true });
  let t;
  inp.addEventListener('input', () => { clearTimeout(t); t = setTimeout(go, 350); });
  async function go() {
    const q = inp.value.trim(); out.replaceChildren();
    if (q.length < 2) return;
    out.append(h('p', { class: 'mut' }, 'Recherche…'));
    try { const d = await api('/api/search?q=' + encodeURIComponent(q)); out.replaceChildren(...(d.results.length ? d.results.map(card) : [h('p', { class: 'mut' }, 'Aucun résultat.')])); }
    catch (e) { out.replaceChildren(h('div', { class: 'banner bad' }, e.message)); }
  }
  m.append(inp, out);
}
function linkDialog(r) {
  const dlg = h('dialog', {}), res = h('div', {}), q = h('input', { type: 'search', placeholder: 'Titre tel qu’il est sur votre serveur…', value: r.title });
  const doSearch = async () => { const d = await api('/api/admin/plex-search?q=' + encodeURIComponent(q.value)); res.replaceChildren(...d.items.map((i) => h('div', { class: 'row' }, h('button', { onclick: async () => { await api('/api/admin/link', { json: { media: r.media, id: r.id, rating_key: i.rating_key, title: i.title } }); toast('Lien enregistré'); dlg.close(); } }, 'Lier'), i.title + (i.year ? ' (' + i.year + ')' : '') + ' — ' + (i.media === 'tv' ? 'série' : 'film')))); if (!d.items.length) res.replaceChildren(h('p', { class: 'mut' }, 'Rien trouvé sur le serveur.')); };
  q.addEventListener('input', () => { clearTimeout(q.t); q.t = setTimeout(doSearch, 300); });
  dlg.append(h('h3', {}, 'Lier « ' + r.title + ' » à un titre de ' + r.server), h('p', { class: 'mut' }, 'Utile quand le serveur a mal identifié le film : il apparaîtra alors comme disponible.'), q, res,
    h('div', { class: 'row' }, h('button', { class: 'danger', onclick: async () => { await api('/api/admin/link', { json: { media: r.media, id: r.id } }); toast('Lien supprimé'); dlg.close(); } }, 'Supprimer le lien'), h('button', { onclick: () => dlg.close() }, 'Fermer')));
  document.body.append(dlg); dlg.addEventListener('close', () => dlg.remove()); dlg.showModal(); doSearch();
}

// ───── mes demandes ─────
function progressBlock(p) {
  if (!p) return null;
  const eta = fmtTime(p.eta_plex);
  return h('div', {}, h('div', { class: 'bar' }, h('i', { style: 'width:' + p.percent + '%' })),
    h('div', { class: 'mut' }, p.label + ' — ' + p.percent + ' %' + (p.speed ? ' (' + fmtSpeed(p.speed) + ')' : '')),
    eta ? h('div', {}, '📺 Disponible ', h('b', {}, eta)) : (p.phase === 'error' ? h('div', { class: 'mut' }, 'L’administrateur s’en occupe.') : h('div', { class: 'mut' }, 'Heure estimée : calcul en cours…')));
}
async function mes(m) {
  const box = h('div', {}); m.append(box);
  async function load() {
    const d = await api('/api/requests/mine');
    box.replaceChildren(h('p', { class: 'mut' }, `Demandes cette semaine : ${d.used} / ${d.limit}`),
      ...(d.requests.length ? d.requests.map((r) => { const [l, c] = STATUS[r.status];
        return h('div', { class: 'card' }, r.poster ? h('img', { src: r.poster, alt: '' }) : h('div', { class: 'noimg' }),
          h('div', { class: 'body' }, h('h3', {}, r.title + (r.year ? ' (' + r.year + ')' : '')), h('div', { class: 'chips' }, h('span', { class: 'chip ' + c }, l), h('span', { class: 'chip' }, 'demandé le ' + new Date(r.created * 1000).toLocaleDateString('fr-FR'))),
            r.message ? h('p', {}, '💬 ' + r.message) : null, progressBlock(r.progress))); })
        : [h('p', { class: 'mut' }, 'Vous n’avez encore rien demandé. Cherchez un titre dans « Recherche ».')]));
  }
  try { await load(); } catch (e) { box.replaceChildren(h('div', { class: 'banner bad' }, e.message)); }
  timer = setInterval(() => load().catch(() => {}), 10000);
}

// ───── administration : demandes ─────
async function demandes(m) {
  const box = h('div', {}); m.append(box);
  async function load() {
    const d = await api('/api/admin/requests');
    const dec = async (id, status) => { let message = ''; if (status === 'refused') { message = prompt('Message pour la personne (facultatif) :') ?? null; if (message === null) return; } await api(`/api/admin/requests/${id}/decide`, { json: { status, message } }); load(); };
    box.replaceChildren(h('div', { class: 'row' }, h('button', { onclick: async () => { await api('/api/admin/refresh', { method: 'POST' }); toast('Bibliothèque relue'); load(); } }, 'Actualiser la bibliothèque')),
      ...(d.requests.length ? d.requests.map((r) => { const [l, c] = STATUS[r.status];
        return h('div', { class: 'card' }, r.poster ? h('img', { src: r.poster, alt: '' }) : h('div', { class: 'noimg' }),
          h('div', { class: 'body' }, h('h3', {}, r.title + (r.year ? ' (' + r.year + ')' : '')), h('div', { class: 'chips' }, h('span', { class: 'chip ' + c }, l), h('span', { class: 'chip' }, 'par ' + r.user), h('span', { class: 'chip' }, new Date(r.created * 1000).toLocaleDateString('fr-FR')), r.adult ? h('span', { class: 'chip bad' }, 'adulte') : null, r.has_torrent ? h('span', { class: 'chip blue' }, 'téléchargement lié') : null),
            r.message ? h('p', {}, '💬 ' + r.message) : null,
            r.status === 'available' ? null : h('div', { class: 'row' }, r.status !== 'accepted' ? h('button', { class: 'primary', onclick: () => dec(r.id, 'accepted') }, 'Accepter') : null, r.status !== 'refused' ? h('button', { class: 'danger', onclick: () => dec(r.id, 'refused') }, 'Refuser') : null,
              (r.status === 'accepted' && !r.has_torrent) ? h('button', { onclick: () => { window.preselect = r.id; go('telechargements'); } }, 'Ajouter un téléchargement') : null))); })
        : [h('p', { class: 'mut' }, 'Aucune demande.')]));
  }
  try { await load(); } catch (e) { box.replaceChildren(h('div', { class: 'banner bad' }, e.message)); }
  timer = setInterval(() => load().catch(() => {}), 15000);
}

// ───── administration : téléchargements ─────
async function telechargements(m) {
  const top = h('div', {}), form = h('div', {}), list = h('div', {});
  m.append(top, form, list);
  const reqs = (await api('/api/admin/requests').catch(() => ({ requests: [] }))).requests.filter((r) => r.status === 'accepted' || r.status === 'pending');
  const link = h('input', { type: 'text', placeholder: 'Lien magnet ou adresse d’un fichier .torrent que vous avez choisi' });
  const file = h('input', { type: 'file', accept: '.torrent' });
  const sel = h('select', {}, h('option', { value: '' }, '— aucune demande (ajout libre) —'), reqs.map((r) => h('option', { value: r.id }, `${r.title}${r.year ? ' (' + r.year + ')' : ''} — ${r.user}`)));
  if (window.preselect) { sel.value = String(window.preselect); window.preselect = null; }
  const ttl = h('input', { type: 'text', placeholder: 'Titre (si ajout libre)' });
  const adult = h('input', { type: 'checkbox' });
  const send = h('button', { class: 'primary', onclick: async () => {
    const fd = new FormData();
    fd.set('link', link.value); if (file.files[0]) fd.set('file', file.files[0]);
    if (sel.value) fd.set('request_id', sel.value); else fd.set('title', ttl.value);
    fd.set('adult', adult.checked ? 'true' : 'false');
    send.disabled = true;
    try { await api('/api/admin/torrents/add', { method: 'POST', body: fd }); toast('Envoyé à qBittorrent ✓'); link.value = ''; file.value = ''; load(); }
    catch (e) { toast(e.message); } finally { send.disabled = false; }
  } }, 'Envoyer à qBittorrent');
  form.append(h('fieldset', {}, h('legend', {}, 'Ajouter un téléchargement'),
    h('p', { class: 'mut' }, 'Seul vous ajoutez un téléchargement, avec un lien ou un fichier que vous fournissez. Une demande ne lance jamais rien toute seule. Si qBittorrent ou le VPN est en panne, rien n’est envoyé.'),
    h('div', { class: 'row' }, link), h('div', { class: 'row' }, file), h('div', { class: 'row' }, sel), h('div', { class: 'row' }, ttl),
    h('label', { class: 'row' }, adult, ' Titre adulte (dossier séparé, hors Plex partagé)'), send));
  async function load() {
    const d = await api('/api/admin/torrents');
    const q = d.qbit;
    top.replaceChildren(
      q.error ? h('div', { class: 'banner bad' }, '⚠ ' + q.error) : h('div', { class: 'banner ' + (q.connection === 'disconnected' ? 'bad' : 'ok') }, 'qBittorrent ' + q.version + ' — connexion : ' + (q.connection === 'connected' ? 'OK' : q.connection === 'firewalled' ? 'OK (pare-feu)' : 'AUCUNE (VPN tombé ?)')),
      d.essai ? h('div', { class: 'banner warn' }, '🧪 Essai à blanc actif : les téléchargements terminés sont analysés, mais AUCUN fichier n’est copié. Désactivez-le dans Réglages après avoir vérifié les plans ci-dessous.') : null);
    list.replaceChildren(h('h2', {}, 'Suivi'), ...(d.torrents.length ? d.torrents.map((t) => h('div', { class: 'card' }, h('div', { class: 'body' },
      h('h3', {}, t.title), h('div', { class: 'chips' }, t.adult ? h('span', { class: 'chip bad' }, 'adulte') : null, t.request_id ? h('span', { class: 'chip' }, 'demande #' + t.request_id) : null, t.state ? h('span', { class: 'chip' }, t.state) : null, t.simulated ? h('span', { class: 'chip warn' }, 'simulation') : null),
      progressBlock(t.progress), t.name ? h('div', { class: 'mut' }, t.name) : null, t.error ? h('div', { class: 'banner bad' }, t.error) : null,
      t.plan.files ? h('details', {}, h('summary', {}, `Plan de copie : ${t.plan.files} fichier(s), ${fmtSize(t.plan.bytes)}`), h('pre', {}, t.plan.list.map((p) => p.src + '\n  → ' + p.dst).join('\n'))) : null,
      h('div', { class: 'row' }, h('button', { onclick: () => act(t.id, 'pause') }, 'Pause'), h('button', { onclick: () => act(t.id, 'resume') }, 'Reprendre'),
        h('button', { class: 'danger', onclick: () => confirm('Retirer de qBittorrent ? Les fichiers téléchargés sont conservés.') && act(t.id, 'remove') }, 'Retirer'), h('button', { onclick: () => act(t.id, 'forget') }, 'Oublier le suivi'))))) : [h('p', { class: 'mut' }, 'Aucun téléchargement suivi.')]));
  }
  async function act(id, action) { try { await api(`/api/admin/torrents/${id}/action`, { json: { action } }); load(); } catch (e) { toast(e.message); } }
  try { await load(); } catch (e) { list.replaceChildren(h('div', { class: 'banner bad' }, e.message)); }
  timer = setInterval(() => load().catch(() => {}), 5000);
}

// ───── administration : adulte ─────
async function adulte(m) {
  m.append(h('p', { class: 'mut' }, 'Ces titres sont cachés de tous les autres utilisateurs (recherche, fiches, demandes). Pour marquer un titre, cherchez-le dans « Recherche » et cochez « adulte ».'));
  const box = h('div', {}); m.append(box);
  const d = await api('/api/admin/adult');
  box.append(...(d.adult.length ? d.adult.map((a) => h('div', { class: 'row' }, h('button', { onclick: async () => { const [media, id] = a.key.split(':'); await api('/api/admin/adult', { json: { media, id: +id, adult: false } }); go('adulte'); } }, 'Retirer'), a.title + ' (' + a.key + ')')) : [h('p', { class: 'mut' }, 'Aucun titre marqué.')]));
}

// ───── réglages ─────
async function reglages(m) {
  const d = await api('/api/admin/settings'), st = await api('/api/admin/status');
  const c = d.config, S = d.secrets_set, f = {};
  const inp = (path, label, type = 'text', hint) => { const v = path.split('.').reduce((o, k) => o && o[k], c); const e = h('input', { type, value: type === 'checkbox' ? null : (Array.isArray(v) ? v.join(', ') : v ?? ''), checked: type === 'checkbox' ? !!v : null }); f[path] = [e, Array.isArray(v) ? 'list' : type]; return h('label', { class: type === 'checkbox' ? 'chk' : '' }, type === 'checkbox' ? [e, label] : [label, e, hint ? h('span', { class: 'mut' }, hint) : null]); };
  const sec = (k, label) => { const e = h('input', { type: 'password', placeholder: S[k] ? '(enregistré — laisser vide pour garder)' : '(non renseigné)', autocomplete: 'off' }); f['@' + k] = [e, 'secret']; return h('label', {}, label, e); };
  const pm = h('textarea', { rows: 2, placeholder: '/downloads => /run/media/…/Torrents' }); pm.value = (c.qbittorrent.path_map || []).map((p) => p.join(' => ')).join('\n');
  const ms = h('select', {}, h('option', { value: 'plex' }, 'Plex'), h('option', { value: 'jellyfin' }, 'Jellyfin')); ms.value = c.media_server;
  const dot = (ok) => ok ? '🟢' : '🔴';
  m.append(h('div', { class: 'banner' }, `${dot(!st.library.error && st.library.count)} ${st.library.server === 'jellyfin' ? 'Jellyfin' : 'Plex'} : ${st.library.error || st.library.count + ' titres'}  ·  ${dot(st.qbittorrent.ok)} qBittorrent : ${st.qbittorrent.ok ? st.qbittorrent.version : st.qbittorrent.error}`));
  const form = h('form', { onsubmit: async (ev) => {
    ev.preventDefault();
    const cfg = JSON.parse(JSON.stringify(c)), secrets = {};
    for (const [path, [e, t]] of Object.entries(f)) {
      if (t === 'secret') { secrets[path.slice(1)] = e.value; continue; }
      let v = t === 'checkbox' ? e.checked : t === 'number' ? Number(e.value) : t === 'list' ? e.value.split(',').map((x) => x.trim()).filter(Boolean) : e.value.trim();
      const ks = path.split('.'); let o = cfg; ks.slice(0, -1).forEach((k) => o = o[k]); o[ks.at(-1)] = v;
    }
    cfg.qbittorrent.path_map = pm.value.split('\n').map((l) => l.split('=>').map((x) => x.trim())).filter((p) => p.length === 2 && p[0] && p[1]);
    cfg.media_server = ms.value;
    try { await api('/api/admin/settings', { json: { config: cfg, secrets } }); toast('Réglages enregistrés ✓'); go('reglages'); } catch (e) { toast(e.message); }
  } },
    h('fieldset', {}, h('legend', {}, 'Général'), h('div', { class: 'grid' }, inp('essai', '🧪 Essai à blanc (ne rien copier)', 'checkbox'), inp('requests.limit_per_week', 'Demandes par personne et par semaine', 'number'), inp('language', 'Langue des fiches TMDB'), inp('refresh_minutes', 'Relecture de Plex (minutes)', 'number'), inp('admins', 'Autres administrateurs (noms Plex, séparés par des virgules)'), inp('allowed_hosts', 'Noms de domaine autorisés (derrière un tunnel)'))),
    h('fieldset', {}, h('legend', {}, 'Serveur multimédia'), h('p', { class: 'mut' }, 'Choisissez celui que vos utilisateurs utilisent : ils se connectent avec leur compte de ce serveur, et la disponibilité des titres est lue dessus.'), h('div', { class: 'grid' }, h('label', {}, 'Serveur', ms), inp('plex.url', 'Plex : adresse'), sec('plex', 'Plex : jeton (propriétaire)'), inp('plex.hide_libraries', 'Plex : bibliothèques à ignorer (séparées par des virgules)'), inp('jellyfin.url', 'Jellyfin : adresse'), sec('jellyfin', 'Jellyfin : clé API (Tableau de bord → Clés API)'))),
    h('fieldset', {}, h('legend', {}, 'TMDB et notifications'), h('div', { class: 'grid' }, sec('tmdb', 'Clé API TMDB'), inp('homeassistant.url', 'Adresse de Home Assistant'), inp('homeassistant.notify_service', 'Service de notification (ex. notify.mobile_app_…)'), sec('homeassistant', 'Jeton d’accès Home Assistant'))),
    h('fieldset', {}, h('legend', {}, 'qBittorrent'), h('div', { class: 'grid' }, inp('qbittorrent.url', 'Adresse de qBittorrent'), inp('qbittorrent.username', 'Identifiant'), sec('qbittorrent', 'Mot de passe'), inp('qbittorrent.save_path', 'Dossier de sauvegarde (vu par qBittorrent)'), inp('qbittorrent.vpn_status_url', 'Contrôle du VPN (facultatif, ex. gluetun /v1/vpn/status)'), inp('qbittorrent.require_connected', 'Refuser d’ajouter sans connexion (VPN tombé)', 'checkbox'), h('label', {}, 'Correspondance de chemins (une par ligne : chemin qBittorrent => chemin de cette appli)', pm))),
    h('fieldset', {}, h('legend', {}, 'Transfert vers kesal-rangeur'), h('div', { class: 'grid' }, inp('transfer.arrival_dir', 'Dossier d’arrivée de kesal-rangeur' ), inp('transfer.adult_dir', 'Dossier adulte séparé (hors bibliothèque partagée)'), inp('transfer.settle_minutes', 'Attente de kesal-rangeur avant rangement (minutes)', 'number'), inp('transfer.margin_minutes', 'Marge d’analyse Plex (minutes)', 'number'), inp('transfer.copy_mb_per_s', 'Débit de copie supposé (Mo/s)', 'number'))),
    h('button', { class: 'primary', type: 'submit' }, 'Enregistrer'));
  m.append(form);
}

start();
