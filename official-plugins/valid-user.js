// @description Yüklenmemiş kullanıcıların etiketlerinde "@unknown-user" yerine gerçek adı gösterir; kullanıcıyı Discord'dan çekip önbelleğe alır. Profil linklerini etikete çevirebilir.
// @version 1.4.2
// @author 1078973188718993418
// @platform desktop
// @permissions gateway rewrite discord-read discord-write http

"use strict";

// A `<@id>` whose user is not in the message's `mentions` is drawn as "@unknown-user".
// Phoenix looks names up in `mentions`, so the fix is to put the user there: history
// replies are rewritten after fetching the missing users, gateway events from the cache,
// and anything whose users arrive later is sent again as a MESSAGE_UPDATE.

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

const settings = phoenix.settings.define({
  profileLinks: {
    type: "switch",
    title: L("Profil linklerini etikete çevir", "Turn profile links into mentions"),
    description: L(
      "discord.com/users/<id> bağlantılarını etikete çevirir; tıklayınca Discord'un profil penceresi açılır.",
      "Turns discord.com/users/<id> links into mentions, so clicking opens Discord's profile popout."
    ),
    default: true,
  },
  debug: {
    type: "switch",
    title: L("Hata ayıklama kaydı", "Debug logging"),
    description: L(
      "Her aramayı ve kararı eklenti kaydına yazar. Sorun bildirirken açın.",
      "Writes every lookup and decision to the plugin log. Turn on when reporting a problem."
    ),
    default: false,
  },
});

/// Logs a decision when the debug setting is on.
function debug(...args) {
  if (settings.debug) phoenix.log.info("valid-user:", ...args);
}

/// A user is looked up this many times at most per history reply, so a long channel of
/// strangers cannot flood the API.
const MAX_FETCH_PER_REPLY = 25;
/// A history reply is held up this long for lookups. Phoenix gives up on a hook at 4s.
const REPLY_BUDGET_MS = 3000;
/// Pause after each lookup, to stay below Discord's rate limit.
const GAP_MS = 300;
/// Lookups running at once. Profiles have a tighter rate limit than most routes.
const CONCURRENCY = 2;
/// Messages kept while their unknown users are fetched.
const LIVE_MAX = 300;
/// A user that Discord says does not exist (or this account may not see) is not asked about
/// again for this long.
const MISSING_TTL_MS = 10 * 60 * 1000;
/// A lookup that failed for another reason (network, 5xx, rate limit) waits this long.
const FAIL_TTL_MS = 30 * 1000;
/// Users kept in the stored cache, newest last.
const STORE_LIMIT = 500;
/// Pause before retrying a request that failed on the way, multiplied by the attempt.
const RETRY_MS = 1000;
/// Network failures and 5xx answers are retried this often. 429s and requests the runtime's
/// budget refused never are: the runtime already paused every plugin request for them.
const ERROR_RETRIES = 1;
/// Retries while Phoenix has no API session yet (right after startup or an account switch).
const NO_SESSION_RETRIES = 3;

/// The FourCord site (same host as `community::SITE`), which looks users up with a bot token.
const SITE = "https://4cord.com";

const MENTION = /<@!?(\d{15,25})>/g;

/// Id -> user object as `/users/{id}` returned it.
const users = new Map();
/// Id -> when Discord said it is gone or out of reach.
const missing = new Map();
/// Id -> when its lookup last failed for a reason that may pass.
const failed = new Map();
/// Id -> the lookup in flight, so one user is never asked for twice at once.
const pending = new Map();
/// No request goes out before this time, set by a 429 or a missing session.
let blockedUntil = 0;
/// Waiting lookups, newest first: the message just received matters more than older ones.
const queue = [];
let running = 0;
/// Message id -> { m: newest full copy, waits: refreshes still running } for messages whose
/// unknown users are being fetched.
const live = new Map();

try {
  const saved = phoenix.storage.get("users");
  if (Array.isArray(saved)) for (const u of saved) if (u?.id) users.set(String(u.id), u);
} catch {}

let saveTimer = false;
/// Writes the cache a moment after the last change instead of on every lookup.
async function scheduleSave() {
  if (saveTimer) return;
  saveTimer = true;
  await phoenix.sleep(5000);
  saveTimer = false;
  try {
    phoenix.storage.set("users", [...users.values()].slice(-STORE_LIMIT));
  } catch {}
}

