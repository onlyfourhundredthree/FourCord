// @description Silinen ve düzenlenen mesajları kaydeder; hepsi eklentinin ayarlarından veya gelen kutusundaki düğmeden görülebilir.
// @version 1.5.1
// @author 1078973188718993418
// @platform desktop
// @permissions gateway discord-read

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's "Delete Style" has two choices; here a deleted message always gets the red
// overlay, since the red text style could not color every part of a message the same way.
const settings = phoenix.settings.define({
  // The log also opens from the inbox button; these put it where the plugin's settings are.
  showLog: {
    type: "button",
    title: L("Kaydı Göster", "Show Log"),
    description: L(
      "Kaydedilen silinen ve düzenlenen mesajları aç",
      "Open the logged deleted and edited messages",
    ),
    onPress() {
      showHistory().catch((e) => phoenix.log.warn("message-logger: kayıt gösterilemedi", e));
    },
  },
  openWeb: {
    type: "button",
    title: L("Web'de aç", "Open in Browser"),
    description: L(
      "Kaydı tarayıcıda şık bir sayfa olarak aç",
      "Open the log in the browser as a page",
    ),
    onPress() {
      openWebLog().catch((e) => phoenix.log.warn("message-logger: web sayfası açılamadı", e));
    },
  },
  clearLog: {
    type: "button",
    title: L("Kaydı Temizle", "Clear Log"),
    description: L("Kaydedilen bütün mesajları sil", "Delete every logged message"),
    onPress() {
      clearAll().catch((e) => phoenix.log.warn("message-logger: kayıt temizlenemedi", e));
    },
  },
  logDeletes: {
    type: "switch",
    title: L("Silinenleri Kaydet", "Log Deletes"),
    description: L("Silinen mesajlar kaydedilsin mi", "Whether to log deleted messages"),
    default: true,
  },
  collapseDeleted: {
    type: "switch",
    title: L("Silinenleri Daralt", "Collapse Deleted"),
    description: L(
      "Silinen mesajlar, engellenen mesajlara benzer şekilde daraltılsın mı",
      "Whether to collapse deleted messages, similar to blocked messages",
    ),
    default: false,
    onChange: () => accessory.update(),
  },
  logEdits: {
    type: "switch",
    title: L("Düzenlemeleri Kaydet", "Log Edits"),
    description: L("Düzenlenen mesajlar kaydedilsin mi", "Whether to log edited messages"),
    default: true,
  },
  logDeletedAttachments: {
    type: "switch",
    title: L("Silinen Ekleri Kaydet", "Log Deleted Attachments"),
    description: L("Silinen ekler kaydedilsin mi", "Whether to log deleted attachments"),
    default: true,
  },
  inlineEdits: {
    type: "switch",
    title: L("Satır İçi Düzenlemeler", "Inline Edits"),
    description: L(
      "Düzenleme geçmişi mesaj içeriğinin parçası olarak gösterilsin mi",
      "Whether to display edit history as part of message content",
    ),
    default: true,
    onChange: () => accessory.update(),
  },
  ignoreBots: {
    type: "switch",
    title: L("Botları Yoksay", "Ignore Bots"),
    description: L("Botların mesajları yoksayılsın mı", "Whether to ignore messages by bots"),
    default: true,
  },
  ignoreSelf: {
    type: "switch",
    title: L("Kendini Yoksay", "Ignore Self"),
    description: L("Kendi mesajların yoksayılsın mı", "Whether to ignore messages by yourself"),
    default: false,
  },
  ignoreUsers: {
    type: "text",
    multiline: true,
    title: L("Kullanıcıları Yoksay", "Ignore Users"),
    description: L(
      "Yoksayılacak kullanıcı ID'leri, virgülle ayrılmış",
      "Comma-separated list of user IDs to ignore",
    ),
    default: "",
  },
  ignoreChannels: {
    type: "text",
    multiline: true,
    title: L("Kanalları Yoksay", "Ignore Channels"),
    description: L(
      "Yoksayılacak kanal ID'leri, virgülle ayrılmış",
      "Comma-separated list of channel IDs to ignore",
    ),
    default: "",
  },
  ignoreGuilds: {
    type: "text",
    multiline: true,
    title: L("Sunucuları Yoksay", "Ignore Guilds"),
    description: L(
      "Yoksayılacak sunucu ID'leri, virgülle ayrılmış",
      "Comma-separated list of guild IDs to ignore",
    ),
    default: "",
  },
});

