// @description Profil kartında rollerin altında üyenin sunucu izinlerini ve bunları hangi rollerin verdiğini gösterir; kişilere sağ tıklayınca "İzinleri Görüntüle" seçeneği ekler.
// @version 1.5.0
// @author 1078973188718993418
// @platform desktop
// @permissions gateway discord

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's PermissionsViewer: a member's permissions coloured by the role that
// grants them (chips under the roles in the server profile popout only), and
// a roles/users modal reachable from the popout's Details button and the
// person context menu.
// Roles, members and channels come from Discord's API; bitfields are combined here.

const settings = phoenix.settings.define({
  permissionsSortOrder: {
    type: "select",
    title: L("İzin sıralaması", "Permissions sort order"),
    description: L(
      "Rollerin hangi sırayla taranacağı: izni veren ilk rol gösterilir",
      "Order roles are scanned in: the first role granting a permission is shown",
    ),
    options: [
      { value: "Highest Role", label: L("En Yüksek Rol", "Highest Role") },
      { value: "Lowest Role", label: L("En Düşük Rol", "Lowest Role") },
    ],
    default: "Highest Role",
  },
});

// [bit, Turkish title, English title, Turkish description, English description]
const PERMS = [
  [3n, "Yönetici", "Administrator",
    "Üyelere tüm izinleri verir ve kanal kısıtlamalarını yok sayar. Bu izin tehlikelidir.",
    "Members get every permission and bypass channel restrictions. This is a dangerous permission."],
  [5n, "Sunucuyu Yönet", "Manage Server",
    "Sunucunun adını, bölgesini ve ayarlarını değiştirebilir, botları ekleyebilir.",
    "Members can change the server's name and settings, and add bots."],
  [28n, "Rolleri Yönet", "Manage Roles",
    "Kendi rolünün altındaki rolleri oluşturabilir, düzenleyebilir ve silebilir.",
    "Members can create, edit and delete roles below their own."],
  [4n, "Kanalları Yönet", "Manage Channels",
    "Kanalları ve kategorileri oluşturabilir, düzenleyebilir ve silebilir.",
    "Members can create, edit and delete channels and categories."],
  [1n, "Üyeleri At", "Kick Members",
    "Üyeleri sunucudan atabilir; atılanlar bir davetle geri katılabilir.",
    "Members can remove others from the server; they can rejoin with an invite."],
  [2n, "Üyeleri Yasakla", "Ban Members",
    "Üyeleri sunucudan kalıcı olarak yasaklayabilir.",
    "Members can permanently ban others from the server."],
  [40n, "Üyelere Zaman Aşımı Uygula", "Timeout Members",
    "Zaman aşımındaki üyeler mesaj yazamaz, tepki veremez ve seste konuşamaz.",
    "Timed-out members cannot send messages, react or speak in voice."],
  [7n, "Denetim Kaydını Gör", "View Audit Log",
    "Sunucudaki değişikliklerin geçmişini görebilir.",
    "Members can see the history of changes made in the server."],
  [19n, "Sunucu İçgörülerini Gör", "View Server Insights",
    "Sunucu İçgörüleri'ni görebilir.",
    "Members can view Server Insights."],
  [41n, "Üretici Gelir Analizini Gör", "View Creator Analytics",
    "Sunucunun gelir analizlerini görebilir.",
    "Members can view the server's monetization analytics."],
  [29n, "Webhook'ları Yönet", "Manage Webhooks",
    "Webhook'ları oluşturabilir, düzenleyebilir ve silebilir.",
    "Members can create, edit and delete webhooks."],
  [30n, "İfadeleri Yönet", "Manage Expressions",
    "Özel emojileri, çıkartmaları ve sesleri düzenleyebilir veya silebilir.",
    "Members can edit or remove custom emoji, stickers and sounds."],
  [43n, "İfade Oluştur", "Create Expressions",
    "Özel emoji, çıkartma ve ses yükleyebilir.",
    "Members can upload custom emoji, stickers and sounds."],
  [33n, "Etkinlikleri Yönet", "Manage Events",
    "Etkinlikleri oluşturabilir, düzenleyebilir ve iptal edebilir.",
    "Members can create, edit and cancel events."],
  [44n, "Etkinlik Oluştur", "Create Events",
    "Etkinlik oluşturabilir ve kendi etkinliklerini düzenleyebilir.",
    "Members can create events and edit or cancel their own."],
  [10n, "Kanalları Gör", "View Channel",
    "Kanalları görebilir; ses kanalları için ayrıca Bağlan izni gerekir.",
    "Members can view channels. Voice channels also need the Connect permission."],
  [0n, "Davet Oluştur", "Create Invite",
    "Sunucuya yeni davet bağlantıları oluşturabilir.",
    "Members can create new invite links to the server."],
  [26n, "Takma Adı Değiştir", "Change Nickname",
    "Kendi takma adını değiştirebilir.",
    "Members can change their own nickname."],
  [27n, "Takma Adları Yönet", "Manage Nicknames",
    "Diğer üyelerin takma adlarını değiştirebilir.",
    "Members can change other members' nicknames."],
  [11n, "Mesaj Gönder", "Send Messages",
    "Metin kanallarında mesaj gönderebilir.",
    "Members can send messages in text channels."],
  [38n, "Alt Kanallarda Mesaj Gönder", "Send Messages in Threads",
    "Alt kanallarda mesaj gönderebilir.",
    "Members can send messages in threads."],
  [35n, "Herkese Açık Alt Kanal Oluştur", "Create Public Threads",
    "Herkesin görebileceği alt kanallar oluşturabilir.",
    "Members can create threads anyone in the channel can see."],
  [36n, "Özel Alt Kanal Oluştur", "Create Private Threads",
    "Yalnızca davet edilenlerin görebileceği alt kanallar oluşturabilir.",
    "Members can create invite-only threads."],
  [14n, "Bağlantı Yerleştir", "Embed Links",
    "Gönderilen bağlantılar önizleme olarak gösterilir.",
    "Links sent by members show a preview embed."],
  [15n, "Dosya Ekle", "Attach Files",
    "Mesajlara dosya ve medya ekleyebilir.",
    "Members can upload files and media in messages."],
  [6n, "Tepki Ekle", "Add Reactions",
    "Mesajlara yeni emoji tepkileri ekleyebilir.",
    "Members can add new emoji reactions to messages."],
  [18n, "Harici Emoji Kullan", "Use External Emojis",
    "Başka sunuculardaki emojileri kullanabilir (Nitro gerekir).",
    "Members can use emoji from other servers (needs Nitro)."],
  [37n, "Harici Çıkartma Kullan", "Use External Stickers",
    "Başka sunuculardaki çıkartmaları kullanabilir (Nitro gerekir).",
    "Members can use stickers from other servers (needs Nitro)."],
  [17n, "@everyone ve Tüm Rolleri Etiketle", "Mention Everyone",
    "@everyone, @here ve tüm rolleri etiketleyebilir.",
    "Members can use @everyone, @here and mention all roles."],
  [13n, "Mesajları Yönet", "Manage Messages",
    "Başkalarının mesajlarını silebilir veya sabitleyebilir.",
    "Members can delete or pin messages by other members."],
  [51n, "Mesajları Sabitle", "Pin Messages",
    "Mesajları sabitleyebilir veya sabitlerini kaldırabilir.",
    "Members can pin and unpin messages."],
  [34n, "Alt Kanalları Yönet", "Manage Threads",
    "Alt kanalları yeniden adlandırabilir, silebilir, arşivleyebilir ve yavaş modu ayarlayabilir.",
    "Members can rename, delete, archive threads and set slowmode."],
  [16n, "Mesaj Geçmişini Oku", "Read Message History",
    "Kanalın eski mesajlarını okuyabilir.",
    "Members can read earlier messages in a channel."],
  [12n, "Metin Okuma Mesajı Gönder", "Send TTS Messages",
    "/tts ile mesajları sesli okutabilir.",
    "Members can send text-to-speech messages with /tts."],
  [46n, "Sesli Mesaj Gönder", "Send Voice Messages",
    "Sesli mesaj gönderebilir.",
    "Members can send voice messages."],
  [49n, "Anket Oluştur", "Create Polls",
    "Anket oluşturabilir.",
    "Members can create polls."],
  [31n, "Uygulama Komutlarını Kullan", "Use Application Commands",
    "Uygulamaların eğik çizgi komutlarını ve bağlam menülerini kullanabilir.",
    "Members can use slash commands and context menu commands of apps."],
  [50n, "Harici Uygulamaları Kullan", "Use External Apps",
    "Sunucuya eklenmemiş uygulamaların komutlarını kullanabilir.",
    "Members can use apps that are not added to the server."],
  [52n, "Yavaş Modu Atla", "Bypass Slowmode",
    "Yavaş mod kısıtlamasından etkilenmeden mesaj gönderebilir.",
    "Members can send messages without being affected by slowmode."],
  [20n, "Bağlan", "Connect",
    "Ses kanallarına katılabilir.",
    "Members can join voice channels."],
  [21n, "Konuş", "Speak",
    "Ses kanallarında konuşabilir.",
    "Members can talk in voice channels."],
  [9n, "Video / Yayın", "Video / Stream",
    "Kamera açabilir veya ekran paylaşabilir.",
    "Members can share their camera or screen."],
  [39n, "Etkinlikleri Kullan", "Use Activities",
    "Ses kanallarında etkinlikleri başlatabilir.",
    "Members can start activities in voice channels."],
  [42n, "Ses Panelini Kullan", "Use Soundboard",
    "Ses kanalında ses panelinden sesler çalabilir.",
    "Members can play sounds from the soundboard in voice."],
  [45n, "Harici Sesleri Kullan", "Use External Sounds",
    "Başka sunuculardaki sesleri kullanabilir.",
    "Members can use sounds from other servers."],
  [25n, "Ses Algılamayı Kullan", "Use Voice Activity",
    "Bas-konuş yerine ses algılamayla konuşabilir.",
    "Members can talk by voice activity instead of push-to-talk."],
  [8n, "Öncelikli Konuşmacı", "Priority Speaker",
    "Konuşurken diğer üyelerin sesi kısılır.",
    "Others' volume is lowered while the member talks."],
  [22n, "Üyeleri Sustur", "Mute Members",
    "Diğer üyeleri seste susturabilir.",
    "Members can mute others in voice channels."],
  [23n, "Üyeleri Sağır Et", "Deafen Members",
    "Diğer üyelerin sesi duymasını engelleyebilir.",
    "Members can deafen others in voice channels."],
  [24n, "Üyeleri Taşı", "Move Members",
    "Üyeleri ses kanalları arasında taşıyabilir.",
    "Members can move others between voice channels."],
  [32n, "Konuşma İsteği", "Request to Speak",
    "Sahne kanallarında konuşma isteğinde bulunabilir.",
    "Members can request to speak in stage channels."],
];
const ALL = PERMS.reduce((m, [b]) => m | (1n << b), 0n);
const ADMIN = 1n << 3n;
const ptitle = (p) => L(p[1], p[2]);
const pdesc = (p) => L(p[3], p[4]);

