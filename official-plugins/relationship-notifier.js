// @description Arkadaşlıktan çıkarıldığında, sunucudan atıldığında veya gruptan çıkarıldığında bildirir; geçmişi eklentinin ayarlarından veya gelen kutusundaki düğmeden görülebilir.
// @version 1.4.1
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
<title>FourCord</title>
<style>
*{box-sizing:border-box}
body{margin:0;background:#1e1f22;color:#dbdee1;font:14px/1.45 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
header{position:sticky;top:0;z-index:5;background:#2b2d31;border-bottom:1px solid #111214;padding:12px 20px;display:flex;flex-wrap:wrap;gap:10px 18px;align-items:center}
h1{font-size:18px;margin:0;color:#fff}
.meta{color:#949ba4;font-size:12px}
.tools{display:flex;flex-wrap:wrap;gap:8px;align-items:center;margin-left:auto}
input,select{background:#1e1f22;color:#dbdee1;border:1px solid #3f4147;border-radius:6px;padding:7px 10px;font:inherit}
input:focus,select:focus{outline:2px solid #5865f2;border-color:transparent}
.chip{cursor:pointer;border:1px solid #3f4147;background:#1e1f22;color:#dbdee1;border-radius:999px;padding:5px 12px;font:inherit;font-size:12px}
.chip.on{background:#5865f2;border-color:#5865f2;color:#fff}
main{display:grid;grid-template-columns:280px 1fr;gap:16px;padding:16px 20px;max-width:1200px;margin:0 auto}
aside,section{min-width:0}
h2{font-size:12px;text-transform:uppercase;letter-spacing:.04em;color:#949ba4;margin:0 0 8px}
.user{display:flex;gap:10px;align-items:center;padding:8px;border-radius:8px;cursor:pointer}
.user:hover{background:#2b2d31}
.user.sel{background:#404249}
.av{width:36px;height:36px;border-radius:50%;flex:none;display:flex;align-items:center;justify-content:center;font-weight:700;color:#fff;overflow:hidden}
.av img{width:100%;height:100%;object-fit:cover}
.un{font-weight:600;color:#fff;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.uc{font-size:12px;color:#949ba4}
.card{background:#2b2d31;border-radius:10px;padding:12px 14px;margin-bottom:10px;border-left:4px solid #5865f2}
.top{display:flex;flex-wrap:wrap;gap:8px;align-items:center;margin-bottom:6px}
.badge{border-radius:4px;padding:1px 8px;font-size:11px;font-weight:700;color:#111}
.who{font-weight:600;color:#fff}
.where,.time{color:#949ba4;font-size:12px}
.time{margin-left:auto}
.txt{white-space:pre-wrap;overflow-wrap:anywhere}
.old{white-space:pre-wrap;overflow-wrap:anywhere;color:#949ba4;text-decoration:line-through;margin-bottom:4px}
.old small{text-decoration:none;display:inline-block;margin-right:6px}
.arrow{color:#f0b232;font-weight:700}
.files{display:flex;flex-wrap:wrap;gap:6px;margin-top:8px}
.file{background:#1e1f22;border-radius:6px;padding:3px 8px;font-size:12px;color:#00a8fc;text-decoration:none}
.thumb{max-width:260px;max-height:180px;border-radius:6px;display:block}
.empty{color:#949ba4;text-align:center;padding:40px 0}
@media(max-width:760px){main{grid-template-columns:1fr}.tools{margin-left:0}}
</style></head><body>
<header><h1 id="title"></h1><span class="meta" id="meta"></span>
<div class="tools"><input id="q" type="search" placeholder="Ara..." autocomplete="off"><span id="chips"></span>
<select id="ord"><option value="new">Yeniden eskiye</option><option value="old">Eskiden yeniye</option></select></div></header>
<main><aside><h2 id="uh"></h2><div id="users"></div></aside><section><h2 id="eh"></h2><div id="events"></div></section></main>
<script id="d" type="application/json">%%DATA%%</script>
<script>
(function(){
var D=JSON.parse(document.getElementById("d").textContent);
function $(i){return document.getElementById(i)}
function el(t,c,x){var e=document.createElement(t);if(c)e.className=c;if(x!=null)e.textContent=String(x);return e}
function safe(u){return typeof u==="string"&&/^https:\/\//i.test(u)}
function fmt(t){return t?new Date(t).toLocaleString("tr-TR"):"-"}
function hue(s){var h=0;for(var i=0;i<s.length;i++)h=(h*31+s.charCodeAt(i))%360;return h}
function col(c){return /^#[0-9a-f]{6}$/i.test(c)?c:"#5865f2"}
var T={},users={},S={q:"",on:{},user:null,old:false},MAX=600;
D.types.forEach(function(t){T[t.k]=t;S.on[t.k]=true});
function key(e){return e.id||e.u||"Bilinmeyen"}
D.events.forEach(function(e){
  var n=key(e),u=users[n]||(users[n]={key:n,name:e.u||"Bilinmeyen",a:null,s:"",n:{},t:0});
  if(safe(e.a)&&!u.a)u.a=e.a;
  if(e.s&&!u.s)u.s=e.s;
  u.n[e.k]=(u.n[e.k]||0)+1;u.t++;
});
function av(u){
  var d=el("div","av");
  if(safe(u.a)){var i=document.createElement("img");i.src=u.a;i.alt="";i.referrerPolicy="no-referrer";d.appendChild(i)}
  else{d.textContent=(Array.from(u.name)[0]||"?").toUpperCase();d.style.background="hsl("+hue(u.name)+",45%,40%)"}
  return d;
}
function match(e){
  if(!S.on[e.k])return false;
  if(S.user!==null&&key(e)!==S.user)return false;
  if(!S.q)return true;
  var h=[e.u,e.s,e.w,e.c].concat((e.p||[]).map(function(p){return p.c}),(e.f||[]).map(function(f){return f.n||f})).join("\n").toLowerCase();
  return h.indexOf(S.q)>=0;
}
function drawUsers(){
  var box=$("users");box.textContent="";
  var all=el("div","user"+(S.user===null?" sel":""));
  all.appendChild(el("div","uc","Tümü ("+D.events.length+")"));
  all.onclick=function(){S.user=null;draw()};box.appendChild(all);
  Object.keys(users).map(function(k){return users[k]}).sort(function(a,b){return b.t-a.t}).forEach(function(u){
    var r=el("div","user"+(S.user===u.key?" sel":""));
    r.appendChild(av(u));
    var b=el("div");b.style.minWidth="0";
    b.appendChild(el("div","un",u.name));
    if(u.s)b.appendChild(el("div","uc",u.s));
    b.appendChild(el("div","uc",D.types.filter(function(t){return u.n[t.k]}).map(function(t){return t.label+": "+u.n[t.k]}).join(" · ")));
    r.appendChild(b);
    r.onclick=function(){S.user=S.user===u.key?null:u.key;draw()};
    box.appendChild(r);
  });
}
function card(e){
  var t=T[e.k]||{label:e.k,color:"#5865f2"},c=el("div","card");
  c.style.borderLeftColor=col(t.color);
  var top=el("div","top"),b=el("span","badge",t.label);b.style.background=col(t.color);top.appendChild(b);
  if(e.u)top.appendChild(el("span","who",e.u));
  if(e.w)top.appendChild(el("span","where",e.w));
  top.appendChild(el("span","time",fmt(e.t)));c.appendChild(top);
  (e.p||[]).forEach(function(p){
    var o=el("div","old");o.appendChild(el("small",null,fmt(p.t)));o.appendChild(document.createTextNode(p.c));c.appendChild(o);
  });
  if(e.p&&e.p.length)c.appendChild(el("div","arrow","→"));
  if(e.c)c.appendChild(el("div","txt",e.c));
  if(e.f&&e.f.length){
    var fs=el("div","files");
    e.f.forEach(function(f){
      var o=typeof f==="string"?{n:f,u:f}:f,u=safe(o.u)?o.u:null,pu=safe(o.p)?o.p:null,nm=o.n||(u||"").split("?")[0].split("/").pop()||"dosya";
      if(u||pu){
        if(/^image\//.test(o.c||"")||/\.(png|jpe?g|gif|webp)$/i.test(nm)){var im=document.createElement("img");im.className="thumb";im.src=pu||u;im.alt="";im.referrerPolicy="no-referrer";fs.appendChild(im)}
        var a=el("a","file",nm);a.href=u||pu;a.target="_blank";a.rel="noopener noreferrer";fs.appendChild(a);
      }else fs.appendChild(el("span","file",nm));
    });
    c.appendChild(fs);
  }
  return c;
}
function drawEvents(){
  var box=$("events");box.textContent="";
  var l=D.events.filter(match).sort(function(a,b){return S.old?a.t-b.t:b.t-a.t});
  if(!l.length){box.appendChild(el("div","empty","Kayıt bulunamadı."));return}
  l.slice(0,MAX).forEach(function(e){box.appendChild(card(e))});
  if(l.length>MAX)box.appendChild(el("div","empty",(l.length-MAX)+" kayıt daha var; aramayı daraltın."));
}
function drawChips(){
  var box=$("chips");box.textContent="";
  D.types.forEach(function(t){
    var n=D.events.filter(function(e){return e.k===t.k}).length;
    var b=el("button","chip"+(S.on[t.k]?" on":""),t.label+" "+n);b.type="button";
    b.onclick=function(){S.on[t.k]=!S.on[t.k];draw()};box.appendChild(b);
  });
}
function draw(){drawChips();drawUsers();drawEvents()}
$("title").textContent=D.title;$("uh").textContent=D.usersLabel;$("eh").textContent=D.eventsLabel;
$("meta").textContent="Oluşturuldu: "+fmt(D.generated)+" · "+D.events.length+" olay · "+Object.keys(users).length+" kişi";
$("q").oninput=function(){S.q=this.value.trim().toLowerCase();drawEvents()};
$("ord").onchange=function(){S.old=this.value==="old";drawEvents()};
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
    { k: "friend", label: "Arkadaş", color: "#f23f43" },
    { k: "request", label: "İstek", color: "#f0b232" },
    { k: "guild", label: "Sunucu", color: "#5865f2" },
    { k: "group", label: "Grup", color: "#23a559" },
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
    title: "İlişki Geçmişi",
    generated: Date.now(),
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