const CACHE_LIMIT = 3000;
const LOG_LIMIT = 2000;
/// Message flag for ephemeral messages, which are never logged.
const EPHEMERAL = 64;
/// Older versions and deleted attachments are drawn in Discord's muted grey.
const MUTED = 0xff949ba4;
/// Vencord's overlay style: `hsl(var(--red-430-hsl)) / 15%` behind the whole message.
const DELETED_OVERLAY = 0x26f04747;
/// The bot Vencord ignores in its support channels, and their category.
const VENBOT = "1017176847865352332";
const SUPPORT_CATEGORY = "1108135649075469144";

/// Message id -> the message as last seen, so a delete or edit can say what it was.
const cache = new Map();
/// Message id -> { channel, guild, deleted?, edits?: [{ t, c }], unlogged?, attachments?: [{ id, filename }],
/// and for the web page: au?: { id, u, g, a } author, cn? channel name, gn? guild name, att? files }.
const log = new Map();
/// Channel id -> { n: name, dm }, and guild id -> name, as read from Phoenix's cache.
const chanInfo = new Map();
const guildNames = new Map();
/// Messages whose deleted highlight the user toggled off. Memory only.
const hidden = new Set();
/// Messages being cleared, so our own delete hook lets theirs through.
const clearing = new Set();
/// Channel id -> its parent's id (a thread's channel), filled from Phoenix's cache.
const parents = new Map();

let me = phoenix.currentUserId();

try {
  const saved = phoenix.storage.get("log");
  if (Array.isArray(saved)) {
    for (const item of saved) {
      if (Array.isArray(item) && item[0] && item[1]) log.set(item[0], item[1]);
    }
  }
} catch (e) {
  phoenix.log.warn("message-logger: kayıt okunamadı", e);
}

function save() {
  while (log.size > LOG_LIMIT) log.delete(log.keys().next().value);
  phoenix.storage.set("log", [...log]);
}

function remember(message) {
  if (!message?.id) return;
  cache.delete(message.id);
  cache.set(message.id, message);
  while (cache.size > CACHE_LIMIT) cache.delete(cache.keys().next().value);
  noteChannel(message.channel_id);
  noteGuild(message.guild_id);
}

/// Reads a channel's parent once, so messages in a thread follow the parent's ignore entry.
function noteChannel(channelId) {
  if (!channelId || parents.has(channelId)) return;
  parents.set(channelId, null);
  const sql = phoenix.stores?.sql;
  if (!sql) return;
  sql("SELECT v FROM channels WHERE k LIKE ? LIMIT 1", "%:" + String(channelId).padStart(20, "0"))
    .then((rows) => {
      let v = rows?.[0]?.v;
      if (typeof v === "string") v = JSON.parse(v);
      if (v?.parent_id) parents.set(channelId, String(v.parent_id));
      if (v?.name) chanInfo.set(channelId, { n: String(v.name) });
      else if (v?.type === 1) chanInfo.set(channelId, { dm: true });
    })
    .catch(() => {});
}

/// Reads a guild's name once, for the web page. The table layout is unverified (like `channels`): a miss is fine.
function noteGuild(guildId) {
  if (!guildId || guildNames.has(guildId)) return;
  guildNames.set(guildId, null);
  const sql = phoenix.stores?.sql;
  if (!sql) return;
  sql("SELECT v FROM guilds WHERE k LIKE ? LIMIT 1", "%:" + String(guildId).padStart(20, "0"))
    .then((rows) => {
      let v = rows?.[0]?.v;
      if (typeof v === "string") v = JSON.parse(v);
      const name = v?.name ?? v?.properties?.name;
      if (name) guildNames.set(guildId, String(name));
    })
    .catch(() => {});
}