/// Sets `key` in a map that drops its oldest entry beyond STORE_LIMIT.
function put(map, key, value) {
  if (!map.has(key) && map.size >= STORE_LIMIT) map.delete(map.keys().next().value);
  map.set(key, value);
}

/// Whether `map` holds a time for `key` younger than `ttl`; drops it when older.
function fresh(map, key, ttl) {
  const at = map.get(key);
  if (at === undefined) return false;
  if (Date.now() - at < ttl) return true;
  map.delete(key);
  return false;
}

/// The fields Phoenix needs to draw a mention, nothing else of the profile.
function slim(u) {
  return {
    id: String(u.id),
    username: u.username,
    discriminator: u.discriminator ?? "0",
    global_name: u.global_name ?? null,
    avatar: u.avatar ?? null,
    bot: u.bot ?? false,
    public_flags: u.public_flags ?? 0,
  };
}

function json(res) {
  try {
    return res.json();
  } catch {
    return null;
  }
}

/// Discord's JSON error code of `res`, or 0.
function errorCode(res) {
  return Number(json(res)?.code) || 0;
}

/// Whether a rejected `phoenix.discord` call only means Phoenix has not sent a request yet.
function isNoSession(e) {
  return /no session/i.test(String(e?.message ?? e));
}

/// Whether `channelId` is the channel on screen, whose messages are being drawn.
function onScreen(channelId) {
  try {
    const here = phoenix.navigation?.current?.();
    return channelId != null && here?.channelId === String(channelId);
  } catch {
    return false;
  }
}

/// The server of `channelId` when it is the one on screen.
function guildOf(channelId) {
  try {
    const here = phoenix.navigation?.current?.();
    return here && here.channelId === channelId ? here.guildId : null;
  } catch {
    return null;
  }
}

/// A GET that waits a little for Phoenix's session and retries one short outage. A 429 or a
/// budget refusal holds every lookup back and rejects at once. Resolves with any other answer.
async function request(path) {
  let errors = 0;
  let noSession = 0;
  for (;;) {
    const wait = blockedUntil - Date.now();
    if (wait > 0) await phoenix.sleep(Math.min(wait, 30000));
    let res;
    try {
      res = await phoenix.discord.get(path);
    } catch (e) {
      if (e?.budget) {
        blockedUntil = Math.max(blockedUntil, Date.now() + (Number(e.retryAfter) || 5000));
        debug("held back by the request budget", path);
        throw e;
      }
      if (isNoSession(e)) {
        if (++noSession > NO_SESSION_RETRIES) throw e;
        const delay = Math.min(500 * 2 ** (noSession - 1), 5000);
        debug("no API session yet, retrying in", delay, "ms");
        blockedUntil = Math.max(blockedUntil, Date.now() + delay);
        continue;
      }
      if (++errors > ERROR_RETRIES) throw e;
      debug("request failed, retrying", path, String(e?.message ?? e));
      await phoenix.sleep(RETRY_MS * errors);
      continue;
    }
    if (res.status === 429) {
      const seconds = Number(json(res)?.retry_after) || 5;
      blockedUntil = Date.now() + Math.ceil(seconds * 1000) + 100;
      debug("rate limited for", seconds, "s");
      throw new Error("status 429");
    }
    if (res.status >= 500) {
      if (++errors > ERROR_RETRIES) throw new Error(`status ${res.status}`);
      debug("status", res.status, "retrying", path);
      await phoenix.sleep(RETRY_MS * errors);
      continue;
    }
    return res;
  }
}

/// Asks the FourCord site, which holds a bot token and may read `/users/{id}`. `gone` is the
/// site answering 404 in JSON (an HTML 404 is a broken deploy, not a missing user); any other
/// failure just means "ask Discord instead".
async function siteLookup(id) {
  try {
    const res = await phoenix.fetch(`${SITE}/api/discord/users/${id}`);
    if (res.ok) {
      const u = json(res);
      if (u?.id) return { user: u, gone: false };
    }
    const gone = res.status === 404 && json(res) !== null;
    if (!res.ok) debug("site answered", res.status, "for", id);
    return { user: null, gone };
  } catch (e) {
    debug("site unreachable for", id, String(e?.message ?? e));
    return { user: null, gone: false };
  }
}

