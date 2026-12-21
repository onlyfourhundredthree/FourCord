// @description Yanıtladığı mesaj yüklü olmadığında "Orijinal mesaj silindi" yazmak yerine mesajı Discord'dan çekip gösterir.
// @version 1.1.1
// @author 1078973188718993418
// @platform desktop
// @permissions gateway discord-read discord-write messages

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

/// Message type of a reply.
const TYPE_REPLY = 19;
/// Enough to cover a busy channel; the oldest entry goes first.
const CACHE_MAX = 500;

/// Message id -> the referenced message, or null once Discord said it is gone, so a truly
/// deleted original is asked for only once.
const cache = new Map();
/// Message id -> the request in flight, so one reply shown twice shares a fetch.
const pending = new Map();
/// Channel id -> how many of our own lookups are in flight there. The response hook can't count
/// on the query surviving in `path`, so this is how it tells our replies from the client's.
const own = new Map();

function remember(id, value) {
  if (cache.size >= CACHE_MAX) cache.delete(cache.keys().next().value);
  cache.set(id, value);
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

/// Pause between retries of a failed lookup.
const RETRY_MS = 1000;
/// Lookups running at once, so a page of replies cannot become a request storm.
const CONCURRENCY = 3;
/// A lookup that failed is not repeated for this long.
const FAIL_TTL_MS = 30 * 1000;
/// Message id -> when its lookup last failed.
const failures = new Map();
/// No request goes out before this time, set by a 429.
let blockedUntil = 0;
let running = 0;
const waiting = [];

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

/// One `around=` request, retried twice on a network error or a 5xx. Caches the answer; a 4xx
/// other than 404/403 is not retried and not cached.
async function fetchAround(channelId, id) {
  let last;
  for (let attempt = 0; attempt < 3; attempt++) {
    if (attempt) await phoenix.sleep(RETRY_MS);
    const wait = blockedUntil - Date.now();
    if (wait > 0) await phoenix.sleep(Math.min(wait, 30000));
    let res;
    try {
      res = await phoenix.discord.get(`/channels/${channelId}/messages?limit=1&around=${id}`);
    } catch (e) {
      last = e;
      continue;
    }
    if (res.status === 429) {
      // Honor retry_after for every lookup, not just this one.
      let seconds = 1;
      try {
        seconds = Number(res.json()?.retry_after) || 1;
      } catch {}
      blockedUntil = Date.now() + Math.ceil(seconds * 1000) + 100;
      last = new Error("status 429");
      continue;
    }
    if (res.status === 404 || res.status === 403) {
      remember(id, null);
      return null;
    }
    if (res.status >= 500) {
      last = new Error(`status ${res.status}`);
      continue;
    }
    if (!res.ok) throw new Error(`status ${res.status}`);
    const list = res.json();
    const found = Array.isArray(list) ? list.find((x) => x && String(x.id) === id) : null;
    remember(id, found ?? null);
    return found ?? null;
  }
  throw last;
}
/// The original message, or null when Discord no longer has it. A single-message GET is bot-only,
/// so this asks for the one message around its id, which user accounts may do. Rejects on a
/// failed request so the result is not cached as "deleted".
function lookup(channelId, id) {
  if (cache.has(id)) return Promise.resolve(cache.get(id));
  const failed = failures.get(id);
  if (failed && Date.now() - failed < FAIL_TTL_MS) return Promise.reject(new Error("recent failure"));
  let job = pending.get(id);
  if (!job) {
    own.set(channelId, (own.get(channelId) ?? 0) + 1);
    job = limited(() => fetchAround(channelId, id))
      .catch((e) => {
        if (failures.size >= CACHE_MAX) failures.delete(failures.keys().next().value);
        failures.set(id, Date.now());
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

/// Fills `referenced_message` on every reply in `list` that lacks it. Returns whether any changed.
async function fillAll(list) {
  let changed = false;
  await Promise.all(
    list.filter(needsFix).map(async (m) => {
      const ref = m.message_reference;
      try {
        const found = await lookup(ref.channel_id ?? m.channel_id, ref.message_id);
        if (found) {
          m.referenced_message = found;
          changed = true;
        }
      } catch (e) {
        phoenix.log.warn("valid-reply: " + L("mesaj çekilemedi", "could not fetch message"), e);
      }
    })
  );
  return changed;
}

/// History, jumps and searches, which is how replies to old messages reach the client. The reply
/// is held up to the runtime's 4s limit, after which the original body is used.
try {
  phoenix.discord.onResponse({ method: "GET", pathIncludes: "/messages" }, async (res) => {
    // Our own lookups come back through this hook; they never hold replies worth fixing.
    if (res.status !== 200 || res.path.includes("limit=1&around=")) return;
    const body = res.json();
    if (!Array.isArray(body) || !body.some(needsFix)) return;
    const channel = /\/channels\/(\d+)\/messages/.exec(res.path)?.[1];
    if (channel && own.has(channel) && body.length <= 1) return;
    // Nothing filled: return nothing so the original reply is not re-serialized.
    if (await fillAll(body)) return { body };
    return undefined;
  });
} catch (e) {
  phoenix.log.warn("valid-reply: " + L("yanıtlar izlenemedi", "could not watch responses"), e);
}

/// Message id -> newest copy of a live reply whose original is still being fetched. Edits replace
/// it and deletes drop it, so the delayed update can't revert an edit or resurrect a message.
const tracked = new Map();
phoenix.on(phoenix.gateway.messageUpdate, (m) => {
  const key = m?.id == null ? null : String(m.id);
  if (key && tracked.has(key)) tracked.set(key, { ...m });
});
phoenix.on(phoenix.gateway.messageDelete, (d) => {
  if (d?.id != null) tracked.delete(String(d.id));
});
if (phoenix.gateway.messageDeleteBulk) {
  phoenix.on(phoenix.gateway.messageDeleteBulk, (d) => {
    for (const id of d?.ids ?? []) tracked.delete(String(id));
  });
}

/// A reply that arrives live. The gateway hook can't wait for a request, so the original is added
/// to the stored message once it is here.
phoenix.on(phoenix.gateway.messageCreate, (m) => {
  if (!needsFix(m)) return;
  const ref = m.message_reference;
  const id = ref.message_id;
  // Phoenix's MESSAGE_UPDATE replaces the whole message, so send the full one back.
  const key = String(m.id);
  tracked.set(key, { ...m });
  lookup(ref.channel_id ?? m.channel_id, id)
    .then((found) => {
      // Deleted meanwhile: nothing to send. Edited meanwhile: use the newest copy.
      const full = tracked.get(key);
      tracked.delete(key);
      if (!full) return;
      // Found: show it. Gone (null): clear the field so Phoenix settles on "deleted".
      full.referenced_message = found ?? null;
      phoenix.enqueue(phoenix.gateway.messageUpdate, full);
    })
    .catch((e) => {
      tracked.delete(key);
      throw e;
    })
    .catch((e) => phoenix.log.warn("valid-reply: " + L("mesaj çekilemedi", "could not fetch message"), e));
});

phoenix.onUnload(() => {
  cache.clear();
  pending.clear();
  tracked.clear();
  failures.clear();
});