/// A comma, space or line separated setting as a set of ids.
function ids(text) {
  return new Set(String(text ?? "").split(/[\s,]+/).filter(Boolean));
}

function shouldIgnore(message, isEdit, guildId) {
  try {
    if (settings.ignoreBots && message.author?.bot) return true;
    if (settings.ignoreSelf && message.author?.id === me) return true;
    if (message.author?.id && ids(settings.ignoreUsers).has(message.author.id)) return true;
    const channels = ids(settings.ignoreChannels);
    if (channels.has(message.channel_id)) return true;
    const parent = parents.get(message.channel_id);
    if (parent && channels.has(parent)) return true;
    if (!isEdit && !settings.logDeletes) return true;
    if (isEdit && !settings.logEdits) return true;
    const guild = message.guild_id ?? guildId;
    if (guild && ids(settings.ignoreGuilds).has(guild)) return true;
    // Vencord ignores its own bot in the support channels.
    if (message.author?.id === VENBOT && parent === SUPPORT_CATEGORY) return true;
    return false;
  } catch {
    return false;
  }
}

function entryFor(id, channel, guild) {
  let entry = log.get(id);
  if (!entry) {
    entry = { channel };
    if (guild) entry.guild = guild;
    log.set(id, entry);
  }
  return entry;
}

/// The longest content kept for the history page, so the log file stays small.
const SAVED_TEXT = 4000;

/// "Global Name (username)", or the username alone.
function authorName(author) {
  if (!author) return "";
  const user = author.username ?? "";
  return author.global_name && author.global_name !== user ? `${author.global_name} (${user})` : user;
}

/// What the history page shows of a logged message: who wrote it, what it said and when this
/// was logged. Taken when it is logged, since the message itself can be gone by then.
function snapshot(entry, message) {
  entry.at = Date.now();
  if (!message) return;
  const name = authorName(message.author);
  if (name) entry.author = name;
  if (typeof message.content === "string") entry.content = message.content.slice(0, SAVED_TEXT);
  const sent = Date.parse(message.timestamp);
  if (!Number.isNaN(sent)) entry.sent = sent;
  if (Array.isArray(message.attachments) && message.attachments.length) {
    entry.files = message.attachments.map((a) => a.filename).filter(Boolean);
    // Links stay only as https and short enough to keep the log file small.
    const link = (u) => (typeof u === "string" && u.startsWith("https://") && u.length <= 700 ? u : undefined);
    entry.att = message.attachments.slice(0, 6).map((a) => ({
      n: a.filename,
      u: link(a.url),
      p: link(a.proxy_url),
      c: typeof a.content_type === "string" ? a.content_type.slice(0, 60) : undefined,
    }));
  }
  const au = message.author;
  if (au?.id) entry.au = { id: au.id, u: au.username, g: au.global_name || undefined, a: au.avatar || undefined };
  const info = chanInfo.get(entry.channel);
  if (info?.n) entry.cn = info.n;
  const guild = guildNames.get(entry.guild);
  if (guild) entry.gn = guild;
}

/// Decides what a delete of `id` does. True when the message is kept on screen.
function keepDeleted(id, channel, guild) {
  const message = recall(id, channel);
  // Only messages seen here can be shown again, anything else goes through.
  if (!message) return false;
  if (message.flags & EPHEMERAL || shouldIgnore(message, false, guild)) {
    log.delete(id);
    cache.delete(id);
    return false;
  }
  const entry = entryFor(id, channel ?? message.channel_id, guild ?? message.guild_id);
  entry.deleted = true;
  snapshot(entry, message);
  save();
  accessory.update(id);
  return true;
}

phoenix.hook(phoenix.gateway.messageDelete, {
  before(p) {
    // Our own clear: let Discord's client drop the message for real.
    if (clearing.delete(p.id)) return;
    if (keepDeleted(p.id, p.channel_id, p.guild_id)) return false;
  },
});