// Lookups only run when a profile popout or the modal is opened, and their answers are kept:
// servers and roles change rarely, a member's roles more often. A failed lookup is not repeated
// for FAIL_TTL, and callers asking at once share one request.
const TTL = 60_000;
const SERVER_TTL = 10 * 60_000;
const FAIL_TTL = 30_000;
const CACHE_MAX = 300;
const cache = new Map();
const failedAt = new Map();
const inFlight = new Map();
async function cached(key, load, ttl = TTL) {
  const hit = cache.get(key);
  if (hit && Date.now() - hit.at < ttl) return hit.value;
  const failed = failedAt.get(key);
  if (failed && Date.now() - failed.at < FAIL_TTL) throw failed.error;
  let job = inFlight.get(key);
  if (!job) {
    job = load()
      .then((value) => {
        remember(key, value);
        failedAt.delete(key);
        return value;
      })
      .catch((error) => {
        failedAt.set(key, { at: Date.now(), error });
        throw error;
      })
      .finally(() => inFlight.delete(key));
    inFlight.set(key, job);
  }
  return job;
}

function remember(key, value) {
  cache.delete(key);
  if (cache.size >= CACHE_MAX) cache.delete(cache.keys().next().value);
  cache.set(key, { at: Date.now(), value });
}

// Discord fetches the profile itself when a popout opens; its answer is kept so the section
// doesn't send the same request again. Key -> resolvers waiting for it.
const PROFILE_WAIT_MS = 1500;
const profileWaiters = new Map();
try {
  phoenix.discord.onResponse({ method: "GET", pathPrefix: "/users/", pathSuffix: "/profile" }, (res) => {
    if (res.status !== 200) return undefined;
    const user = /^\/users\/(\d+)\/profile/.exec(res.path)?.[1];
    const guild = /[?&]guild_id=(\d+)/.exec(res.path)?.[1];
    if (!user || !guild) return undefined;
    const profile = res.json();
    if (!profile) return undefined;
    const key = `m:${guild}:${user}`;
    remember(key, profile);
    for (const resolve of profileWaiters.get(key) ?? []) resolve();
    profileWaiters.delete(key);
    return undefined;
  });
} catch (e) {
  phoenix.log.warn("permissions-viewer: profiles not watched", e);
}

