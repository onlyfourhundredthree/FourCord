// @description Silinen ve düzenlenen mesajları kaydeder; hepsi eklentinin ayarlarından veya gelen kutusundaki düğmeden görülebilir.
// @version 1.5.2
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
      w: guild ? `${chan} · ${guild}` : chan,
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
  const me = phoenix.currentUserId();
  openWeb({
    title: "Mesaj Kaydedici",
    logo: "chat",
    generated: Date.now(),
    account: me ? `Hesap ${me}` : undefined,
    usersLabel: "Kullanıcılar",
    eventsLabel: "Olaylar",
    channelsLabel: "Kanal",
    types: [
      { k: "del", label: "Silindi", stat: "Silinen mesaj", color: "#f23f43" },
      { k: "edit", label: "Düzenlendi", stat: "Düzenlenen mesaj", color: "#f0b232" },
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