const messageDeleteBulk = phoenix.gateway.messageDeleteBulk;
if (messageDeleteBulk) {
  phoenix.hook(messageDeleteBulk, {
    before(p) {
      const remaining = p.ids.filter((id) => !keepDeleted(id, p.channel_id, p.guild_id));
      if (remaining.length === p.ids.length) return;
      if (remaining.length === 0) return false;
      return { ...p, ids: remaining };
    },
  });
}

phoenix.on(phoenix.gateway.messageCreate, (m) => remember(m));

/// Every message a REST reply carries: history and jumps (an array), a single message, a pins
/// page (`items[].message`) and a search (`messages` as hit groups).
function collect(body, out) {
  if (Array.isArray(body)) {
    for (const item of body) collect(item, out);
  } else if (body && typeof body === "object") {
    if (typeof body.id === "string" && typeof body.channel_id === "string" && "content" in body) {
      out.push(body);
    } else if (Array.isArray(body.messages)) {
      collect(body.messages, out);
    } else if (Array.isArray(body.items)) {
      for (const item of body.items) collect(item?.message, out);
    }
  }
  return out;
}

/// Messages Discord loaded over REST (history, search, jump, pins) never come through the
/// gateway, so this is where a message sent while Discord was closed gets cached. A copy
/// already held is kept, since the gateway's is newer than a reply that was in flight.
try {
  phoenix.discord.onResponse({ method: "GET", pathIncludes: "/messages" }, (res) => {
    if (res.status !== 200) return;
    try {
      for (const m of collect(res.json(), [])) if (!cache.has(m.id)) remember(m);
    } catch (e) {
      phoenix.log.warn("message-logger: yanıt okunamadı", e);
    }
  });
  phoenix.discord.onResponse({ method: "GET", pathIncludes: "/pins" }, (res) => {
    if (res.status !== 200) return;
    try {
      for (const m of collect(res.json(), [])) if (!cache.has(m.id)) remember(m);
    } catch {}
  });
} catch (e) {
  phoenix.log.warn("message-logger: geçmiş yanıtları izlenemedi", e);
}

/// Ids as strings, whichever way Phoenix's own copy of a message writes them.
function normalize(m) {
  for (const key of ["id", "channel_id", "guild_id"]) if (m[key] != null) m[key] = String(m[key]);
  if (m.author?.id != null) m.author.id = String(m.author.id);
  return m;
}

/// The message as last seen, asking Phoenix for it when this plugin never saw it: one sent while
/// Discord was closed, or loaded as history without a gateway event. `stores.message` answers at
/// once, from the live chat row or Phoenix's cache, because a delete hook can't wait.
function recall(id, channel) {
  const seen = cache.get(id);
  if (seen) return seen;
  try {
    const found = phoenix.stores?.message?.(channel ?? null, id);
    if (found && String(found.id) === id) {
      const message = normalize(found);
      remember(message);
      return message;
    }
  } catch (e) {
    phoenix.log.warn("message-logger: mesaj okunamadı", e);
  }
  return undefined;
}
phoenix.hook(phoenix.gateway.messageUpdate, {
  before(p) {
    const old = recall(p.id, p.channel_id);
    let changed = false;
    if (
      old &&
      !(old.flags & EPHEMERAL) &&
      !shouldIgnore({ ...p, author: p.author ?? old.author, channel_id: p.channel_id ?? old.channel_id }, true, old.guild_id)
    ) {
      const channel = p.channel_id ?? old.channel_id;
      const guild = p.guild_id ?? old.guild_id;
      let logChanged = false;

      // Attachments that vanished from the message stay on it, and are listed.
      if (settings.logDeletedAttachments && Array.isArray(old.attachments) && old.attachments.length) {
        const next = Array.isArray(p.attachments) ? p.attachments : [];
        const present = new Set(next.map((a) => a.id));
        const removed = old.attachments.filter((a) => !present.has(a.id));
        if (removed.length) {
          const entry = entryFor(p.id, channel, guild);
          entry.attachments = [
            ...(entry.attachments ?? []),
            ...removed.map((a) => ({ id: a.id, filename: a.filename })),
          ];
          p.attachments = [...removed, ...next];
          changed = true;
          logChanged = true;
        }
      }

      if (p.edited_timestamp && typeof p.content === "string" && p.content !== old.content) {
        const entry = entryFor(p.id, channel, guild);
        // The message was edited before we saw it, so its first version is lost.
        if (!entry.edits?.length) {
          if (old.edited_timestamp) entry.unlogged = true;
          // Vencord's `firstEditTimestamp`: when the first version we hold was written.
          const first = Date.parse(old.edited_timestamp || old.timestamp);
          if (!Number.isNaN(first)) entry.first = first;
        }
        (entry.edits ??= []).push({ t: Date.parse(p.edited_timestamp), c: old.content });
        logChanged = true;
      }
      if (logChanged) {
        snapshot(log.get(p.id), { ...old, ...p, author: p.author ?? old.author });
        save();
      }
    }
    remember({ ...(old ?? {}), ...p });
    if (changed) return p;
  },
  after(p) {
    if (log.has(p.id)) accessory.update(p.id);
  },
});