/// Waits up to PROFILE_WAIT_MS for Discord's own answer for `key`.
async function discordsOwn(key) {
  await Promise.race([
    new Promise((resolve) => {
      const list = profileWaiters.get(key) ?? [];
      list.push(resolve);
      profileWaiters.set(key, list);
    }),
    phoenix.sleep(PROFILE_WAIT_MS),
  ]);
  profileWaiters.delete(key);
}

async function api(path) {
  const res = await phoenix.discord.request(path);
  if (!res.ok) throw new Error(`${path}: ${res.status}`);
  return res.json();
}

const big = (v) => {
  try {
    return BigInt(v ?? 0);
  } catch {
    return 0n;
  }
};
const has = (bits, p) => (bits & (1n << p[0])) !== 0n;
const argb = (c) => (0xff000000 | c) >>> 0;
const GREEN = argb(0x23a559);
const RED = argb(0xf23f42);
const GREY = argb(0x99aab5);
const SELECTED = argb(0x404249);
const roleColor = (r) => (r?.color ? argb(r.color) : undefined);
const highest = () => settings.permissionsSortOrder !== "Lowest Role";
const sortRoles = (roles) =>
  [...roles].sort((a, b) => (highest() ? b.position - a.position : a.position - b.position));

// Phoenix's own store first: it holds every server's roles and the members it has seen, so
// the section needs no API session (which may not exist yet) and costs no request. The API is
// the fallback for what the store doesn't have.
const pad = (id) => String(id).padStart(20, "0");
async function stored(table, key) {
  const sql = phoenix.stores?.sql;
  if (!sql) return null;
  try {
    const rows = await sql(
      // The exact key first, then the shortest prefixed one, so the same row wins every time.
      `SELECT CAST(v AS TEXT) AS v FROM ${table} WHERE k = ? OR k LIKE ? ORDER BY k = ? DESC, length(k), k LIMIT 1`,
      key,
      `%:${key}`,
      key,
    );
    const v = rows?.[0]?.v;
    return typeof v === "string" ? JSON.parse(v) : v ?? null;
  } catch {
    return null;
  }
}

