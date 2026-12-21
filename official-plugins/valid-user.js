// @description Yüklenmemiş kullanıcıların etiketlerinde "@unknown-user" yerine gerçek adı gösterir; kullanıcıyı Discord'dan çekip önbelleğe alır.
// @version 1.2.0
// @author 1078973188718993418
// @platform desktop
// @permissions gateway rewrite discord-read discord-write http

"use strict";

// A `<@id>` whose user is not in the message's `mentions` is drawn as "@unknown-user".
// Phoenix looks names up in `mentions`, so the fix is to put the user there: history
// replies are rewritten after fetching the missing users, gateway events from the cache.

/// A user is looked up this many times at most per history reply, so a long channel of
/// strangers cannot flood the API.
const MAX_FETCH_PER_REPLY = 25;
/// A history reply is held up this long for lookups. Phoenix gives up on a hook at 4s.
const REPLY_BUDGET_MS = 3000;
/// Pause after each lookup, to stay below Discord's rate limit.
const GAP_MS = 300;
/// Lookups running at once. Profiles have a tighter rate limit than most routes.
const CONCURRENCY = 2;
/// Live messages kept while their unknown users are fetched.
const LIVE_MAX = 300;
/// A user that Discord says does not exist is not asked about again for this long.
const MISSING_TTL_MS = 10 * 60 * 1000;
/// Users kept in the stored cache, newest last.
const STORE_LIMIT = 500;

/// The FourCord site (same host as `community::SITE`), which looks users up with a bot token.
const SITE = "https://4cord.com";

const MENTION =/<@!?(\d{15,25})>/g;

/// Id -> user object as `/users/{id}` returned it.
const users = new Map();
/// Id -> when it was found missing.
const missing = new Map();
/// Id -> the lookup in flight, so one user is never asked for twice at once.
const pending = new Map();
/// No request goes out before this time, set by a 429.
let blockedUntil = 0;
/// Waiting lookups, newest first: the message just received matters more than older ones.
const queue = [];
let running = 0;
/// Message id -> full live message that had unknown mentions, until its users arrive.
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

/// Waits out a 429 for every lookup. Returns whether `res` was one.
function rateLimited(res) {
  if (res.status !== 429) return false;
  let seconds = 1;
  try {
    seconds = Number(res.json()?.retry_after) || 1;
  } catch {}
  blockedUntil = Date.now() + Math.ceil(seconds * 1000) + 100;
  return true;
}

/// Asks the FourCord site, which holds a bot token and may read `/users/{id}`. `gone` is the
/// site saying the account does not exist; any other failure just means "ask Discord instead".
async function siteLookup(id) {
  try {
    const res = await phoenix.fetch(`${SITE}/api/discord/users/${id}`);
    if (res.ok) {
      const u = res.json();
      if (u?.id) return { user: u, gone: false };
    }
    return { user: null, gone: res.status === 404 };
  } catch {
    return { user: null, gone: false };
  }
}

