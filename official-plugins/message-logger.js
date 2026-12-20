// @description Silinen ve düzenlenen mesajları kaydeder; hepsi eklentinin ayarlarından veya gelen kutusundaki düğmeden görülebilir.
// @version 1.4.0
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
/// Message id -> { channel, guild, deleted?, edits?: [{ t, c }], unlogged?, attachments?: [{ id, filename }] }.
const log = new Map();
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
  }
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
          { label: L("Kaydı Temizle", "Clear Log"), danger: true },
        ],
      });
      if (picked === 0) await showHistory();
      else if (picked === 1) await clearAll();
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