/// A server as { guild: { id, name, owner_id }, roles: Role[] }, from the store or the API.
const loadServer = (g) =>
  cached(`s:${g}`, async () => {
    const v = await stored("guilds", pad(g));
    const listed = v?.roles ?? v?.properties?.roles;
    const roles = Array.isArray(listed) ? listed : listed && typeof listed === "object" ? Object.values(listed) : [];
    if (roles.length) {
      const props = v.properties ?? {};
      return {
        guild: { id: String(g), name: v.name ?? props.name ?? String(g), owner_id: v.owner_id ?? props.owner_id },
        roles: roles.map((r) => ({ ...r, id: String(r.id), permissions: String(r.permissions ?? "0"), color: r.colors?.primary_color ?? r.color ?? 0 })),
      };
    }
    const [guild, apiRoles] = await Promise.all([api(`/guilds/${g}`), api(`/guilds/${g}/roles`)]);
    return { guild, roles: apiRoles };
  }, SERVER_TTL);
const loadGuild = async (g) => (await loadServer(g)).guild;
const loadRoles = async (g) => (await loadServer(g)).roles;
// `wait`: give Discord's own fetch a moment first (a popout opening fetches the profile itself;
// a right click does not, so that path asks the API at once).
const loadProfile = (g, u, wait = true) => {
  const key = `m:${g}:${u}`;
  return cached(key, async () => {
    const member = await stored("members", `${pad(g)}:${pad(u)}`);
    if (Array.isArray(member?.roles)) {
      return { user: member.user ?? { id: String(u) }, guild_member: { ...member, roles: member.roles.map(String) } };
    }
    if (wait) await discordsOwn(key);
    const own = cache.get(key);
    if (own && Date.now() - own.at < TTL) return own.value;
    return api(`/users/${u}/profile?with_mutual_guilds=false&guild_id=${g}`);
  });
};

