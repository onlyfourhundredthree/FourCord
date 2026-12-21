// @description Arkadaşlıktan çıkarıldığında, sunucudan atıldığında veya gruptan çıkarıldığında bildirir; geçmişi eklentinin ayarlarından veya gelen kutusundaki düğmeden görülebilir.
// @version 1.4.2
// @author 1078973188718993418
// @platform desktop
// @permissions gateway discord

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

const settings = phoenix.settings.define({
  // The history also opens from the inbox button; these put it where the plugin's settings are.
  showHistory: {
    type: "button",
    title: L("Geçmişi Göster", "Show History"),
    description: L(
      "Kaydedilen bütün ilişki bildirimlerini aç",
      "Open every recorded relationship notification",
    ),
    onPress() {
      try {
        showHistory();
      } catch (e) {
        phoenix.log.warn("relationship-notifier: geçmiş gösterilemedi", e);
      }
    },
  },
  openWeb: {
    type: "button",
    title: L("Web'de aç", "Open in Browser"),
    description: L(
      "Geçmişi tarayıcıda şık bir sayfa olarak aç",
      "Open the history in the browser as a page",
    ),
    onPress() {
      openWebHistory();
    },
  },
  clearHistory: {
    type: "button",
    title: L("Geçmişi Temizle", "Clear History"),
    description: L("Kaydedilen bütün bildirimleri sil", "Delete every recorded notification"),
    onPress() {
      clearHistory().catch((e) => phoenix.log.warn("relationship-notifier: geçmiş temizlenemedi", e));
    },
  },
  notices: {
    type: "switch",
    title: L("Ekranda Uyarı Göster", "Show On-Screen Notice"),
    description: L(
      "Çıkarıldığında bildirime ek olarak ekranda bir uyarı da göster (hiçbir bildirimi kaçırmak istemiyorsan bunu kullan).",
      "Also show a notice on your screen when removed (use this if you don't want to miss any notifications).",
    ),
    default: false,
  },
  offlineRemovals: {
    type: "switch",
    title: L("Çevrimdışıyken Çıkarılmalar", "Offline Removals"),
    description: L(
      "Discord'u açarken, çevrimdışıyken çıkarıldıysan bildir.",
      "Notify you when starting Discord if you were removed while offline.",
    ),
    default: true,
  },
  friends: {
    type: "switch",
    title: L("Arkadaşlar", "Friends"),
    description: L("Bir arkadaşın seni çıkardığında bildir", "Notify when a friend removes you"),
    default: true,
  },
  friendRequestCancels: {
    type: "switch",
    title: L("İptal Edilen İstekler", "Cancelled Requests"),
    description: L(
      "Bir arkadaşlık isteği iptal edildiğinde bildir",
      "Notify when a friend request is cancelled",
    ),
    default: true,
  },
  servers: {
    type: "switch",
    title: L("Sunucular", "Servers"),
    description: L("Bir sunucudan çıkarıldığında bildir", "Notify when removed from a server"),
    default: true,
  },
  groups: {
    type: "switch",
    title: L("Gruplar", "Groups"),
    description: L("Bir grup sohbetinden çıkarıldığında bildir", "Notify when removed from a group chat"),
    default: true,
  },
});

const CDN = "https://cdn.discordapp.com";
/// Relationship types, as Discord numbers them.
const FRIEND = 1;
const INCOMING_REQUEST = 3;
/// Channel type of a group DM.
const GROUP_DM = 3;
/// How long an action of your own keeps its id out of the notifications.
const OWN_TTL = 60 * 1000;
/// The same notification is never shown twice within this time.
const DUPLICATE_TTL = 10 * 1000;

const TEXT = {
  friendRemoved: (user) => L(`${user} seni arkadaşlıktan çıkardı.`, `${user} removed you as a friend.`),
  requestRemoved: (user) =>
    L(
      `${user} kullanıcısından gelen arkadaşlık isteği kaldırıldı.`,
      `A friend request from ${user} has been removed.`,
    ),
  serverRemoved: (name) => L(`${name} sunucusundan çıkarıldın.`, `You were removed from the server ${name}.`),
  groupRemoved: (name) => L(`${name} grubundan çıkarıldın.`, `You were removed from the group ${name}.`),
  groupGone: (name) => L(`Artık ${name} grubunda değilsin.`, `You are no longer in the group ${name}.`),
  serverGone: (name) => L(`Artık ${name} sunucusunda değilsin.`, `You are no longer in the server ${name}.`),
  friendGone: (user) => L(`Artık ${user} ile arkadaş değilsin.`, `You are no longer friends with ${user}.`),
  requestRevoked: (user) =>
    L(
      `${user} kullanıcısının arkadaşlık isteği geri çekildi.`,
      `Friend request from ${user} has been revoked.`,
    ),
};

let alive = true;
/// The account in front: { uid, data, dirty, syncing }. Null until Phoenix has one.
let state = null;
/// Serializes every sync, so two of them never overlap.
let chain = Promise.resolve();

/// Things you did yourself (kind -> id -> expiry), so their gateway echo is not a removal.
const own = { friend: new Map(), guild: new Map(), group: new Map() };
/// Notification key -> time, against showing one twice.
const recent = new Map();

phoenix.onUnload(() => {
  alive = false;
  flush(state);
});

function enqueue(job) {
  chain = chain.then(job).catch((e) => phoenix.log.warn("relationship-notifier: işlem başarısız", e));
  return chain;
}

// ---------------------------------------------------------------------------
// Names and icons
// ---------------------------------------------------------------------------

/// "Global Name (username)", like Vencord's getUniqueUsername.
function userName(user, fallback) {
  if (!user) return String(fallback ?? "");
  const username = user.username || String(fallback ?? "");
  const legacy = user.discriminator && user.discriminator !== "0" ? `${username}#${user.discriminator}` : username;
  return user.global_name && user.global_name !== username ? `${user.global_name} (${legacy})` : legacy;
}

const avatarUrl = (user) => (user?.id && user.avatar ? `${CDN}/avatars/${user.id}/${user.avatar}.png` : undefined);
const guildIcon = (id, icon) => (id && icon ? `${CDN}/icons/${id}/${icon}.png` : undefined);
const groupIcon = (id, icon) => (id && icon ? `${CDN}/channel-icons/${id}/${icon}.png` : undefined);

/// A group's name, or its members' names like Discord's own list when it has none.
function groupName(channel) {
  if (channel?.name) return String(channel.name);
  const names = (channel?.recipients ?? []).map((r) => r?.username).filter(Boolean);
  return names.length ? names.join(", ") : L("Adsız Grup", "Unnamed Group");
}

// ---------------------------------------------------------------------------
// Snapshot of the account's friends, servers and groups
// ---------------------------------------------------------------------------

const keyOf = (uid) => `snapshot:${uid}`;

const plain = (v) => (v && typeof v === "object" && !Array.isArray(v) ? v : {});

function normalize(saved) {
  return {
    friends: plain(saved?.friends),
    requests: plain(saved?.requests),
    guilds: plain(saved?.guilds),
    groups: plain(saved?.groups),
  };
}

function flush(st) {
  if (!st?.dirty) return;
  st.dirty = false;
  try {
    phoenix.storage.set(keyOf(st.uid), st.data);
  } catch (e) {
    phoenix.log.warn("relationship-notifier: kayıt yazılamadı", e);
  }
}

/// Writes soon, not on every change: a start can touch many servers at once.
function markDirty(st) {
  if (!st || st.dirty) return;
  st.dirty = true;
  phoenix
    .sleep(1500)
    .then(() => flush(st))
    .catch(() => {});
}