phoenix.on(phoenix.gateway.ready, (ready) => {
  me = ready.user?.id ?? me;
});
phoenix.onAccountSwitch((id) => {
  me = id;
});

const fmtTime = (ms) => {
  const d = new Date(ms);
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
};

/// What Discord shows is remembered, unless a newer copy is already held.
function note(ctx) {
  if (ctx.message && !cache.has(ctx.messageId)) remember(ctx.message);
  else if (!ctx.message) recall(ctx.messageId, ctx.channelId);
  return log.get(ctx.messageId);
}

/// Vencord renders the older versions inside the message, before its current content (`above`),
/// and styles a deleted message through its CSS: here always its overlay style, a red background
/// behind the whole row (`background`). `collapse` folds a
/// deleted message into one line like a blocked one, until it is pressed.
const main = phoenix.ui.addMessageAccessory({
  placement: "content",
  render(ctx) {
    const entry = note(ctx);
    if (!entry) return null;

    const lines = [];
    if (settings.inlineEdits) {
      for (const edit of entry.edits ?? []) {
        lines.push(`${edit.c} <t:${Math.floor(edit.t / 1000)}:t> ${L("(düzenlendi)", "(edited)")}`);
      }
    }

    const shown = entry.deleted && !hidden.has(ctx.messageId);
    const folded = entry.deleted && settings.collapseDeleted;
    if (!lines.length && !shown && !folded) return null;
    const result = { text: lines.join("\n"), markup: true, color: MUTED, above: true };
    if (shown) result.background = DELETED_OVERLAY;
    if (folded) {
      result.collapse = L("1 silinmiş mesaj", "1 deleted message");
      result.collapseOpen = L("Silinen mesajı gizle", "Hide deleted message");
    }
    return result;
  },
});

/// Attachments that vanished from a message. Vencord draws them greyed out where they were; Phoenix
/// has no way to reach an attachment's element, so they stay on the message (below) and are named
/// under it. Shown whether or not inline edits are, like Vencord's `logDeletedAttachments`.
const files = phoenix.ui.addMessageAccessory({
  placement: "content",
  render(ctx) {
    const entry = note(ctx);
    if (!entry?.attachments?.length) return null;
    const text = entry.attachments
      .map((file) => `*${L("Silinen ek", "Deleted attachment")}: ${file.filename}*`)
      .join("\n");
    return { text, markup: true, color: MUTED };
  },
});

const accessory = {
  update(id) {
    main.update?.(id);
    files.update?.(id);
  },
};