/// The user behind `id`. The site is asked first (`/users/{id}` is bot-only, 403 for user
/// accounts); failing that this reads the profile, which works for anyone sharing a server or a
/// friendship, and falls back to the member in `guildId` when the profile is refused. Resolves the task's promise with the user,
/// or null when the account is gone. A 429 puts the task back at the front after waiting.
async function runTask(task) {
  const { id, guildId } = task;
  try {
    const wait = blockedUntil - Date.now();
    if (wait > 0) await phoenix.sleep(Math.min(wait, 30000));
    const viaSite = await siteLookup(id);
    let res = null;
    let found = viaSite.user;
    if (!found && !viaSite.gone) {
      res = await phoenix.discord.get(`/users/${id}/profile`);
      if (rateLimited(res)) {
        queue.unshift(task);
        return;
      }
      found = res.ok ? res.json()?.user : null;
    }
    if (!found && res && guildId && (res.status === 403 || res.status === 404)) {
      res = await phoenix.discord.get(`/guilds/${guildId}/members/${id}`);
      if (rateLimited(res)) {
        queue.unshift(task);
        return;
      }
      found = res.ok ? res.json()?.user : null;
    }
    let user = null;
    if (found?.id) {
      user = slim(found);
      users.delete(id);
      users.set(id, user);
      scheduleSave();
    } else {
      // 404 and friends: the account is deleted or unreachable. Not worth another try soon.
      missing.set(id, Date.now());
    }
    pending.delete(id);
    task.resolve(user);
  } catch (e) {
    phoenix.log.warn("valid-user: kullanıcı alınamadı", id, e);
    missing.set(id, Date.now());
    pending.delete(id);
    task.resolve(null);
  } finally {
    await phoenix.sleep(GAP_MS);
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
  const gone = missing.get(id);
  if (gone && Date.now() - gone < MISSING_TTL_MS) return Promise.resolve(null);
  if (pending.has(id)) return pending.get(id);
  const job = new Promise((resolve) => {
    queue.unshift({ id, guildId: guildId ? String(guildId) : null, resolve });
    pump();
  });
  pending.set(id, job);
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

/// Adds cached users for every unknown mention in `m`. Returns the ids still unknown.
function fill(m, rest) {
  if (!m || typeof m !== "object") return;
  const known = knownOf(m);
  const ids = new Set();
  unknownIds(m.content, known, ids);
  for (const e of m.embeds ?? []) {
    unknownIds(e?.description, known, ids);
    unknownIds(e?.title, known, ids);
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

/// Gateway messages can't wait for a lookup: use the cache now, and once the missing users
/// arrive, feed the client the full message again with `mentions` filled in.
function onGateway(payload, isCreate) {
  try {
    const rest = new Set();
    fillAll(payload, rest);
    const ids = [...rest];
    if (isCreate && ids.length && payload?.id) {
      if (live.size >= LIVE_MAX) live.delete(live.keys().next().value);
      live.set(String(payload.id), snapshot(payload));
      const key = String(payload.id);
      Promise.allSettled(ids.slice(0, 5).map((id) => fetchUser(id, payload.guild_id))).then(() => {
        const m = live.get(key);
        live.delete(key);
        if (!m) return;
        const before = JSON.stringify([m.mentions, m.referenced_message?.mentions]);
        fillAll(m, new Set());
        if (before === JSON.stringify([m.mentions, m.referenced_message?.mentions])) return;
        phoenix.enqueue(phoenix.gateway.messageUpdate, m);
      });
    } else {
      for (const id of ids.slice(0, 5)) fetchUser(id, payload?.guild_id);
    }
  } catch (e) {
    phoenix.log.warn("valid-user: ileti işlenemedi", e);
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
  if (key && live.has(key)) live.set(key, snapshot(m));
});
phoenix.on(phoenix.gateway.messageDelete, (d) => {
  if (d?.id != null) live.delete(String(d.id));
});
if (phoenix.gateway.messageDeleteBulk) {
  phoenix.on(phoenix.gateway.messageDeleteBulk, (d) => {
    for (const id of d?.ids ?? []) live.delete(String(id));
  });
}

try {
  phoenix.discord.onResponse({ method: "GET", pathIncludes: "/messages" }, async (res) => {
    if (res.status !== 200) return;
    try {
      const body = res.json();
      if (!body) return;
      const messages = collect(body, []);
      const rest = new Set();
      for (const m of messages) fillAll(m, rest);
      if (rest.size) {
        const jobs = [...rest].slice(0, MAX_FETCH_PER_REPLY).map((id) => fetchUser(id));
        // Lookups that miss the budget still land in the cache for later.
        await Promise.race([Promise.allSettled(jobs), phoenix.sleep(REPLY_BUDGET_MS)]);
        for (const m of messages) fillAll(m, new Set());
      }
      return { body };
    } catch (e) {
      phoenix.log.warn("valid-user: yanıt işlenemedi", e);
    }
  });
} catch (e) {
  phoenix.log.warn("valid-user: geçmiş yanıtları izlenemedi", e);
}

phoenix.onUnload(() => {
  queue.length = 0;
  live.clear();
  try {
    phoenix.storage.set("users", [...users.values()].slice(-STORE_LIMIT));
  } catch {}
});