/// Makes `uid` the account in front, with what was saved for it last time.
function activate(uid) {
  if (!uid) return null;
  if (state?.uid === uid) return state;
  flush(state);
  let saved;
  try {
    saved = phoenix.storage.get(keyOf(uid));
  } catch (e) {
    phoenix.log.warn("relationship-notifier: kayıt okunamadı", e);
  }
  state = { uid: String(uid), data: normalize(saved), dirty: false, syncing: null };
  return state;
}

/// Takes `id` out of a snapshot list, remembering it for a sync that is in flight.
function drop(st, cat, id) {
  const had = st.data[cat][id];
  if (had !== undefined) {
    delete st.data[cat][id];
    markDirty(st);
  }
  st.syncing?.removed[cat].add(id);
  return had;
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// History of every notification, kept across starts
// ---------------------------------------------------------------------------

const HISTORY_KEY = "history";
/// Notifications kept; the oldest go first.
const HISTORY_LIMIT = 1000;

/// [{ t: time, k: "friend" | "request" | "guild" | "group", m: text, u: account,
///    i?: id of the person, server or group, h?: its avatar/icon hash, n?: name, un?/gn?: username, global name }],
/// oldest first. The optional parts are for the web page; older entries lack them.
const history = (() => {
  try {
    const saved = phoenix.storage.get(HISTORY_KEY);
    return Array.isArray(saved) ? saved.filter((item) => item && typeof item.m === "string") : [];
  } catch (e) {
    phoenix.log.warn("relationship-notifier: geçmiş okunamadı", e);
    return [];
  }
})();

/// `image` is the CDN link of an avatar or icon; only its hash is kept. `saved` is the snapshot entry.
function record(key, text, image, saved) {
  const [kind, id] = String(key).split(":");
  const item = { t: Date.now(), k: kind, m: text, u: state?.uid };
  if (id) item.i = id;
  const hash = /\/(?:avatars|icons|channel-icons)\/\d+\/(\w+)\./.exec(image ?? "")?.[1];
  if (hash) item.h = hash;
  if (saved?.un) item.un = String(saved.un).slice(0, 64);
  if (saved?.gn) item.gn = String(saved.gn).slice(0, 64);
  if (saved?.n && !saved.un) item.n = String(saved.n).slice(0, 100);
  history.push(item);
  if (history.length > HISTORY_LIMIT) history.splice(0, history.length - HISTORY_LIMIT);
  try {
    phoenix.storage.set(HISTORY_KEY, history);
  } catch (e) {
    phoenix.log.warn("relationship-notifier: geçmiş yazılamadı", e);
  }
}

function notify(key, text, image, shape, saved) {
  const now = Date.now();
  for (const [k, t] of recent) if (now - t > DUPLICATE_TTL) recent.delete(k);
  if (recent.has(key)) return;
  recent.set(key, now);
  record(key, text, image, saved);

  if (settings.notices) {
    try {
      // Discord's notice bar like Vencord's showNotice, or a toast where the runtime has none.
      if (phoenix.ui.showNotice) phoenix.ui.showNotice({ message: text, color: "warning" });
      else phoenix.ui.toast(text);
    } catch (e) {
      phoenix.log.warn("relationship-notifier: uyarı gösterilemedi", e);
    }
  }
  const options = { title: L("İlişki Bildirici", "Relationship Notifier"), body: text };
  try {
    phoenix.ui.notify(image ? { ...options, image, imageShape: shape } : options);
  } catch (e) {
    try {
      phoenix.ui.notify(options);
    } catch (e2) {
      phoenix.log.warn("relationship-notifier: bildirim gösterilemedi", e2);
    }
  }
}

// ---------------------------------------------------------------------------
// Your own actions
// ---------------------------------------------------------------------------

function mark(kind, id) {
  own[kind].set(id, Date.now() + OWN_TTL);
}

/// True once when `id` is one of yours still within its window.
function consume(kind, id) {
  const until = own[kind].get(id);
  if (until === undefined) return false;
  own[kind].delete(id);
  return until > Date.now();
}

const RULES = [
  {
    kind: "friend",
    filters: [
      { method: "DELETE", pathPrefix: "/users/@me/relationships/" },
      { method: "PUT", pathPrefix: "/users/@me/relationships/" },
    ],
    re: /^\/users\/@me\/relationships\/(\d+)$/,
  },
  {
    kind: "guild",
    filters: [
      { method: "DELETE", pathPrefix: "/users/@me/guilds/" },
      { method: "DELETE", pathPrefix: "/guilds/" },
      { method: "POST", pathPrefix: "/guilds/", pathSuffix: "/delete" },
    ],
    re: /^(?:\/users\/@me)?\/guilds\/(\d+)(?:\/delete)?$/,
  },
  {
    kind: "group",
    filters: [{ method: "DELETE", pathPrefix: "/channels/" }],
    re: /^\/channels\/(\d+)$/,
  },
];

function ownTarget(rule, method, path) {
  if (String(method).toUpperCase() === "PUT" && rule.kind !== "friend") return null;
  const m = rule.re.exec(String(path).split("?")[0]);
  return m ? m[1] : null;
}

try {
  for (const rule of RULES) {
    for (const filter of rule.filters) {
      // Marked as the request leaves, because Discord's echo can beat the reply.
      phoenix.discord.onRequest(filter, (req) => {
        const id = ownTarget(rule, req.method, req.path);
        if (id) mark(rule.kind, id);
      });
      // A request that failed changed nothing, so it must not hide a real removal.
      phoenix.discord.onResponse(filter, (res) => {
        if (res.status >= 200 && res.status < 300) return;
        const id = ownTarget(rule, res.method, res.path);
        if (id) own[rule.kind].delete(id);
      });
    }
  }
} catch (e) {
  phoenix.log.warn("relationship-notifier: kendi işlemlerin izlenemedi", e);
}

// ---------------------------------------------------------------------------
// Reading the lists from Discord
// ---------------------------------------------------------------------------

/// A GET of the account in front, retried while the app has not made a request of its own yet.
/// Null when it cannot be read.
async function get(path) {
  for (let attempt = 0; attempt < 8; attempt++) {
    if (!alive) return null;
    try {
      const res = await phoenix.discord.get(path);
      if (res.status === 429) {
        await phoenix.sleep(5000);
        continue;
      }
      if (!res.ok) return null;
      return res.json();
    } catch {
      await phoenix.sleep(4000);
    }
  }
  return null;
}

async function fetchRelationships() {
  const list = await get("/users/@me/relationships");
  if (!Array.isArray(list)) return null;
  const out = { friends: {}, requests: {}, types: new Map() };
  for (const rel of list) {
    const id = rel?.id ?? rel?.user?.id;
    if (!id) continue;
    out.types.set(String(id), rel.type);
    const entry = { n: userName(rel.user, rel.nickname ?? id) };
    // Kept apart from `n` so the history page can list the person under the name Discord shows.
    if (rel.user?.username) entry.un = rel.user.username;
    if (rel.user?.global_name) entry.gn = rel.user.global_name;
    const avatar = avatarUrl(rel.user);
    if (avatar) entry.a = avatar;
    if (rel.type === FRIEND) out.friends[id] = entry;
    else if (rel.type === INCOMING_REQUEST) out.requests[id] = entry;
  }
  return out;
}

async function fetchGuilds() {
  const out = {};
  let after = null;
  for (let page = 0; page < 25; page++) {
    const list = await get(`/users/@me/guilds?limit=200${after ? `&after=${after}` : ""}`);
    if (!Array.isArray(list)) return null;
    for (const guild of list) {
      if (!guild?.id) continue;
      const entry = { n: String(guild.name ?? guild.id) };
      const icon = guildIcon(guild.id, guild.icon);
      if (icon) entry.i = icon;
      out[guild.id] = entry;
    }
    if (list.length < 200) break;
    after = list[list.length - 1].id;
  }
  return out;
}

async function fetchGroups() {
  const list = await get("/users/@me/channels");
  if (!Array.isArray(list)) return null;
  const out = {};
  for (const channel of list) {
    if (channel?.type !== GROUP_DM || !channel.id) continue;
    const entry = { n: groupName(channel) };
    const icon = groupIcon(channel.id, channel.icon);
    if (icon) entry.i = icon;
    out[channel.id] = entry;
  }
  return out;
}

const size = (o) => Object.keys(o).length;

/// Reads `cats` ("friends", "guilds", "groups") from Discord into the snapshot. With `diff`, whoever
/// is in the saved lists and no longer in Discord's is reported, which is what happened while away.
async function sync(st, cats, diff) {
  if (!alive || state !== st) return;
  const uid = st.uid;
  st.syncing = { removed: { friends: new Set(), requests: new Set(), guilds: new Set(), groups: new Set() } };
  try {
    // The requests go out as the account in front. Anything else must not be read as this one.
    const me = await get("/users/@me");
    if (!me || String(me.id) !== uid) return;
    const fresh = {};
    if (cats.includes("friends")) fresh.rel = await fetchRelationships();
    if (cats.includes("guilds")) fresh.guilds = await fetchGuilds();
    if (cats.includes("groups")) fresh.groups = await fetchGroups();
    const front = phoenix.currentUserId();
    if (!alive || state !== st || (front && String(front) !== uid)) return;

    // An empty list where there were servers or groups is more likely a bad reply than a clean exit.
    if (fresh.guilds && !size(fresh.guilds) && size(st.data.guilds)) fresh.guilds = null;
    if (fresh.groups && !size(fresh.groups) && size(st.data.groups)) fresh.groups = null;

    if (diff && settings.offlineRemovals) report(st, fresh);

    const removed = st.syncing.removed;
    const replace = (cat, list) => {
      if (!list) return;
      for (const id of removed[cat]) delete list[id];
      st.data[cat] = list;
    };
    replace("guilds", fresh.guilds);
    replace("groups", fresh.groups);
    if (fresh.rel) {
      replace("friends", fresh.rel.friends);
      replace("requests", fresh.rel.requests);
    }
    markDirty(st);
    flush(st);
  } finally {
    if (state === st) st.syncing = null;
  }
}

/// What the saved lists hold that Discord's no longer do.
function report(st, fresh) {
  const { data } = st;
  if (settings.groups && fresh.groups) {
    for (const [id, group] of Object.entries(data.groups)) {
      if (!fresh.groups[id]) notify(`group:${id}`, TEXT.groupGone(group?.n || id), group?.i, "square", group);
    }
  }
  if (settings.servers && fresh.guilds) {
    for (const [id, guild] of Object.entries(data.guilds)) {
      if (!fresh.guilds[id]) notify(`guild:${id}`, TEXT.serverGone(guild?.n || id), guild?.i, "square", guild);
    }
  }
  if (settings.friends && fresh.rel) {
    for (const [id, friend] of Object.entries(data.friends)) {
      if (!fresh.rel.friends[id]) notify(`friend:${id}`, TEXT.friendGone(friend?.n || id), friend?.a, "circle", friend);
    }
  }
  if (settings.friendRequestCancels && fresh.rel) {
    for (const [id, request] of Object.entries(data.requests)) {
      if (fresh.rel.requests[id]) continue;
      // Accepted, blocked or answered by a request of your own is no revocation.
      const type = fresh.rel.types.get(id);
      if (type === FRIEND || type === 2 || type === 4) continue;
      notify(`request:${id}`, TEXT.requestRevoked(request?.n || id), request?.a, "circle", request);
    }
  }
}

const pending = new Set();
let scheduled = false;

/// Reads a list again soon, after something was added to it. Added ones come from Discord, so
/// an event of another signed-in account never lands in this account's snapshot.
function resync(cat) {
  pending.add(cat);
  if (scheduled) return;
  scheduled = true;
  phoenix
    .sleep(3000)
    .then(() => {
      scheduled = false;
      const cats = [...pending];
      pending.clear();
      const st = state;
      if (alive && st) enqueue(() => sync(st, cats, false));
    })
    .catch(() => {});
}

/// Reads everything and reports what went away, after `ms` so the app has started its own requests.
function startCheck(ms) {
  const st = state;
  if (!st) return;
  phoenix
    .sleep(ms)
    .then(() => {
      if (alive && state === st) enqueue(() => sync(st, ["friends", "guilds", "groups"], true));
    })
    .catch(() => {});
}

// ---------------------------------------------------------------------------
// Gateway events
// ---------------------------------------------------------------------------

function listen(name, handler) {
  const sig = phoenix.gateway[name];
  if (!sig) {
    phoenix.log.warn(`relationship-notifier: ${name} bu sürümde yok`);
    return;
  }
  phoenix.on(sig, (payload) => {
    try {
      handler(payload ?? {});
    } catch (e) {
      phoenix.log.warn(`relationship-notifier: ${name} işlenemedi`, e);
    }
  });
}

listen("relationshipRemove", (p) => {
  const st = state;
  if (!st) return;
  const rel = p.relationship ?? p;
  const raw = rel.id ?? rel.user_id ?? rel.user?.id;
  if (!raw) return;
  const id = String(raw);
  const type = Number(rel.type) || (st.data.friends[id] ? FRIEND : st.data.requests[id] ? INCOMING_REQUEST : 0);
  const mine = consume("friend", id);

  if (type === FRIEND) {
    const friend = drop(st, "friends", id);
    if (friend && !mine && settings.friends) {
      notify(`friend:${id}`, TEXT.friendRemoved(friend.n || id), friend.a, "circle", friend);
    }
  } else if (type === INCOMING_REQUEST) {
    const request = drop(st, "requests", id);
    if (request && !mine && settings.friendRequestCancels) {
      notify(`request:${id}`, TEXT.requestRemoved(request.n || id), request.a, "circle", request);
    }
  }
});

for (const name of ["relationshipAdd", "relationshipUpdate"]) {
  listen(name, () => resync("friends"));
}

listen("guildCreate", (p) => {
  if (p.unavailable) return;
  const id = String(p.id ?? "");
  if (id && state && !state.data.guilds[id]) resync("guilds");
});

listen("guildDelete", (p) => {
  const st = state;
  if (!st) return;
  const guild = p.guild ?? p;
  // An outage, not a removal: you are still a member.
  if (!guild.id || guild.unavailable) return;
  const id = String(guild.id);
  const mine = consume("guild", id);
  const saved = drop(st, "guilds", id);
  if (saved && !mine && settings.servers) {
    notify(`guild:${id}`, TEXT.serverRemoved(saved.n || id), saved.i, "square", saved);
  }
});

listen("channelCreate", (p) => {
  const channel = p.channel ?? p;
  if (channel.type !== GROUP_DM || !channel.id) return;
  if (!state?.data.groups[channel.id]) resync("groups");
});

listen("channelDelete", (p) => {
  const st = state;
  if (!st) return;
  const channel = p.channel ?? p;
  if (!channel.id) return;
  const id = String(channel.id);
  if (!(channel.type === GROUP_DM || (channel.type == null && st.data.groups[id]))) return;
  const mine = consume("group", id);
  const saved = drop(st, "groups", id);
  if (saved && !mine && settings.groups) {
    notify(`group:${id}`, TEXT.groupRemoved(saved.n || id), saved.i, "square", saved);
  }
});

phoenix.on(phoenix.gateway.ready, (ready) => {
  try {
    const uid = ready?.user?.id ? String(ready.user.id) : null;
    const front = phoenix.currentUserId() ?? uid;
    // Another signed-in account connecting in the background says nothing about the one in front.
    if (!uid || !front || String(front) !== uid) return;
    activate(uid);
    startCheck(3000);
  } catch (e) {
    phoenix.log.warn("relationship-notifier: ready işlenemedi", e);
  }
});

phoenix.onAccountSwitch((uid) => {
  try {
    if (!activate(uid ? String(uid) : null)) return;
    startCheck(2000);
  } catch (e) {
    phoenix.log.warn("relationship-notifier: hesap değişimi işlenemedi", e);
  }
});

// ---------------------------------------------------------------------------
// The history, from a button in the inbox's header
// ---------------------------------------------------------------------------

const fmtTime = (ms) => {
  const d = new Date(ms);
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
};

function showHistory() {
  // The account in front's, and those from before accounts were recorded.
  const uid = state?.uid ?? phoenix.currentUserId();
  const mine = history.filter((item) => !item.u || !uid || item.u === String(uid)).reverse();
  const text = (kinds) =>
    mine
      .filter((item) => kinds.includes(item.k))
      .map((item) => `[${fmtTime(item.t)}] ${item.m}`)
      .join("\n") || L("Henüz kayıt yok.", "Nothing recorded yet.");
  const count = (kinds) => mine.filter((item) => kinds.includes(item.k)).length;
  const tabs = [
    [L("Tümü", "All"), ["friend", "request", "guild", "group"]],
    [L("Arkadaşlar", "Friends"), ["friend"]],
    [L("İstekler", "Requests"), ["request"]],
    [L("Sunucular", "Servers"), ["guild"]],
    [L("Gruplar", "Groups"), ["group"]],
  ].map(([label, kinds]) => ({ label: `${label} (${count(kinds)})`, text: text(kinds) }));
  phoenix.ui.showTabs({ title: L("İlişki Geçmişi", "Relationship History"), tabs, selected: 0 });
}

async function clearHistory() {
  const picked = await phoenix.ui.choose({
    title: L("İlişki Geçmişini Temizle", "Clear Relationship History"),
    message: L(
      `Kayıttaki ${history.length} bildirimin hepsi silinsin mi?`,
      `Delete all ${history.length} recorded notifications?`,
    ),
    options: [{ label: L("Temizle", "Clear"), danger: true }, L("Vazgeç", "Cancel")],
  });
  if (picked !== 0) return;
  history.length = 0;
  try {
    phoenix.storage.set(HISTORY_KEY, history);
  } catch (e) {
    phoenix.log.warn("relationship-notifier: geçmiş yazılamadı", e);
  }
}

// ---------------------------------------------------------------------------
// The history as a standalone web page
// ---------------------------------------------------------------------------

/// The page: one file with no outside script or style. The data goes in as JSON inside a
/// non-executed script block (`<` escaped) and is drawn with textContent only, so nothing
/// stored can become markup. `%%DATA%%` is replaced by `webPage`.
const WEB_PAGE = String.raw`<!doctype html>
<html lang="tr"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src https://cdn.discordapp.com https://media.discordapp.net data:">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="dark">
<title>FourCord</title>
<style>
:root{--bg0:#111214;--bg1:#1e1f22;--bg2:#2b2d31;--bg3:#313338;--bg4:#3a3c42;--line:rgba(255,255,255,.07);--tx:#dbdee1;--mu:#949ba4;--hd:#f2f3f5;--bl:#5865f2;--rd:#f23f43;--yl:#f0b232;--gr:#23a55a;--hh:66px;color-scheme:dark}
*{box-sizing:border-box}
body{margin:0;background:var(--bg1);color:var(--tx);font:15px/1.5 "gg sans","Noto Sans","Segoe UI",system-ui,-apple-system,Roboto,"Helvetica Neue",Arial,sans-serif;-webkit-font-smoothing:antialiased}
button{font:inherit;color:inherit}
.wrap{max-width:1320px;margin:0 auto;padding:0 24px}
.hero{background:radial-gradient(900px 260px at 0% 0%,rgba(88,101,242,.28),transparent 70%),var(--bg0);border-bottom:1px solid var(--line)}
.hero .wrap{display:flex;align-items:center;gap:18px;padding-top:28px;padding-bottom:24px}
.logo{width:56px;height:56px;border-radius:16px;flex:none;display:grid;place-items:center;color:#fff;background:linear-gradient(135deg,#5865f2,#8891f7);box-shadow:0 10px 28px rgba(88,101,242,.4)}
.kicker{font-size:12px;font-weight:800;letter-spacing:.1em;text-transform:uppercase;color:#a3abf8}
h1{margin:2px 0 4px;font-size:28px;line-height:1.15;font-weight:800;color:#fff}
.sub{display:flex;flex-wrap:wrap;gap:4px 16px;color:var(--mu);font-size:14px}
.sub span{display:inline-flex;align-items:center;gap:6px}
.toolbar{position:sticky;top:0;z-index:20;background:rgba(30,31,34,.9);-webkit-backdrop-filter:blur(12px);backdrop-filter:blur(12px);border-bottom:1px solid var(--line);box-shadow:0 4px 16px rgba(0,0,0,.2)}
.toolbar .wrap{display:flex;flex-wrap:wrap;align-items:center;gap:10px 12px;padding-top:12px;padding-bottom:12px}
.search{flex:1 1 300px;display:flex;align-items:center;gap:10px;height:42px;padding:0 14px;border-radius:10px;background:var(--bg0);border:1px solid var(--line);color:var(--mu);transition:border-color .15s,box-shadow .15s}
.search:focus-within{border-color:var(--bl);box-shadow:0 0 0 3px rgba(88,101,242,.25)}
.search input{flex:1;min-width:0;height:100%;background:none;border:0;outline:0;color:var(--tx);font:inherit}
.search input::placeholder{color:#6d6f78}
kbd{font:600 12px/1 inherit;color:var(--mu);border:1px solid var(--line);border-bottom-width:2px;border-radius:5px;padding:3px 6px}
.chips{display:flex;flex-wrap:wrap;gap:8px}
.chip{display:inline-flex;align-items:center;gap:8px;height:38px;padding:0 10px 0 12px;border-radius:999px;border:1px solid var(--line);background:var(--bg2);color:var(--mu);font-size:14px;font-weight:600;cursor:pointer;transition:background .15s,color .15s,border-color .15s}
.chip:hover{background:var(--bg4);color:var(--tx)}
.chip .dot{width:9px;height:9px;border-radius:50%;background:var(--c);opacity:.45;transition:opacity .15s}
.chip .n{font-size:12px;font-weight:700;padding:1px 8px;border-radius:999px;background:rgba(255,255,255,.08);color:var(--tx)}
.chip.on{background:var(--ct);border-color:var(--c);color:#fff}
.chip.on .dot{opacity:1}
.sortw{display:flex;align-items:center;gap:8px;color:var(--mu);font-size:14px}
select{height:42px;padding:0 12px;border-radius:10px;background:var(--bg0);border:1px solid var(--line);color:var(--tx);font:inherit;cursor:pointer}
select:focus{outline:0;border-color:var(--bl);box-shadow:0 0 0 3px rgba(88,101,242,.25)}
.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(170px,100%),1fr));gap:14px;margin:24px 0}
.stat{display:flex;align-items:center;gap:14px;padding:16px 18px;border-radius:12px;background:var(--bg2);border:1px solid var(--line);box-shadow:0 1px 2px rgba(0,0,0,.25);text-align:left;transition:transform .15s,border-color .15s,box-shadow .15s}
.stat.click{cursor:pointer}
.stat.click:hover{transform:translateY(-2px);border-color:var(--c);box-shadow:0 8px 22px rgba(0,0,0,.3)}
.stat.solo{border-color:var(--c);box-shadow:inset 0 0 0 1px var(--c)}
.si{width:46px;height:46px;flex:none;border-radius:12px;display:grid;place-items:center;background:var(--ct);color:var(--c)}
.sb{min-width:0}
.sv{font-size:26px;line-height:1.15;font-weight:800;color:#fff}
.sv.sm{font-size:18px;padding:4px 0}
.sl{font-size:13px;font-weight:600;color:var(--mu)}
main{display:grid;grid-template-columns:300px minmax(0,1fr);gap:22px;align-items:start;padding-bottom:40px}
aside{position:sticky;top:calc(var(--hh) + 16px)}
.panel{background:var(--bg2);border:1px solid var(--line);border-radius:12px;overflow:hidden}
.ph,.sechead{display:flex;align-items:center;justify-content:space-between;gap:10px}
.ph{padding:14px 16px 8px}
.sechead{margin:0 2px 4px}
h2{margin:0;font-size:12px;font-weight:800;letter-spacing:.07em;text-transform:uppercase;color:var(--mu)}
.cnt{font-size:12px;font-weight:700;color:var(--mu)}
.ulist{max-height:calc(100vh - var(--hh) - 96px);overflow:auto;padding:0 8px 8px}
.ulist::-webkit-scrollbar{width:8px}
.ulist::-webkit-scrollbar-thumb{background:#1a1b1e;border-radius:8px}
.user{position:relative;display:flex;align-items:center;gap:12px;width:100%;padding:8px 10px;margin:1px 0;border:0;border-radius:8px;background:none;text-align:left;cursor:pointer;transition:background .12s}
.user:hover{background:var(--bg4)}
.user.sel{background:rgba(88,101,242,.2)}
.user.sel::before{content:"";position:absolute;left:-8px;top:10px;bottom:10px;width:4px;border-radius:0 4px 4px 0;background:var(--bl)}
.ui{flex:1;min-width:0}
.un{font-weight:600;color:var(--hd);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.uh{font-size:13px;color:var(--mu);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.ub{display:flex;gap:4px;flex:none}
.b{display:inline-flex;align-items:center;justify-content:center;min-width:22px;height:20px;padding:0 7px;border-radius:999px;font-size:12px;font-weight:700;background:var(--ct,rgba(255,255,255,.08));color:var(--c,var(--tx))}
.sep{height:1px;background:var(--line);margin:6px 10px}
.av{width:40px;height:40px;flex:none;border-radius:50%;overflow:hidden;display:grid;place-items:center;font-size:16px;font-weight:700;color:#fff;user-select:none}
.av img{width:100%;height:100%;object-fit:cover;display:block}
.av.all{background:var(--bl)}
.day{display:flex;align-items:center;gap:12px;margin:24px 2px 12px;font-size:15px;font-weight:700;color:var(--hd)}
.day.first{margin-top:10px}
.day .wd{font-size:13px;font-weight:500;color:var(--mu)}
.day i{flex:1;height:1px;background:var(--line)}
.day em{font-style:normal;font-size:12px;font-weight:700;color:var(--mu);background:var(--bg2);border:1px solid var(--line);padding:2px 10px;border-radius:999px}
.ev{display:flex;gap:14px;margin-bottom:10px;padding:14px 18px 16px 16px;border-radius:12px;background:var(--bg2);border:1px solid var(--line);border-left:4px solid var(--c);transition:background .15s,box-shadow .15s}
.ev:hover{background:#2f3136;box-shadow:0 8px 24px rgba(0,0,0,.28)}
.eb{flex:1;min-width:0}
.eh{display:flex;flex-wrap:wrap;align-items:center;gap:4px 8px}
.en{font-size:15px;font-weight:700;color:var(--hd);overflow-wrap:anywhere}
.es{font-size:13px;color:var(--mu)}
.pill{display:inline-flex;align-items:center;gap:5px;padding:2px 10px 2px 8px;border-radius:999px;background:var(--ct);color:var(--c);font-size:12px;font-weight:700}
.when{margin-left:auto;font-size:13px;color:var(--mu);white-space:nowrap;cursor:default}
.where{margin-top:2px;font-size:13px;color:var(--mu);overflow-wrap:anywhere}
.msg{margin-top:10px;padding:10px 14px;border-radius:8px;background:var(--bg3);white-space:pre-wrap;overflow-wrap:anywhere}
.diff{display:grid;grid-template-columns:minmax(0,1fr) auto minmax(0,1fr);gap:10px;margin-top:10px}
.olds{display:flex;flex-direction:column;gap:8px}
.ver{padding:8px 12px 10px;border-radius:8px;border:1px solid var(--line)}
.ver.old{background:var(--bg1)}
.ver.new{background:rgba(35,165,90,.08);border-color:rgba(35,165,90,.3)}
.vl{display:flex;flex-wrap:wrap;gap:4px 8px;margin-bottom:4px;font-size:11px;font-weight:800;letter-spacing:.05em;text-transform:uppercase;color:var(--mu)}
.vl time{font-weight:600;letter-spacing:0;text-transform:none}
.ver.new .vl{color:#5fd08e}
.vt{white-space:pre-wrap;overflow-wrap:anywhere}
.ver.old .vt{color:var(--mu);text-decoration:line-through;text-decoration-color:rgba(242,63,67,.65)}
.vt.na{font-style:italic;text-decoration:none!important}
.darr{display:grid;place-items:center;color:var(--yl)}
.files{display:flex;flex-wrap:wrap;align-items:flex-end;gap:8px;margin-top:10px}
.thumb{display:block;border-radius:8px;overflow:hidden;border:1px solid var(--line);background:var(--bg1)}
.thumb img{display:block;max-width:280px;max-height:200px;transition:transform .2s}
.thumb:hover img{transform:scale(1.03)}
.file{display:inline-flex;align-items:center;gap:6px;max-width:100%;padding:6px 10px;border-radius:8px;background:var(--bg1);border:1px solid var(--line);font-size:13px;color:#00a8fc;text-decoration:none;overflow-wrap:anywhere;transition:border-color .15s}
a.file:hover{border-color:#00a8fc}
span.file{color:var(--mu)}
.empty{padding:56px 20px;text-align:center;color:var(--mu);background:var(--bg2);border:1px dashed rgba(255,255,255,.12);border-radius:12px}
.empty .ei{width:68px;height:68px;margin:0 auto 14px;border-radius:50%;display:grid;place-items:center;background:var(--bg3)}
.empty b{display:block;margin-bottom:4px;font-size:17px;color:var(--hd)}
.btn{margin-top:16px;padding:9px 18px;border:0;border-radius:8px;background:var(--bl);color:#fff;font-weight:600;cursor:pointer;transition:background .15s}
.btn:hover{background:#4752c4}
.more{margin-top:6px;padding:16px;text-align:center;font-size:14px;color:var(--mu);background:var(--bg2);border:1px solid var(--line);border-radius:12px}
footer{padding:0 0 32px;text-align:center;font-size:12px;color:#6d6f78}
:focus-visible{outline:2px solid var(--bl);outline-offset:2px}
@media(max-width:900px){main{grid-template-columns:1fr}aside{position:static}.ulist{max-height:300px}}
@media(max-width:640px){.wrap{padding:0 14px}h1{font-size:22px}.logo{width:46px;height:46px}.diff{grid-template-columns:minmax(0,1fr)}.darr svg{transform:rotate(90deg)}.when{margin-left:0;width:100%}.ev{gap:10px;padding:12px}.ev>.av{width:34px;height:34px;font-size:14px}.thumb img{max-width:100%}kbd{display:none}}
</style></head><body>
<div class="hero"><div class="wrap"><div class="logo" id="logo"></div><div><div class="kicker">FourCord</div><h1 id="title"></h1><div class="sub" id="meta"></div></div></div></div>
<div class="toolbar" id="tb"><div class="wrap">
<label class="search"><svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><path fill="currentColor" d="M15.5 14h-.79l-.28-.27A6.47 6.47 0 0 0 16 9.5 6.5 6.5 0 1 0 9.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0C7.01 14 5 11.99 5 9.5S7.01 5 9.5 5 14 7.01 14 9.5 11.99 14 9.5 14z"/></svg><input id="q" type="search" placeholder="İsim, kullanıcı adı, mesaj veya kanal ara" autocomplete="off" spellcheck="false" aria-label="Ara"><kbd>/</kbd></label>
<div class="chips" id="chips"></div>
<label class="sortw">Sırala<select id="ord"><option value="new">Yeniden eskiye</option><option value="old">Eskiden yeniye</option></select></label>
</div></div>
<div class="wrap"><div class="stats" id="stats"></div>
<main><aside><div class="panel"><div class="ph"><h2 id="uh"></h2><span class="cnt" id="ucount"></span></div><div class="ulist" id="users"></div></div></aside>
<section><div class="sechead"><h2 id="eh"></h2><span class="cnt" id="shown"></span></div><div id="events"></div></section></main>
<footer>Bu sayfa FourCord tarafından bilgisayarınızda oluşturuldu; kayıtlar yalnızca bu dosyada bulunur.</footer></div>
<script id="d" type="application/json">%%DATA%%</script>
<script>
(function(){
var D=JSON.parse(document.getElementById("d").textContent)||{};
var EV=Array.isArray(D.events)?D.events:[],TY=Array.isArray(D.types)?D.types:[];
var NS="http://www.w3.org/2000/svg",MAX=600,own=Object.prototype.hasOwnProperty;
var IC={
chat:"M6 4h12a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H9l-5 4V6a2 2 0 0 1 2-2zm2 5v2h8V9H8zm0-3v2h8V6H8z",
del:"M9 3h6l1 2h4v2H4V5h4l1-2zM6 9h12l-.9 11.1A2 2 0 0 1 15.1 22H8.9a2 2 0 0 1-2-1.9L6 9z",
edit:"M3 17.25V21h3.75L17.81 9.94l-3.75-3.75L3 17.25zM20.71 7.04a1 1 0 0 0 0-1.41l-2.34-2.34a1 1 0 0 0-1.41 0l-1.83 1.83 3.75 3.75 1.83-1.83z",
friend:"M14 8c0-2.21-1.79-4-4-4S6 5.79 6 8s1.79 4 4 4 4-1.79 4-4zm3 2v2h6v-2h-6zM2 18v2h16v-2c0-2.66-5.33-4-8-4s-8 1.34-8 4z",
request:"M15 12c2.21 0 4-1.79 4-4s-1.79-4-4-4-4 1.79-4 4 1.79 4 4 4zm-9-2V7H4v3H1v2h3v3h2v-3h3v-2H6zm9 4c-2.67 0-8 1.34-8 4v2h16v-2c0-2.66-5.33-4-8-4z",
guild:"M12 2 3 7v2h18V7l-9-5zM5 11v7h3v-7H5zm5.5 0v7h3v-7h-3zM16 11v7h3v-7h-3zM3 20v2h18v-2H3z",
group:"M16 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm-8 0a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5C15 14.17 10.33 13 8 13zm8 0c-.29 0-.62.02-.97.05 1.16.84 1.97 1.97 1.97 3.45V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z",
users:"M16 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm-8 0a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5C15 14.17 10.33 13 8 13zm8 0c-.29 0-.62.02-.97.05 1.16.84 1.97 1.97 1.97 3.45V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z",
hash:"M10.2 3 9.5 8H5.5l-.3 2h4l-.6 4h-4l-.3 2h4l-.7 5h2l.7-5h4l-.7 5h2l.7-5h4l.3-2h-4l.6-4h4l.3-2h-4l.7-5h-2l-.7 5h-4l.7-5h-2zm1.3 7h4l-.6 4h-4l.6-4z",
clock:"M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 18a8 8 0 1 1 0-16 8 8 0 0 1 0 16zm.5-13H11v6l5.25 3.15.75-1.23-4.5-2.67V7z",
file:"M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8l-6-6zm-1 7V3.5L18.5 9H13z",
arrow:"M12 4l-1.41 1.41L16.17 11H4v2h12.17l-5.58 5.59L12 20l8-8z",
inbox:"M19 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2zm0 12h-4a3 3 0 0 1-6 0H5V5h14v10z",
search:"M15.5 14h-.79l-.28-.27A6.47 6.47 0 0 0 16 9.5 6.5 6.5 0 1 0 9.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0C7.01 14 5 11.99 5 9.5S7.01 5 9.5 5 14 7.01 14 9.5 11.99 14 9.5 14z",
dot:"M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8z"
};
function $(i){return document.getElementById(i)}
function el(t,c,x){var e=document.createElement(t);if(c)e.className=c;if(x!=null)e.textContent=String(x);return e}
function ic(n,s){var v=document.createElementNS(NS,"svg"),p=document.createElementNS(NS,"path");v.setAttribute("viewBox","0 0 24 24");v.setAttribute("width",String(s||16));v.setAttribute("height",String(s||16));v.setAttribute("aria-hidden","true");p.setAttribute("fill","currentColor");p.setAttribute("d",own.call(IC,n)?IC[n]:IC.dot);v.appendChild(p);return v}
function safe(u){return typeof u==="string"&&/^https:\/\//i.test(u)}
function col(c){return /^#[0-9a-f]{6}$/i.test(c)?c:"#5865f2"}
function tint(n,c){n.style.setProperty("--c",col(c));n.style.setProperty("--ct",col(c)+"29");return n}
function hue(s){var h=0;s=String(s);for(var i=0;i<s.length;i++)h=(h*31+s.charCodeAt(i))%360;return "hsl("+h+",48%,44%)"}
function num(n){return Number(n).toLocaleString("tr-TR")}
function ok(t){return typeof t==="number"&&isFinite(t)&&t>0&&!isNaN(new Date(t).getTime())}
function full(t){return ok(t)?new Date(t).toLocaleString("tr-TR",{weekday:"long",day:"numeric",month:"long",year:"numeric",hour:"2-digit",minute:"2-digit",second:"2-digit"}):"Zaman bilinmiyor"}
function short(t){return ok(t)?new Date(t).toLocaleString("tr-TR",{day:"numeric",month:"short",hour:"2-digit",minute:"2-digit"}):""}
function hm(t){return new Date(t).toLocaleTimeString("tr-TR",{hour:"2-digit",minute:"2-digit"})}
function rel(t){
  if(!ok(t))return "zaman bilinmiyor";
  var s=Math.round((Date.now()-t)/1e3);
  if(s<45)return "az önce";
  if(s<3600)return Math.max(1,Math.round(s/60))+" dk önce";
  if(s<86400)return Math.round(s/3600)+" sa önce";
  if(s<604800)return Math.round(s/86400)+" gün önce";
  if(s<2592000)return Math.round(s/604800)+" hafta önce";
  return new Date(t).toLocaleDateString("tr-TR",{day:"numeric",month:"short",year:"numeric"});
}
function sod(t){var d=new Date(t);d.setHours(0,0,0,0);return d.getTime()}
function dk(t){return ok(t)?sod(t):0}
function initial(n){var c=Array.from(String(n).replace(/^[^\p{L}\p{N}]+/u,""))[0];return c?c.toLocaleUpperCase("tr-TR"):"?"}
var T=Object.create(null),users=Object.create(null),count=Object.create(null),S={q:"",on:Object.create(null),user:null,old:false};
TY.forEach(function(t){T[t.k]=t;S.on[t.k]=true;count[t.k]=0});
function key(e){return String(e.id||e.u||"Bilinmeyen")}
function typeOf(e){return T[e.k]||{k:e.k,label:String(e.k),color:"#5865f2"}}
var places=Object.create(null),nPlaces=0,lastT=0;
EV.forEach(function(e){
  var n=key(e),u=users[n]||(users[n]={key:n,name:String(e.u||"Bilinmeyen"),a:null,s:"",n:Object.create(null),t:0,last:0});
  if(safe(e.a)&&!u.a)u.a=e.a;
  if(e.s&&!u.s)u.s=String(e.s);
  u.n[e.k]=(u.n[e.k]||0)+1;u.t++;
  if(ok(e.t)){if(e.t>u.last)u.last=e.t;if(e.t>lastT)lastT=e.t}
  if(e.k in count)count[e.k]++;
  if(e.w&&!places[e.w]){places[e.w]=1;nPlaces++}
});
var UL=Object.keys(users).map(function(k){return users[k]}).sort(function(a,b){return b.t-a.t||b.last-a.last});
/// The avatar, or the coloured initial when there is none or the CDN refuses it.
function av(u){
  var d=el("div","av");d.style.background=hue(u.key);
  function fb(){d.textContent=initial(u.name)}
  if(safe(u.a)){var i=document.createElement("img");i.alt="";i.loading="lazy";i.referrerPolicy="no-referrer";i.onerror=fb;i.src=u.a;d.appendChild(i)}
  else fb();
  return d;
}
function match(e){
  if(!S.on[e.k])return false;
  if(S.user!==null&&key(e)!==S.user)return false;
  if(!S.q)return true;
  var h=[e.u,e.s,e.w,e.c].concat((e.p||[]).map(function(p){return p&&p.c}),(e.f||[]).map(function(f){return f&&(f.n||f)})).join("\n").toLowerCase();
  return h.indexOf(S.q)>=0;
}
function solo(k){return S.on[k]&&TY.every(function(t){return t.k===k||!S.on[t.k]})}
function setSolo(k){var all=solo(k);TY.forEach(function(t){S.on[t.k]=all||t.k===k});draw()}
function reset(){S.q="";$("q").value="";S.user=null;TY.forEach(function(t){S.on[t.k]=true});draw()}
function stat(icon,color,value,label,k,small){
  var s=tint(el(k?"button":"div","stat"+(k?" click":"")+(k&&TY.length>1&&solo(k)?" solo":"")),color);
  if(k){s.type="button";s.title="Yalnızca bunu göster";s.onclick=function(){setSolo(k)}}
  var i=el("div","si");i.appendChild(ic(icon,24));s.appendChild(i);
  var b=el("div","sb");b.appendChild(el("div","sv"+(small?" sm":""),value));b.appendChild(el("div","sl",label));s.appendChild(b);
  return s;
}
function drawStats(){
  var box=$("stats");box.textContent="";
  TY.forEach(function(t){box.appendChild(stat(t.k,t.color,num(count[t.k]),t.stat||t.label,t.k))});
  box.appendChild(stat("users","#5865f2",num(UL.length),D.usersLabel||"Kişiler"));
  if(D.channelsLabel)box.appendChild(stat("hash","#00a8fc",num(nPlaces),D.channelsLabel));
  box.appendChild(stat("clock","#949ba4",lastT?rel(lastT):"-","Son olay",null,true));
}
function drawChips(){
  var box=$("chips");box.textContent="";
  TY.forEach(function(t){
    var b=tint(el("button","chip"+(S.on[t.k]?" on":"")),t.color);b.type="button";b.setAttribute("aria-pressed",S.on[t.k]?"true":"false");
    b.appendChild(el("span","dot"));b.appendChild(el("span",null,t.label));b.appendChild(el("span","n",num(count[t.k])));
    b.onclick=function(){S.on[t.k]=!S.on[t.k];draw()};box.appendChild(b);
  });
}
function drawUsers(){
  var box=$("users");box.textContent="";
  var all=el("button","user"+(S.user===null?" sel":""));all.type="button";
  var aa=el("div","av all");aa.appendChild(ic("users",20));all.appendChild(aa);
  var ai=el("div","ui");ai.appendChild(el("div","un","Tümü"));ai.appendChild(el("div","uh",num(EV.length)+" olay · "+num(UL.length)+" kayıt"));all.appendChild(ai);
  all.appendChild(el("span","b",num(EV.length)));
  all.onclick=function(){S.user=null;draw()};box.appendChild(all);
  if(UL.length)box.appendChild(el("div","sep"));
  UL.forEach(function(u){
    var r=el("button","user"+(S.user===u.key?" sel":""));r.type="button";r.title=u.name;
    r.appendChild(av(u));
    var b=el("div","ui");b.appendChild(el("div","un",u.name));b.appendChild(el("div","uh",u.s||(u.last?rel(u.last):"")));r.appendChild(b);
    var bs=el("div","ub");
    TY.forEach(function(t){if(u.n[t.k]){var x=tint(el("span","b",num(u.n[t.k])),t.color);x.title=t.label;bs.appendChild(x)}});
    r.appendChild(bs);
    r.onclick=function(){S.user=S.user===u.key?null:u.key;draw()};
    box.appendChild(r);
  });
  $("ucount").textContent=num(UL.length);
}
function dayHead(t,n,first){
  var h=el("div","day"+(first?" first":""));
  if(!ok(t))h.appendChild(el("span",null,"Tarihsiz"));
  else{
    var d=sod(t),today=sod(Date.now()),yest=sod(today-1);
    h.appendChild(el("span",null,d===today?"Bugün":d===yest?"Dün":new Date(t).toLocaleDateString("tr-TR",{day:"numeric",month:"long",year:"numeric"})));
    h.appendChild(el("span","wd",new Date(t).toLocaleDateString("tr-TR",{weekday:"long"})));
  }
  h.appendChild(el("i"));h.appendChild(el("em",null,num(n)+" olay"));
  return h;
}
function chip(nm,href){
  var a=el(href?"a":"span","file");a.appendChild(ic("file",14));a.appendChild(document.createTextNode(nm));
  if(href){a.href=href;a.target="_blank";a.rel="noopener noreferrer"}
  return a;
}
function files(list){
  var fs=el("div","files");
  list.forEach(function(f){
    var o=typeof f==="string"?{u:f}:f&&typeof f==="object"?f:{},u=safe(o.u)?o.u:null,pu=safe(o.p)?o.p:null;
    var nm=String(o.n||String(o.u||"").split("?")[0].split("/").pop()||"dosya");
    if((u||pu)&&(/^image\//.test(String(o.c||""))||/\.(png|jpe?g|gif|webp|avif)$/i.test(nm))){
      var a=el("a","thumb");a.href=u||pu;a.target="_blank";a.rel="noopener noreferrer";a.title=nm;
      var im=document.createElement("img");im.alt=nm;im.loading="lazy";im.referrerPolicy="no-referrer";
      im.onerror=function(){if(a.parentNode)a.parentNode.replaceChild(chip(nm,u||pu),a)};
      im.src=pu||u;a.appendChild(im);fs.appendChild(a);
    }else fs.appendChild(chip(nm,u||pu));
  });
  return fs;
}
function ver(cls,label,t,text){
  var v=el("div","ver "+cls),l=el("div","vl");l.appendChild(el("span",null,label));
  if(ok(t)){var tm=el("time",null,short(t));tm.title=full(t);l.appendChild(tm)}
  v.appendChild(l);
  var s=text==null?"":String(text);v.appendChild(el("div","vt"+(s?"":" na"),s||"(boş)"));
  return v;
}
function card(e){
  var t=typeOf(e),c=tint(el("article","ev"),t.color);
  c.appendChild(av(users[key(e)]));
  var b=el("div","eb"),h=el("div","eh");
  h.appendChild(el("span","en",e.u||"Bilinmeyen"));
  if(e.s)h.appendChild(el("span","es",e.s));
  var p=tint(el("span","pill"),t.color);p.appendChild(ic(t.k,13));p.appendChild(document.createTextNode(t.label));h.appendChild(p);
  var w=el("time","when",ok(e.t)?rel(e.t)+" · "+hm(e.t):rel(e.t));w.title=full(e.t);if(ok(e.t))w.dateTime=new Date(e.t).toISOString();h.appendChild(w);
  b.appendChild(h);
  if(e.w)b.appendChild(el("div","where",e.w));
  if(Array.isArray(e.p)&&e.p.length){
    var d=el("div","diff"),o=el("div","olds");
    e.p.forEach(function(v,i){v=v||{};o.appendChild(ver("old",e.p.length>1?"Sürüm "+(i+1):"Önceki",v.t,v.c))});
    var ar=el("div","darr");ar.appendChild(ic("arrow",22));
    d.appendChild(o);d.appendChild(ar);d.appendChild(ver("new","Son hali",null,e.c));
    b.appendChild(d);
  }else if(e.c!=null&&e.c!=="")b.appendChild(el("div","msg",e.c));
  if(Array.isArray(e.f)&&e.f.length)b.appendChild(files(e.f));
  c.appendChild(b);
  return c;
}
function empty(icon,title,text,btn){
  var x=el("div","empty"),i=el("div","ei");i.appendChild(ic(icon,30));x.appendChild(i);
  x.appendChild(el("b",null,title));x.appendChild(el("div",null,text));
  if(btn){var k=el("button","btn","Filtreleri temizle");k.type="button";k.onclick=reset;x.appendChild(k)}
  return x;
}
function drawEvents(){
  var box=$("events");box.textContent="";
  var l=EV.filter(match).sort(function(a,b){return S.old?(a.t||0)-(b.t||0):(b.t||0)-(a.t||0)});
  $("shown").textContent=l.length===EV.length?num(l.length)+" olay":num(l.length)+" / "+num(EV.length)+" olay";
  if(!EV.length){box.appendChild(empty("inbox","Henüz kayıt yok","Yeni bir olay olduğunda burada görünecek."));return}
  if(!l.length){box.appendChild(empty("search","Sonuç bulunamadı","Arama veya filtrelerle eşleşen olay yok.",true));return}
  var shown=l.slice(0,MAX),per=Object.create(null),last=null;
  shown.forEach(function(e){var k=dk(e.t);per[k]=(per[k]||0)+1});
  shown.forEach(function(e){var k=dk(e.t);if(k!==last){box.appendChild(dayHead(e.t,per[k],last===null));last=k}box.appendChild(card(e))});
  if(l.length>MAX)box.appendChild(el("div","more",num(l.length-MAX)+" daha fazla olay gösterilmiyor. Aramayı veya filtreleri daraltın."));
}
function draw(){drawStats();drawChips();drawUsers();drawEvents()}
function meta(icon,text){var s=el("span");s.appendChild(ic(icon,14));s.appendChild(document.createTextNode(text));return s}
var title=String(D.title||"Kayıt");
document.title=title+" · FourCord";
$("logo").appendChild(ic(D.logo||"chat",30));
$("title").textContent=title;
$("uh").textContent=D.usersLabel||"Kişiler";$("eh").textContent=D.eventsLabel||"Olaylar";
$("meta").appendChild(meta("clock","Oluşturuldu: "+full(D.generated)));
if(D.account)$("meta").appendChild(meta("users",String(D.account)));
$("meta").appendChild(meta("inbox",num(EV.length)+" olay"));
$("q").oninput=function(){S.q=this.value.trim().toLowerCase();drawEvents()};
$("ord").onchange=function(){S.old=this.value==="old";drawEvents()};
document.addEventListener("keydown",function(ev){
  var q=$("q");
  if(ev.key==="/"&&document.activeElement!==q){ev.preventDefault();q.focus()}
  else if(ev.key==="Escape"&&document.activeElement===q&&q.value){q.value="";S.q="";drawEvents()}
});
function hh(){document.documentElement.style.setProperty("--hh",$("tb").offsetHeight+"px")}
window.addEventListener("resize",hh);hh();
draw();
})();
</script></body></html>`;

/// `data` as the page. `<` is escaped so no stored text can close the script block.
function webPage(data) {
  const json = JSON.stringify(data).replace(/</g, "\\u003c").replace(/[\u2028\u2029]/g, (c) => `\\u${c.charCodeAt(0).toString(16)}`);
  return WEB_PAGE.replace("%%DATA%%", () => json);
}

/// Writes the page and opens it in the browser; only the Windows desktop build can.
function openWeb(data) {
  try {
    if (!phoenix.ui.openHtml) {
      phoenix.ui.toast("Web'de açma yalnızca Windows masaüstü sürümünde kullanılabilir.");
      return;
    }
    phoenix.ui.openHtml(PAGE_NAME, webPage(data));
  } catch (e) {
    phoenix.ui.toast(`Web'de açılamadı: ${e?.message ?? e}`);
    phoenix.log.warn(`${PAGE_NAME}: web sayfası açılamadı`, e);
  }
}

const PAGE_NAME = "relationship-notifier";

/// The recorded notifications of the account in front as page data.
function openWebHistory() {
  const uid = state?.uid ?? phoenix.currentUserId();
  const kinds = [
    { k: "friend", label: "Arkadaş", stat: "Silinen arkadaş", color: "#f23f43" },
    { k: "request", label: "İstek", stat: "İstek", color: "#f0b232" },
    { k: "guild", label: "Sunucu", stat: "Sunucu", color: "#5865f2" },
    { k: "group", label: "Grup", stat: "Grup", color: "#23a55a" },
  ];
  const folder = { friend: "avatars", request: "avatars", guild: "icons", group: "channel-icons" };
  const events = history
    .filter((item) => !item.u || !uid || item.u === String(uid))
    .map((item) => {
      // Listed by person (or server/group); entries from before ids were kept share one "unknown" row.
      const name = item.gn || item.un || item.n;
      return {
        k: item.k,
        t: item.t,
        c: item.m,
        id: item.i ? `${item.k === "request" ? "friend" : item.k}:${item.i}` : undefined,
        u: name || "Bilinmeyen",
        s: item.un && item.gn ? `@${item.un}` : undefined,
        a: item.i && item.h ? `https://cdn.discordapp.com/${folder[item.k]}/${item.i}/${item.h}.png?size=64` : undefined,
        w: item.u ? `Hesap ${item.u}` : undefined,
      };
    });
  openWeb({
    title: "İlişki Bildirici",
    logo: "friend",
    generated: Date.now(),
    account: uid ? `Hesap ${uid}` : undefined,
    usersLabel: "Hesaplar",
    eventsLabel: "Olaylar",
    types: kinds,
    events,
  });
}

if (phoenix.ui.addInboxButton && phoenix.ui.showTabs) {
  phoenix.ui.addInboxButton({
    label: L("İlişki Geçmişi", "Relationship History"),
    // A person with a minus, for who left.
    icon:
      '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24"><path fill="currentColor" d="M14 8c0-2.21-1.79-4-4-4S6 5.79 6 8s1.79 4 4 4 4-1.79 4-4zm3 2v2h6v-2h-6zM2 18v2h16v-2c0-2.66-5.33-4-8-4s-8 1.34-8 4z"/></svg>',
    onPress() {
      try {
        showHistory();
      } catch (e) {
        phoenix.log.warn("relationship-notifier: geçmiş gösterilemedi", e);
      }
    },
    async onContextMenu() {
      const picked = await phoenix.ui.popupMenu?.({
        items: [
          { label: L("Geçmişi Göster", "Show History") },
          { label: L("Web'de aç", "Open in Browser") },
          { label: L("Geçmişi Temizle", "Clear History"), danger: true },
        ],
      });
      if (picked === 0) showHistory();
      else if (picked === 1) openWebHistory();
      else if (picked === 2) await clearHistory();
    },
  });
}

// The plugin may start long after Discord connected, so READY is not coming.
if (phoenix.currentUserId()) {
  activate(String(phoenix.currentUserId()));
  startCheck(5000);
}