/// Takes a message out of the log. A deleted one is really deleted now, and one that lost
/// attachments gets them back off its attachment list.
function clearHistory(id, message, batch) {
  const entry = log.get(id);
  if (!entry) return;
  if (entry.deleted) {
    clearing.add(id);
    const payload = { id, channel_id: entry.channel };
    if (entry.guild) payload.guild_id = entry.guild;
    try {
      phoenix.enqueue(phoenix.gateway.messageDelete, payload);
    } catch (e) {
      clearing.delete(id);
      phoenix.log.warn("message-logger: silme gönderilemedi", e);
    }
    cache.delete(id);
  } else if (entry.attachments?.length) {
    const full = message ?? cache.get(id);
    if (full && Array.isArray(full.attachments)) {
      const lost = new Set(entry.attachments.map((a) => a.id));
      const next = { ...full, attachments: full.attachments.filter((a) => !lost.has(a.id)) };
      try {
        phoenix.enqueue(phoenix.gateway.messageUpdate, next);
        remember(next);
      } catch (e) {
        phoenix.log.warn("message-logger: güncelleme gönderilemedi", e);
      }
    }
  }
  log.delete(id);
  hidden.delete(id);
  // Clearing many at once writes the log once, after the last.
  if (!batch) save();
  accessory.update(id);
}

phoenix.ui.addMessageAction({
  label: L("Düzenleme Geçmişi", "Message Edit History"),
  visible: (ctx) => !!log.get(ctx.messageId)?.edits?.length,
  onPress(ctx) {
    const entry = log.get(ctx.messageId);
    if (!entry?.edits?.length) return;
    const message = ctx.message ?? cache.get(ctx.messageId);
    const current = cache.get(ctx.messageId)?.content ?? ctx.message?.content ?? "";
    const stamp = Date.parse(message?.timestamp);
    // Vencord's `firstEditTimestamp`, then when each edit was made.
    const times = [entry.first ?? (Number.isNaN(stamp) ? entry.edits[0].t : stamp), ...entry.edits.map((e) => e.t)];
    const contents = [...entry.edits.map((e) => e.c), current];
    const title = L("Mesaj Düzenleme Geçmişi", "Message Edit History");
    const unlogged = L(
      "Bu düzenleme durumu kaydedilmedi, bu yüzden gösterilemiyor.",
      "This edit state was not logged so it can't be displayed.",
    );
    if (phoenix.ui.showTabs) {
      // One tab per version, the current one chosen. When the message was already edited before
      // it was logged, its sent time is a disabled tab ahead of them.
      const tabs = contents.map((text, i) => ({ label: fmtTime(times[i]), text }));
      if (entry.unlogged) {
        tabs.unshift({
          label: fmtTime(Number.isNaN(stamp) ? times[0] : stamp),
          text: "",
          disabled: true,
        });
      }
      phoenix.ui.showTabs({
        title,
        tabs,
        selected: tabs.length - 1,
        notice: entry.unlogged ? unlogged : undefined,
      });
      return;
    }
    const blocks = contents.map((c, i) => `[${fmtTime(times[i])}]\n${c}`);
    if (entry.unlogged) blocks.unshift(unlogged);
    phoenix.ui.showSheet({ title, text: blocks.join("\n\n") });
  },
});

phoenix.ui.addMessageAction({
  label: L("Silinmiş Vurgusunu Aç/Kapat", "Toggle Deleted Highlight"),
  visible: (ctx) => !!log.get(ctx.messageId)?.deleted,
  onPress(ctx) {
    if (!hidden.delete(ctx.messageId)) hidden.add(ctx.messageId);
    accessory.update(ctx.messageId);
  },
});

phoenix.ui.addMessageAction({
  label: L("Mesaj Geçmişini Temizle", "Clear Message History"),
  danger: true,
  visible(ctx) {
    const entry = log.get(ctx.messageId);
    return !!(entry && (entry.deleted || entry.edits?.length || entry.attachments?.length));
  },
  onPress: (ctx) => clearHistory(ctx.messageId, ctx.message),
});

// ---------------------------------------------------------------------------
// The whole log, from a button in the inbox's header
// ---------------------------------------------------------------------------

/// Entries the history page lists per tab, newest first.
const PAGE_ENTRIES = 300;