/// The user behind `id`, or `gone` when Discord's own answer says this account can't have it.
/// The site is asked first (`/users/{id}` is bot-only, 403 for user accounts); failing that this
/// reads the profile, which works for anyone sharing a server or a friendship, and falls back to
/// the member in `guildId` when the profile is refused. Rejects on anything that may pass.
async function resolveUser(id, guildId) {
  const site = await siteLookup(id);
  if (site.user) return { user: site.user, via: "site" };
  if (site.gone) return { user: null, why: "site 404" };
  let res = await request(`/users/${id}/profile`);
  if (res.ok) {
    const u = json(res)?.user;
    if (u?.id) return { user: u, via: "profile" };
    throw new Error("profile without user");
  }
  if (res.status !== 403 && res.status !== 404) throw new Error(`profile status ${res.status}`);
  let why = `profile ${res.status} code ${errorCode(res)}`;
  if (guildId) {
    res = await request(`/guilds/${guildId}/members/${id}`);
    if (res.ok) {
      const u = json(res)?.user;
      if (u?.id) return { user: u, via: "member" };
      throw new Error("member without user");
    }
    if (res.status !== 403 && res.status !== 404) throw new Error(`member status ${res.status}`);
    why += `, member ${res.status} code ${errorCode(res)}`;
  }
  return { user: null, why };
}

async function runTask(task) {
  const { id, guildId } = task;
  let user = null;
  try {
    const r = await resolveUser(id, guildId);
    if (r.user) {
      user = slim(r.user);
      users.delete(id);
      users.set(id, user);
      scheduleSave();
      debug("found", id, "via", r.via);
    } else {
      put(missing, id, Date.now());
      debug("user", id, "out of reach:", r.why);
    }
  } catch (e) {
    // Not Discord's answer about the user: try again soon instead of hiding it for minutes.
    put(failed, id, Date.now());
    phoenix.log.warn("valid-user: " + L("kullanıcı alınamadı", "could not fetch user"), id, String(e?.message ?? e));
  } finally {
    pending.delete(id);
    task.resolve(user);
    try {
      await phoenix.sleep(GAP_MS);
    } catch {}
    running--;
    pump();
  }
}

function pump() {
  while (running < CONCURRENCY && queue.length) {
    running++;
    runTask(queue.shift());
  }
}

/// Asks for `id` unless it is known, known to be missing, or already being asked for.
/// `guildId`, when known, is where the mention was seen.
function fetchUser(id, guildId) {
  if (users.has(id)) return Promise.resolve(users.get(id));
  if (fresh(missing, id, MISSING_TTL_MS) || fresh(failed, id, FAIL_TTL_MS)) return Promise.resolve(null);
  if (pending.has(id)) return pending.get(id);
  const job = new Promise((resolve) => {
    queue.unshift({ id, guildId: guildId ? String(guildId) : null, resolve });
  });
  pending.set(id, job);
  pump();
  return job;
}

/// Ids written as `<@id>` in `text` that `known` does not hold.
function unknownIds(text, known, out) {
  if (typeof text !== "string" || !text.includes("<@")) return;
  for (const m of text.matchAll(MENTION)) if (!known.has(m[1])) out.add(m[1]);
}

/// A message and the message it replies to, since both draw mentions.
function related(m) {
  return m?.referenced_message ? [m, m.referenced_message] : [m];
}

function knownOf(m) {
  return new Set((m.mentions ?? []).map((u) => String(u.id)));
}