function userName(profile, id) {
  const u = profile?.user;
  return profile?.guild_member?.nick || u?.global_name || u?.username || id;
}
const avatarUrl = (u) =>
  u?.id && u?.avatar
    ? `https://cdn.discordapp.com/avatars/${u.id}/${u.avatar}.png?size=32`
    : undefined;
const roleIconUrl = (r) =>
  r?.icon ? `https://cdn.discordapp.com/role-icons/${r.id}/${r.icon}.png?size=32` : undefined;

// Effective guild permissions for a member.
function guildPerms(guild, roles, memberRoles, userId) {
  const everyone = roles.find((r) => r.id === guild.id);
  const held = [everyone, ...memberRoles.map((id) => roles.find((r) => r.id === id))].filter(Boolean);
  const owner = guild.owner_id === userId;
  let bits = held.reduce((m, r) => m | big(r.permissions), 0n);
  const admin = owner || (bits & ADMIN) !== 0n;
  if (admin) bits = ALL;
  return { bits, held, owner, admin };
}

// ---------------------------------------------------------------- modal

// Entry: { kind: "role"|"user"|"owner"|"unknown-role"|"unknown-user", id, name,
//   color?, icon?, avatar?, allow: bigint, deny: bigint }
const roleEntry = (r, guildId) => ({
  kind: "role",
  id: r.id,
  name: r.id === guildId ? "@everyone" : r.name,
  color: roleColor(r),
  icon: roleIconUrl(r),
  allow: big(r.permissions),
  deny: ALL & ~big(r.permissions),
});

async function entriesFor(target, guildId) {
  const [guild, roles] = await Promise.all([loadGuild(guildId), loadRoles(guildId)]);
  if (target.kind === "guild") {
    return { name: guild.name, entries: sortRoles(roles).map((r) => roleEntry(r, guildId)) };
  }
  if (target.kind === "channel") {
    const channel = await cached(`c:${target.id}`, () => api(`/channels/${target.id}`));
    const ow = channel.permission_overwrites ?? [];
    // At most MAX_PROFILES profiles are fetched, PROFILE_CONCURRENCY at a time, so a channel with
    // hundreds of member overwrites cannot flood the API; the rest show as unknown users.
    const MAX_PROFILES = 50;
    const PROFILE_CONCURRENCY = 3;
    const userOw = ow.filter((o) => o.type === 1);
    const members = new Array(userOw.length);
    const unknownUser = (o) => ({ kind: "unknown-user", id: o.id, name: L("Bilinmeyen Kullanıcı", "Unknown User"), allow: big(o.allow), deny: big(o.deny) });
    let next = 0;
    const worker = async () => {
      while (next < Math.min(userOw.length, MAX_PROFILES)) {
        const i = next++;
        const o = userOw[i];
        let profile = null;
        try {
          profile = await loadProfile(guildId, o.id);
        } catch (e) {
          phoenix.log.warn("permissions-viewer: üye alınamadı", e);
        }
        members[i] = profile
          ? {
              kind: "user", id: o.id, name: userName(profile, o.id),
              avatar: avatarUrl(profile.user), allow: big(o.allow), deny: big(o.deny),
            }
          : unknownUser(o);
      }
    };
    await Promise.all(Array.from({ length: PROFILE_CONCURRENCY }, worker));
    for (let i = MAX_PROFILES; i < userOw.length; i++) members[i] = unknownUser(userOw[i]);
    const roleOw = ow.filter((o) => o.type === 0).map((o) => ({ o, r: roles.find((x) => x.id === o.id) }));
    roleOw.sort((a, b) => {
      const pa = a.r?.position ?? -1;
      const pb = b.r?.position ?? -1;
      return pb - pa;
    });
    const roleEntries = roleOw.map(({ o, r }) =>
      r
        ? { ...roleEntry(r, guildId), allow: big(o.allow), deny: big(o.deny) }
        : { kind: "unknown-role", id: o.id, name: L("Bilinmeyen Rol", "Unknown Role"), allow: big(o.allow), deny: big(o.deny) });
    return { name: `#${channel.name ?? target.id}`, entries: [...roleEntries, ...members] };
  }
  // user: a member Discord can't tell us about (left the server, no session yet) still gets
  // @everyone, the floor of what they'd have, rather than no dialog at all.
  let profile = null;
  try {
    profile = await loadProfile(guildId, target.id, target.wait ?? true);
  } catch (e) {
    phoenix.log.warn("permissions-viewer: üye alınamadı", e);
  }
  const member = profile?.guild_member;
  const { held, owner } = guildPerms(guild, roles, member?.roles ?? [], target.id);
  const entries = sortRoles(held).map((r) => roleEntry(r, guildId));
  if (owner) {
    entries.unshift({ kind: "owner", id: target.id, name: "@owner", allow: ALL, deny: 0n });
  }
  return { name: userName(profile, target.id), entries };
}