/// "#name" for each channel id, read from Phoenix's cache; a DM or an unknown channel gets none.
async function channelNames(channelIds) {
  const names = new Map();
  const sql = phoenix.stores?.sql;
  if (!sql) return names;
  for (const channelId of [...channelIds].slice(0, 80)) {
    try {
      const rows = await sql(
        "SELECT v FROM channels WHERE k LIKE ? LIMIT 1",
        "%:" + String(channelId).padStart(20, "0"),
      );
      let v = rows?.[0]?.v;
      if (typeof v === "string") v = JSON.parse(v);
      if (v?.name) names.set(channelId, `#${v.name}`);
      else if (v?.type === 1) names.set(channelId, L("Özel mesaj", "Direct message"));
    } catch {}
  }
  return names;
}

/// One entry's heading: when, where and who.
function heading(entry, when, names) {
  const place = names.get(entry.channel) ?? `#${entry.channel}`;
  const who = entry.author ? ` — ${entry.author}` : "";
  return `[${fmtTime(when)}] ${place}${who}`;
}

async function showHistory() {
  const entries = [...log].map(([id, entry]) => {
    // Logged by an older version, which kept no text: what this start has seen of it, if anything.
    const seen = cache.get(id);
    return {
      id,
      entry,
      content: entry.content ?? seen?.content,
      author: entry.author ?? authorName(seen?.author),
    };
  });
  const lastEdit = (e) => e.entry.edits?.[e.entry.edits.length - 1]?.t ?? 0;
  const deleted = entries
    .filter((e) => e.entry.deleted)
    .sort((a, b) => (b.entry.at ?? 0) - (a.entry.at ?? 0))
    .slice(0, PAGE_ENTRIES);
  const edited = entries
    .filter((e) => e.entry.edits?.length)
    .sort((a, b) => (b.entry.at ?? lastEdit(b)) - (a.entry.at ?? lastEdit(a)))
    .slice(0, PAGE_ENTRIES);
  const names = await channelNames(new Set([...deleted, ...edited].map((e) => e.entry.channel)));
  const missing = L("(içerik kaydedilmemiş)", "(content was not logged)");

  const deletedText = deleted
    .map(({ entry, content, author }) => {
      const lines = [heading({ ...entry, author }, entry.at ?? entry.sent ?? 0, names)];
      lines.push(content || (entry.files?.length ? "" : missing));
      if (entry.files?.length) lines.push(`${L("Ekler", "Attachments")}: ${entry.files.join(", ")}`);
      return lines.filter(Boolean).join("\n");
    })
    .join("\n\n");
  const editedText = edited
    .map(({ entry, content, author }) => {
      const lines = [heading({ ...entry, author }, lastEdit({ entry }), names)];
      for (const edit of entry.edits) lines.push(`  ${fmtTime(edit.t)}  ${edit.c}`);
      lines.push(`  → ${content ?? missing}`);
      return lines.join("\n");
    })
    .join("\n\n");

  const empty = L("Henüz kayıt yok.", "Nothing logged yet.");
  phoenix.ui.showTabs({
    title: L("Mesaj Kaydı", "Message Log"),
    tabs: [
      { label: `${L("Silinenler", "Deleted")} (${deleted.length})`, text: deletedText || empty },
      { label: `${L("Düzenlenenler", "Edited")} (${edited.length})`, text: editedText || empty },
    ],
    selected: 0,
  });
}

