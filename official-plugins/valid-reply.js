// @description Yanıtladığı mesaj yüklü olmadığında "Orijinal mesaj silindi" yazmak yerine mesajı Discord'dan çekip gösterir.
// @version 1.2.2
// @author 1078973188718993418
// @platform desktop
// @permissions gateway discord-read discord-write messages

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

const settings = phoenix.settings.define({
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
  if (settings.debug) phoenix.log.info("valid-reply:", ...args);
}

/// Message type of a reply.
const TYPE_REPLY = 19;
/// Enough to cover a busy channel; the oldest entry goes first.
const CACHE_MAX = 500;
/// An original Discord said is gone (or hidden from this account) is not asked about again for this long.
const GONE_TTL_MS = 10 * 60 * 1000;
/// A lookup that failed for another reason (network, 5xx, rate limit) is not repeated for this long.
const FAIL_TTL_MS = 15 * 1000;
/// Pause before retrying a request that failed on the way.
const RETRY_MS = 1000;
/// Retries of a network error, a 5xx or a missing API session (right after startup or an account
/// switch). 429s and requests the runtime's budget refused are never retried: the runtime already
/// paused every plugin request for them.
const ERROR_RETRIES = 1;
/// Lookups running at once, so a page of replies cannot become a request storm.
const CONCURRENCY = 3;
/// A history reply is held up this long; Phoenix gives up on a hook at 4s. Replies whose original
/// comes later are fixed with a MESSAGE_UPDATE instead.
const REPLY_BUDGET_MS = 3000;

/// Message id -> the referenced message.
const cache = new Map();
/// Message id -> when Discord said the original is gone or not visible to this account.
const gone = new Map();
/// Message id -> when its lookup last failed for a reason that may pass.
const failures = new Map();
/// Message id -> the request in flight, so one reply shown twice shares a fetch.
const pending = new Map();
/// Channel id -> how many of our own lookups are in flight there. The response hook can't count
/// on the query surviving in `path`, so this is how it tells our replies from the client's.
const own = new Map();
/// No request goes out before this time, set by a 429 or a missing session.
let blockedUntil = 0;
let running = 0;
const waiting = [];

/// Sets `key` in a map that drops its oldest entry beyond CACHE_MAX.
function put(map, key, value) {
  if (!map.has(key) && map.size >= CACHE_MAX) map.delete(map.keys().next().value);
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

/// Whether `m` is a reply whose original the client did not get along with it.
function needsFix(m) {
  return (
    m &&
    typeof m === "object" &&
    m.type === TYPE_REPLY &&
    !m.referenced_message &&
    typeof m.message_reference?.message_id === "string"
  );
}

/// Whether a rejected `phoenix.discord` call only means Phoenix has not sent a request yet.
function isNoSession(e) {
  return /no session/i.test(String(e?.message ?? e));
}

/// Discord's JSON error code of `res`, or 0.
function errorCode(res) {
  try {
    return Number(res.json()?.code) || 0;
  } catch {
    return 0;
  }
}

/// The server of `channelId` when it is the one on screen, so a late MESSAGE_UPDATE carries it.
function guildOf(channelId) {
  try {
    const here = phoenix.navigation?.current?.();
    return here && here.channelId === channelId ? here.guildId : null;
  } catch {
    return null;
  }
}

/// Whether `channelId` is the channel on screen, whose history is being drawn.
function onScreen(channelId) {
  try {
    const here = phoenix.navigation?.current?.();
    return channelId != null && here?.channelId === String(channelId);
  } catch {
    return false;
  }
}

/// Channel id -> replies of a channel off screen, looked up only once it is opened.
const deferred = new Map();
const DEFERRED_CHANNELS = 20;
const DEFERRED_PER_CHANNEL = 50;

function defer(m) {
  const channel = m?.channel_id == null ? null : String(m.channel_id);
  if (!channel || m?.id == null) return;
  let items = deferred.get(channel);
  if (!items) {
    if (deferred.size >= DEFERRED_CHANNELS) deferred.delete(deferred.keys().next().value);
    items = new Map();
    deferred.set(channel, items);
  }
  if (!items.has(String(m.id)) && items.size >= DEFERRED_PER_CHANNEL) items.delete(items.keys().next().value);
  items.set(String(m.id), { ...m });
}

/// Runs `fn` once fewer than CONCURRENCY lookups are in flight.
async function limited(fn) {
  // A finishing lookup hands its slot straight to the next waiter, so `running` stays exact.
  if (running >= CONCURRENCY) await new Promise((resolve) => waiting.push(resolve));
  else running++;
  try {
    return await fn();
  } finally {
    const next = waiting.shift();
    if (next) next();
    else running--;
  }
}

/// A GET that retries one short outage. A 429 or a budget refusal holds every lookup back and
/// rejects at once. Resolves with any other answer.
async function request(path) {
  let errors = 0;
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
      if (++errors > ERROR_RETRIES) throw e;
      const delay = isNoSession(e) ? 2000 : RETRY_MS;
      debug("request failed, retrying in", delay, "ms", path, String(e?.message ?? e));
      blockedUntil = Math.max(blockedUntil, Date.now() + delay);
      continue;
    }
    if (res.status === 429) {
      let seconds = 5;
      try {
        seconds = Number(res.json()?.retry_after) || 5;
      } catch {}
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

/// The original, or null when Discord says it is gone. A single-message GET is bot-only, so this
/// asks for the one message around its id, which user accounts may do. Only Discord's own answers
/// (404, 403 Missing Access/Permissions, or a page without the message) count as gone; any other
/// failure rejects so it is retried later instead of being remembered as deleted.
async function fetchAround(channelId, id) {
  const res = await request(`/channels/${channelId}/messages?limit=1&around=${id}`);
  const code = res.ok ? 0 : errorCode(res);
  if (res.status === 404 || (res.status === 403 && (code === 50001 || code === 50013))) {
    debug("original", id, "is gone: status", res.status, "code", code);
    put(gone, id, Date.now());
    return null;
  }
  if (!res.ok) throw new Error(`status ${res.status}${code ? ` code ${code}` : ""}`);
  const list = res.json();
  if (!Array.isArray(list)) throw new Error("unexpected reply");
  const found = list.find((x) => x && String(x.id) === id) ?? null;
  if (found) {
    debug("original", id, "found");
    put(cache, id, found);
  } else {
    debug("original", id, "is not in its channel any more");
    put(gone, id, Date.now());
  }
  return found;
}

/// The original of reply target `id`, shared by every caller while in flight.
function lookup(channelId, id) {
  if (cache.has(id)) return Promise.resolve(cache.get(id));
  if (fresh(gone, id, GONE_TTL_MS)) return Promise.resolve(null);
  if (fresh(failures, id, FAIL_TTL_MS)) return Promise.reject(new Error("recent failure"));
  let job = pending.get(id);
  if (!job) {
    own.set(channelId, (own.get(channelId) ?? 0) + 1);
    job = limited(() => fetchAround(channelId, id))
      .catch((e) => {
        put(failures, id, Date.now());
        throw e;
      })
      .finally(() => {
        pending.delete(id);
        const left = (own.get(channelId) ?? 1) - 1;
        if (left > 0) own.set(channelId, left);
        else own.delete(channelId);
      });
    pending.set(id, job);
  }
  return job;
}

function lookupFor(m) {
  const ref = m.message_reference;
  return lookup(String(ref.channel_id ?? m.channel_id), ref.message_id);
}

/// A missing session is warned about once; the lookup is retried after FAIL_TTL_MS anyway.
let noSessionTold = false;

function warnFetch(e) {
  if (isNoSession(e)) {
    if (noSessionTold) return debug("no session yet", String(e?.message ?? e));
    noSessionTold = true;
  }
  phoenix.log.warn("valid-reply: " + L("mesaj çekilemedi", "could not fetch message"), String(e?.message ?? e));
}

/// Message id -> newest copy of a reply whose original is still being fetched. Edits replace it
/// and deletes drop it, so the delayed update can't revert an edit or resurrect a message.
const tracked = new Map();
function track(m, guildId) {
  const copy = { ...m };
  if (copy.guild_id == null && guildId) copy.guild_id = guildId;
  put(tracked, String(m.id), copy);
}

/// Sends the tracked copy of `key` again with its original. `found` null clears the field so
/// Phoenix settles on "deleted"; that is only worth a frame for a live reply.
function deliver(key, found, sendGone) {
  const full = tracked.get(key);
  tracked.delete(key);
  if (!full || (!found && !sendGone)) return;
  full.referenced_message = found ?? null;
  debug("re-rendering reply", key, found ? "with its original" : "as deleted");
  try {
    phoenix.enqueue(phoenix.gateway.messageUpdate, full);
  } catch (e) {
    phoenix.log.warn("valid-reply: " + L("güncelleme gönderilemedi", "could not send the update"), e);
  }
}

phoenix.on(phoenix.gateway.messageUpdate, (m) => {
  const key = m?.id == null ? null : String(m.id);
  const old = key ? tracked.get(key) : null;
  if (old) tracked.set(key, { ...old, ...m });
  const items = key && m?.channel_id != null ? deferred.get(String(m.channel_id)) : null;
  const later = items?.get(key);
  if (later) items.set(key, { ...later, ...m });
});
/// Forgets message `id` of `channel`, tracked or deferred.
function forget(id, channel) {
  tracked.delete(String(id));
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

/// Looks up `m`'s original and sends `m` again with it; `sendGone` also sends it as deleted.
function fixLater(m, guildId, sendGone) {
  const key = String(m.id);
  track(m, guildId);
  lookupFor(m).then(
    (found) => deliver(key, found, sendGone),
    (e) => {
      tracked.delete(key);
      warnFetch(e);
    }
  );
}

/// A channel was opened: its replies held back while it was off screen are looked up now.
phoenix.navigation?.onChannelSelect?.((here) => {
  const channel = here?.channelId == null ? null : String(here.channelId);
  const items = channel ? deferred.get(channel) : null;
  if (!items) return;
  deferred.delete(channel);
  debug("channel opened, looking up", items.size, "deferred replies");
  for (const m of items.values()) if (needsFix(m)) fixLater(m, here.guildId ?? null, false);
});

/// History, jumps and searches, which is how replies to old messages reach the client. The reply
/// is held up to REPLY_BUDGET_MS; originals that arrive later are sent as a MESSAGE_UPDATE.
try {
  phoenix.discord.onResponse({ method: "GET", pathIncludes: "/messages" }, async (res) => {
    try {
      // Our own lookups come back through this hook; they never hold replies worth fixing.
      if (res.status !== 200 || res.path.includes("limit=1&around=")) return undefined;
      const body = res.json();
      if (!Array.isArray(body)) return undefined;
      const todo = body.filter(needsFix);
      if (!todo.length) return undefined;
      const channel = /\/channels\/(\d+)\/messages/.exec(res.path)?.[1] ?? null;
      if (channel && own.has(channel) && body.length <= 1) return undefined;
      // History loaded for a channel off screen: nothing is drawn, so nothing is fetched yet.
      if (!onScreen(channel)) {
        for (const m of todo) defer(m);
        debug(res.path, ": off screen,", todo.length, "replies deferred");
        return undefined;
      }
      const guildId = channel ? guildOf(channel) : null;
      let open = true;
      let changed = false;
      const jobs = todo.map((m) => {
        const key = String(m.id);
        return lookupFor(m).then(
          (found) => {
            if (open) {
              tracked.delete(key);
              if (found) {
                m.referenced_message = found;
                changed = true;
              }
            } else {
              deliver(key, found, false);
            }
          },
          (e) => {
            tracked.delete(key);
            warnFetch(e);
          }
        );
      });
      // Copies made now, before any lookup lands, so a late update has the full message.
      for (const m of todo) track(m, guildId);
      await Promise.race([Promise.all(jobs), phoenix.sleep(REPLY_BUDGET_MS)]);
      open = false;
      debug(res.path, ":", todo.length, "replies without original,", tracked.size, "still waiting");
      // Nothing filled: return nothing so the original reply is not re-serialized.
      return changed ? { body } : undefined;
    } catch (e) {
      phoenix.log.warn("valid-reply: " + L("yanıt işlenemedi", "could not process reply"), e);
      return undefined;
    }
  });
} catch (e) {
  phoenix.log.warn("valid-reply: " + L("yanıtlar izlenemedi", "could not watch responses"), e);
}

/// A reply that arrives live. The gateway hook can't wait for a request, so the original is added
/// to the stored message once it is here.
phoenix.on(phoenix.gateway.messageCreate, (m) => {
  if (!needsFix(m)) return;
  if (!onScreen(m.channel_id)) {
    defer(m);
    return;
  }
  fixLater(m, null, true);
});

/// Another account came to the front: what was hidden from the old one may be visible now.
phoenix.onAccountSwitch?.(() => {
  debug("account switched, forgetting gone and failed lookups");
  gone.clear();
  failures.clear();
});

phoenix.onUnload(() => {
  cache.clear();
  gone.clear();
  pending.clear();
  tracked.clear();
  failures.clear();
  deferred.clear();
});