function entryRow(entry, selected, onSelect) {
  const children = [];
  if (entry.kind === "role") {
    children.push({ type: "text", text: "●", color: entry.color ?? GREY });
    if (entry.icon) children.push({ type: "image", url: entry.icon, width: 16, height: 16 });
    children.push({ type: "text", text: entry.name, color: entry.color });
  } else if (entry.kind === "owner") {
    children.push({ type: "text", text: "👑" }, { type: "text", text: entry.name });
  } else {
    if (entry.avatar) children.push({ type: "image", url: entry.avatar, width: 20, height: 20 });
    children.push({ type: "text", text: entry.name, style: entry.kind === "user" ? "body" : "muted" });
  }
  const isRole = entry.kind === "role" || entry.kind === "unknown-role";
  return {
    type: "box",
    gap: "sm",
    background: selected ? SELECTED : undefined,
    children,
    onPress: onSelect,
    onContextMenu: async () => {
      const label = isRole ? L("Rol ID'sini Kopyala", "Copy Role ID") : L("Kullanıcı ID'sini Kopyala", "Copy User ID");
      let pick = 0;
      try {
        pick = phoenix.ui.popupMenu ? await phoenix.ui.popupMenu({ items: [{ label }] }) : 0;
      } catch (e) {
        phoenix.log.warn("permissions-viewer: menü açılamadı", e);
      }
      if (pick === 0) {
        phoenix.ui.copy(entry.id);
        phoenix.ui.toast(L("Kopyalandı", "Copied"));
      }
    },
  };
}

function permRows(entry) {
  const rows = [];
  const add = (p, ok) => {
    rows.push({
      type: "column",
      gap: "none",
      children: [
        {
          type: "text",
          text: `${ok ? "✓" : "✗"} ${ptitle(p)} — ${ok ? L("İzin verildi", "Allowed") : L("Reddedildi", "Denied")}`,
          color: ok ? GREEN : RED,
        },
        { type: "text", text: pdesc(p), style: "muted" },
      ],
    });
  };
  for (const p of PERMS) if (has(entry.allow, p)) add(p, true);
  for (const p of PERMS) if (has(entry.deny, p)) add(p, false);
  return rows;
}

async function openModal(target, guildId) {
  if (!phoenix.ui.openView) {
    phoenix.ui.toast(L("Bu sürüm pencere desteklemiyor", "This build has no dialogs"));
    return;
  }
  let data;
  try {
    data = await entriesFor(target, guildId);
  } catch (e) {
    phoenix.log.warn("permissions-viewer: izinler alınamadı", e);
    phoenix.ui.toast(L("İzinler alınamadı", "Could not load permissions"));
    return;
  }
  let selected = 0;
  let handle = null;
  const root = () => {
    const entry = data.entries[selected];
    const right = entry ? permRows(entry) : [];
    return {
      type: "row",
      align: "start",
      gap: "md",
      children: [
        {
          type: "scroll",
          maxHeight: 420,
          children: [{
            type: "column",
            gap: "xs",
            children: data.entries.map((e, i) =>
              entryRow(e, i === selected, () => {
                selected = i;
                handle?.update(root());
              })),
          }],
        },
        {
          type: "scroll",
          maxHeight: 420,
          children: [{
            type: "column",
            gap: "sm",
            children: right.length
              ? right
              : [{ type: "text", style: "muted", text: L("Gösterilecek izin yok!", "No permissions to display!") }],
          }],
        },
      ],
    };
  };
  handle = phoenix.ui.openView({
    title: L(`${data.name} İzinleri`, `${data.name} Permissions`),
    size: "large",
    root: root(),
  });
}