/// Pieces a bare profile link must not be taken from, then the link itself (group 1 = id):
/// code, masked links, `<...>` (suppressed embeds), and only after those the bare URL.
const PROFILE_LINK =
  /```[\s\S]*?(?:```|$)|``[^`]*``|`[^`\n]*`|\[[^\]\n]*\]\([^)\n]*\)|<[^>\s]*>|https:\/\/(?:(?:www|ptb|canary)\.)?discord(?:app)?\.com\/users\/(\d{17,20})\/?(?![\w/?#])/g;

/// Like PROFILE_LINK, but for embeds: a masked link to a profile (group 1 = id) is rewritten too,
/// since an embed's `[name](profile url)` otherwise opens nothing. Other masked links stay.
const EMBED_PROFILE_LINK =
  /```[\s\S]*?(?:```|$)|``[^`]*``|`[^`\n]*`|\[[^\]\n]*\]\(<?https:\/\/(?:(?:www|ptb|canary)\.)?discord(?:app)?\.com\/users\/(\d{17,20})\/?>?\)|\[[^\]\n]*\]\([^)\n]*\)|<[^>\s]*>|https:\/\/(?:(?:www|ptb|canary)\.)?discord(?:app)?\.com\/users\/(\d{17,20})\/?(?![\w/?#])/g;
const PROFILE_URL = /^https:\/\/(?:(?:www|ptb|canary)\.)?discord(?:app)?\.com\/users\/(\d{17,20})\/?$/;

/// Whether profile links of `m` may be rewritten: never the signed-in user's own messages, since
/// an edit would save the mention into them. Bots are fine.
function mayLink(m) {
  if (!settings.profileLinks) return false;
  const author = m.author?.id == null ? null : String(m.author.id);
  let me = null;
  try {
    me = phoenix.currentUserId();
  } catch {}
  return !!author && !!me && author !== me;
}

/// Turns profile links in `m.content` (bare only) and in its embeds' description and field values
/// (masked too) into `<@id>` so Discord's own profile popout opens. Ids of embed author/title
/// `url`s, which cannot become mentions, are added to `extra` so their users are resolved too.
function linkProfiles(m, extra) {
  if (!mayLink(m)) return;
  if (typeof m.content === "string" && m.content.includes("/users/")) {
    m.content = m.content.replace(PROFILE_LINK, (all, id) => (id ? `<@${id}>` : all));
  }
  const rewrite = (s) =>
    typeof s === "string" && s.includes("/users/")
      ? s.replace(EMBED_PROFILE_LINK, (all, masked, bare) => (masked || bare ? `<@${masked || bare}>` : all))
      : s;
  for (const e of Array.isArray(m.embeds) ? m.embeds : []) {
    if (!e || typeof e !== "object") continue;
    if (typeof e.description === "string") {
      const description = rewrite(e.description);
      if (description !== e.description) e.description = description;
    }
    if (Array.isArray(e.fields)) for (const f of e.fields) if (f && typeof f.value === "string") f.value = rewrite(f.value);
    for (const url of [e.url, e.author?.url]) {
      const id = typeof url === "string" ? PROFILE_URL.exec(url)?.[1] : null;
      if (id) extra.add(id);
    }
  }
}

/// Adds cached users for every unknown mention in `m`. Collects the ids still unknown.
function fill(m, rest) {
  if (!m || typeof m !== "object") return;
  const ids = new Set();
  linkProfiles(m, ids);
  const known = knownOf(m);
  for (const id of [...ids]) if (known.has(id)) ids.delete(id);
  unknownIds(m.content, known, ids);
  for (const e of m.embeds ?? []) {
    unknownIds(e?.description, known, ids);
    unknownIds(e?.title, known, ids);
    for (const f of Array.isArray(e?.fields) ? e.fields : []) unknownIds(f?.value, known, ids);
  }
  if (!ids.size) return;
  if (!Array.isArray(m.mentions)) m.mentions = [];
  for (const id of ids) {
    const u = users.get(id);
    if (u) m.mentions.push(u);
    else rest.add(id);
  }
}
/// Fills `m` and the message it replies to, collecting ids the cache could not answer.
function fillAll(m, rest) {
  for (const x of related(m)) fill(x, rest);
}

function mentionsOf(m) {
  return JSON.stringify([m.mentions, m.referenced_message?.mentions, m.content, m.referenced_message?.content, m.embeds, m.referenced_message?.embeds]);
}

/// Every message a history, pins or search reply may hold.
function collect(body, out) {
  if (Array.isArray(body)) {
    for (const x of body) collect(x, out);
  } else if (body && typeof body === "object") {
    if (typeof body.content === "string" && body.channel_id) out.push(body);
    else {
      if (body.message) collect(body.message, out);
      for (const key of ["items", "messages"]) if (Array.isArray(body[key])) collect(body[key], out);
    }
  }
  return out;
}

/// A copy of `m` (and its reply target) whose `mentions` arrays we may append to.
function snapshot(m) {
  const copy = { ...m, mentions: [...(m.mentions ?? [])] };
  if (copy.referenced_message) {
    copy.referenced_message = { ...copy.referenced_message, mentions: [...(copy.referenced_message.mentions ?? [])] };
  }
  return copy;
}

/// Keeps a full copy of `m` and, once `ids` are looked up, sends it again with `mentions`
/// filled in so mentions already drawn as "@unknown-user" get their names.
function refreshLater(m, ids, guildId) {
  if (!m?.id || !ids.length) return;
  const key = String(m.id);
  const copy = snapshot(m);
  if (copy.guild_id == null && guildId) copy.guild_id = guildId;
  const entry = live.get(key);
  if (entry) {
    entry.m = copy;
    entry.waits++;
  } else {
    if (live.size >= LIVE_MAX) live.delete(live.keys().next().value);
    live.set(key, { m: copy, waits: 1 });
  }
  Promise.allSettled(ids.map((id) => fetchUser(id, guildId))).then(() => {
    const cur = live.get(key);
    if (!cur) return;
    if (--cur.waits <= 0) live.delete(key);
    const before = mentionsOf(cur.m);
    fillAll(cur.m, new Set());
    if (before === mentionsOf(cur.m)) return;
    debug("re-rendering message", key, "with fetched mentions");
    try {
      phoenix.enqueue(phoenix.gateway.messageUpdate, cur.m);
    } catch (e) {
      phoenix.log.warn("valid-user: " + L("güncelleme gönderilemedi", "could not send the update"), e);
    }
  });
}

/// Channel id -> messages of a channel off screen whose unknown users are only looked up once
/// it is opened, so nothing is fetched for users no one is looking at.
const deferred = new Map();
const DEFERRED_CHANNELS = 20;
const DEFERRED_PER_CHANNEL = 50;

/// Keeps `m` (a full message) until its channel is opened.
function defer(m, ids) {
  const channel = m?.channel_id == null ? null : String(m.channel_id);
  if (!channel || !m?.id || !ids.length) return;
  let items = deferred.get(channel);
  if (!items) {
    if (deferred.size >= DEFERRED_CHANNELS) deferred.delete(deferred.keys().next().value);
    items = new Map();
    deferred.set(channel, items);
  }
  if (!items.has(String(m.id)) && items.size >= DEFERRED_PER_CHANNEL) items.delete(items.keys().next().value);
  items.set(String(m.id), { m: snapshot(m), ids });
}

phoenix.navigation?.onChannelSelect?.((here) => {
  const channel = here?.channelId == null ? null : String(here.channelId);
  const items = channel ? deferred.get(channel) : null;
  if (!items) return;
  deferred.delete(channel);
  debug("channel opened, looking up users of", items.size, "deferred messages");
  for (const { m, ids } of items.values()) refreshLater(m, ids, here.guildId ?? m.guild_id ?? null);
});

/// Gateway messages can't wait for a lookup: use the cache now, and once the missing users
/// arrive, feed the client the full message again with `mentions` filled in. Users are only
/// looked up for the channel on screen; other channels' messages wait until opened.
function onGateway(payload, isCreate) {
  try {
    const rest = new Set();
    fillAll(payload, rest);
    const ids = [...rest].slice(0, 5);
    if (!ids.length) return payload;
    // An update is a full message only when it carries the body and author; partial ones
    // (embeds resolving) would wipe the message if sent back.
    const full = isCreate || (typeof payload?.content === "string" && payload?.author);
    if (!onScreen(payload?.channel_id)) {
      if (full) defer(payload, ids);
      return payload;
    }
    if (full && payload?.id) refreshLater(payload, ids, payload.guild_id ?? null);
    else for (const id of ids) fetchUser(id, payload?.guild_id);
  } catch (e) {
    phoenix.log.warn("valid-user: " + L("ileti işlenemedi", "could not process message"), e);
  }
  return payload;
}
for (const name of ["messageCreate", "messageUpdate"]) {
  const sig = phoenix.gateway[name];
  if (sig) phoenix.hook(sig, { before: (p) => onGateway(p, name === "messageCreate") });
}

// While lookups run, the message may be edited or deleted. Keep the newest stored copy so the
// delayed update never reverts an edit, and drop deleted ids so it never resurrects a message.
phoenix.on(phoenix.gateway.messageUpdate, (m) => {
  const key = m?.id == null ? null : String(m.id);
  const entry = key ? live.get(key) : null;
  if (entry) entry.m = snapshot({ ...entry.m, ...m });
  const later = key && m?.channel_id != null ? deferred.get(String(m.channel_id))?.get(key) : null;
  if (later) later.m = snapshot({ ...later.m, ...m });
});
/// Forgets message `id` of `channel` in the deferred lists too.
function forget(id, channel) {
  live.delete(String(id));
  if (channel != null) deferred.get(String(channel))?.delete(String(id));
}
phoenix.on(phoenix.gateway.messageDelete, (d) => {
  if (d?.id != null) forget(d.id, d.channel_id);
});
if (phoenix.gateway.messageDeleteBulk) {
  phoenix.on(phoenix.gateway.messageDeleteBulk, (d) => {
    for (const id of d?.ids ?? []) forget(id, d?.channel_id);
  });
}

try {
  phoenix.discord.onResponse({ method: "GET", pathIncludes: "/messages" }, async (res) => {
    if (res.status !== 200) return undefined;
    try {
      const body = res.json();
      if (!body) return undefined;
      const messages = collect(body, []);
      if (!messages.length) return undefined;
      // Only a channel's history is re-sent later: search and pins hold messages of other channels.
      const channel = /\/channels\/(\d+)\/messages(?:\?|$)/.exec(res.path)?.[1] ?? null;
      const history = Array.isArray(body) && channel !== null;
      const guildId = channel ? guildOf(channel) : null;
      const before = messages.map(mentionsOf);
      const rest = new Set();
      for (const m of messages) fillAll(m, rest);
      // A history of a channel off screen (loaded ahead) is filled from the cache only; its
      // users are looked up once the channel is opened.
      if (rest.size && history && !onScreen(channel)) {
        for (const m of messages) {
          const left = new Set();
          fillAll(m, left);
          if (left.size) defer(m, [...left].slice(0, 5));
        }
        debug(res.path, ": off screen,", rest.size, "unknown users deferred");
      } else if (rest.size) {
        const asked = [...rest].slice(0, MAX_FETCH_PER_REPLY);
        const jobs = asked.map((id) => fetchUser(id, guildId));
        await Promise.race([Promise.allSettled(jobs), phoenix.sleep(REPLY_BUDGET_MS)]);
        const inFlight = new Set(asked.filter((id) => pending.has(id)));
        let late = 0;
        for (const m of messages) {
          const left = new Set();
          fillAll(m, left);
          // Only users still being fetched: the rest failed or are gone, and asking again would
          // only add requests past this reply's limit.
          const waitFor = [...left].filter((id) => inFlight.has(id));
          if (history && waitFor.length) {
            refreshLater(m, waitFor, guildId);
            late++;
          }
        }
        debug(res.path, ":", rest.size, "unknown users,", late, "messages re-rendered once they arrive");
      }
      const changed = messages.some((m, i) => mentionsOf(m) !== before[i]);
      // Nothing filled: return nothing so the reply is not re-serialized.
      return changed ? { body } : undefined;
    } catch (e) {
      phoenix.log.warn("valid-user: " + L("yanıt işlenemedi", "could not process reply"), e);
      return undefined;
    }
  });
} catch (e) {
  phoenix.log.warn("valid-user: " + L("geçmiş yanıtları izlenemedi", "could not watch history replies"), e);
}

/// Another account came to the front: users hidden from the old one may be visible now.
phoenix.onAccountSwitch?.(() => {
  debug("account switched, forgetting missing and failed users");
  missing.clear();
  failed.clear();
});

phoenix.onUnload(() => {
  queue.length = 0;
  live.clear();
  deferred.clear();
  try {
    phoenix.storage.set("users", [...users.values()].slice(-STORE_LIMIT));
  } catch {}
});