/// Clears every logged message, after asking.
async function clearAll() {
  const picked = await phoenix.ui.choose({
    title: L("Mesaj Kaydını Temizle", "Clear Message Log"),
    message: L(
      `Kayıttaki ${log.size} mesajın hepsi temizlensin mi? Silinen mesajlar ekrandan da kalkar.`,
      `Clear all ${log.size} logged messages? Deleted messages also leave the screen.`,
    ),
    options: [{ label: L("Temizle", "Clear"), danger: true }, L("Vazgeç", "Cancel")],
  });
  if (picked !== 0) return;
  for (const id of [...log.keys()]) clearHistory(id, undefined, true);
  save();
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

const PAGE_NAME = "message-logger";

/// Every logged message as page data: one event per delete and one per edited message.
async function openWebLog() {
  const names = await channelNames(new Set([...log.values()].map((e) => e.channel)));
  const events = [];
  for (const [id, entry] of log) {
    const seen = cache.get(id);
    const content = entry.content ?? seen?.content;
    const au = entry.au ?? (seen?.author?.id ? { id: seen.author.id, u: seen.author.username, g: seen.author.global_name, a: seen.author.avatar } : null);
    const user = au ? au.g || au.u : entry.author ?? authorName(seen?.author);
    const chan = entry.cn ? `#${entry.cn}` : names.get(entry.channel) ?? `#${entry.channel}`;
    const guild = entry.gn ?? (entry.guild ? `Sunucu ${entry.guild}` : "");
    const base = {
      u: user || "Bilinmeyen",
      id: au?.id,
      s: au?.u ? `@${au.u}` : undefined,
      a: au?.id && au.a ? `https://cdn.discordapp.com/avatars/${au.id}/${au.a}.png?size=64` : undefined,
      w: guild ? `${chan} — ${guild}` : chan,
      f: entry.att?.length ? entry.att : entry.files,
    };
    if (entry.deleted) {
      events.push({ ...base, k: "del", t: entry.at ?? entry.sent ?? 0, c: content ?? "(içerik kaydedilmemiş)" });
    }
    if (entry.edits?.length) {
      const last = entry.edits[entry.edits.length - 1].t;
      events.push({
        ...base,
        k: "edit",
        t: entry.at ?? last,
        p: entry.edits.map((e) => ({ t: e.t, c: String(e.c ?? "") })),
        c: content ?? "(içerik kaydedilmemiş)",
      });
    }
  }
  openWeb({
    title: "Mesaj Kaydı",
    generated: Date.now(),
    usersLabel: "Kullanıcılar",
    eventsLabel: "Olaylar",
    types: [
      { k: "del", label: "Silindi", color: "#f23f43" },
      { k: "edit", label: "Düzenlendi", color: "#f0b232" },
    ],
    events,
  });
}

if (phoenix.ui.addInboxButton && phoenix.ui.showTabs) {
  phoenix.ui.addInboxButton({
    label: L("Mesaj Kaydı", "Message Log"),
    // A clock turning back, for the history of messages.
    icon:
      '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24"><path fill="currentColor" d="M13 3a9 9 0 0 0-9 9H1l3.89 3.89.07.14L9 12H6c0-3.87 3.13-7 7-7s7 3.13 7 7-3.13 7-7 7c-1.93 0-3.68-.79-4.94-2.06l-1.42 1.42A8.954 8.954 0 0 0 13 21a9 9 0 0 0 0-18zm-1 5v5l4.28 2.54.72-1.21-3.5-2.08V8H12z"/></svg>',
    onPress() {
      showHistory().catch((e) => phoenix.log.warn("message-logger: kayıt gösterilemedi", e));
    },
    async onContextMenu() {
      const picked = await phoenix.ui.popupMenu?.({
        items: [
          { label: L("Kaydı Göster", "Show Log") },
          { label: L("Web'de aç", "Open in Browser") },
          { label: L("Kaydı Temizle", "Clear Log"), danger: true },
        ],
      });
      if (picked === 0) await showHistory();
      else if (picked === 1) await openWebLog();
      else if (picked === 2) await clearAll();
    },
  });
}

/// Vencord adds it to the channel, thread, DM and group DM menus. Phoenix's user menu carries no
/// channel, so only the channel menu (which also serves threads) gets it.
phoenix.ui.addMenuAction?.({
  target: "channel",
  label: L("Mesaj Kaydını Temizle", "Clear Message Log"),
  danger: true,
  visible(ctx) {
    const channel = ctx.channelId ?? ctx.id;
    for (const entry of log.values()) if (entry.channel === channel) return true;
    return false;
  },
  onPress(ctx) {
    const channel = ctx.channelId ?? ctx.id;
    const found = [...log].filter(([, entry]) => entry.channel === channel).map(([id]) => id);
    for (const id of found) clearHistory(id, undefined, true);
    save();
  },
});