// ---------------------------------------------------------------- popout section

// Chips under the member's roles in the server profile popout, like Vencord:
// one per permission, coloured by the first granting role in sort order. The
// runtime passes the popout's server, falling back to the open one.
async function chips(ctx) {
  const userId = ctx.userId;
  const guildId = ctx.guildId ?? here();
  if (!userId || !guildId) return null;
  const [guild, roles, profile] = await Promise.all([
    loadGuild(guildId),
    loadRoles(guildId),
    loadProfile(guildId, userId),
  ]);
  const member = profile?.guild_member;
  if (!member) return null;
  const { bits, held, owner, admin } = guildPerms(guild, roles, member.roles ?? [], userId);
  const sorted = sortRoles(held);
  const out = [];
  if (owner) out.push({ text: L("Sunucu Sahibi", "Server Owner"), color: GREEN });
  else if (admin) out.push({ text: L("Yönetici", "Administrator"), color: GREEN });
  for (const p of PERMS) {
    if (!has(bits, p)) continue;
    const by = sorted.find((r) => {
      const b = big(r.permissions);
      return has(b, p) || (b & ADMIN) !== 0n;
    });
    out.push({ text: ptitle(p), color: roleColor(by) });
  }
  return out;
}

// Folded by default like a long list should be; the last fold is remembered.
const FOLD_KEY = "sectionCollapsed";
const section = phoenix.ui.addProfileSection({
  title: L("İzinler", "Permissions"),
  collapsible: true,
  collapsed: phoenix.storage.get(FOLD_KEY) ?? true,
  onToggle(collapsed) {
    try {
      phoenix.storage.set(FOLD_KEY, collapsed);
    } catch (e) {
      phoenix.log.warn("permissions-viewer: katlama kaydedilemedi", e);
    }
  },
  async render(ctx) {
    try {
      return await chips(ctx);
    } catch (e) {
      phoenix.log.warn("permissions-viewer: izinler alınamadı", e);
      return null;
    }
  },
  action: {
    label: L("Detaylar", "Details"),
    onPress: (ctx) => {
      const g = ctx.guildId ?? here();
      if (ctx.userId && g) openModal({ kind: "user", id: ctx.userId }, g);
      else phoenix.ui.toast(L("Bu profil bir sunucuda açılmadı", "This profile wasn't opened in a server"));
    },
  },
});

// ---------------------------------------------------------------- menus

// The only other entry: "View Permissions" on a person's right click menu
// (the member list, a message's author). The menu's own server wins over the
// open one; in DMs (no server) the row is hidden.
function here() {
  try {
    return phoenix.navigation.current()?.guildId ?? null;
  } catch {
    return null;
  }
}
const removers = [section];
if (phoenix.ui.addMenuAction) {
  const menuGuild = (ctx) => ctx?.guildId ?? here();
  removers.push(
    phoenix.ui.addMenuAction({
      target: "user",
      label: L("İzinleri Görüntüle", "View Permissions"),
      visible: (ctx) => !!menuGuild(ctx),
      onPress: (ctx) => {
        const g = menuGuild(ctx);
        const id = ctx?.userId ?? ctx?.id;
        if (!g || !id) {
          phoenix.ui.toast(L("İzinler yalnızca sunucularda gösterilir", "Permissions only show in servers"));
          return;
        }
        openModal({ kind: "user", id, wait: false }, g);
      },
    }),
  );
}

phoenix.onUnload(() => {
  for (const r of removers) {
    try {
      r();
    } catch (e) {
      phoenix.log.warn("permissions-viewer: kaldırılamadı", e);
    }
  }
  cache.clear();
  failedAt.clear();
  profileWaiters.clear();
});
