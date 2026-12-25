// @description Üyenin en üst renkli rolünün rengini mümkün olan her yere ekler: mesajlardaki etiketler, tepki verenler, anket oyları ve isteğe bağlı olarak mesaj metni.
// @version 1.2.2
// @author 1078973188718993418
// @platform desktop
// @permissions gateway
// @restart

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's RoleColorEverywhere: the member's top colored role (Discord's colorString) on user
// mentions, the member list's role headers, voice users, the reactors list and poll voters,
// and optionally mixed into the message text. Nothing in DMs. A gradient (ENHANCED_ROLE_COLORS
// with a secondary color) is passed on, but the runtime draws its primary color for now.
// Mentions, reactors and voters are recolored by their element IDs (`phoenix.ui.addTextRecolor`),
// the message text through a content accessory's `textColor`.

const NOT_YET = L("Bu Discord sürümünde henüz desteklenmiyor.", "Not supported on this build yet.");

const settings = phoenix.settings.define({
  chatMentions: {
    type: "switch",
    title: L("Etiketler", "Chat mentions"),
    description:
      L(
        "Sohbetteki etiketlerde rol renklerini göster (mesaj kutusu dahil)",
        "Show role colors in chat mentions (including in the message box)",
      ) +
      " " +
      L("Mesaj kutusu: ", "Message box: ") +
      NOT_YET,
    default: true,
  },
  memberList: {
    type: "switch",
    title: L("Üye listesi", "Member list"),
    description:
      L("Üye listesinin rol başlıklarında rol renklerini göster", "Show role colors in member list role headers") +
      " " +
      NOT_YET,
    default: true,
  },
  voiceUsers: {
    type: "switch",
    title: L("Sesli kanal kullanıcıları", "Voice users"),
    description: L("Sesli sohbet kullanıcı listesinde rol renklerini göster", "Show role colors in the voice chat user list"),
    default: true,
  },
  reactorsList: {
    type: "switch",
    title: L("Tepki verenler", "Reactors list"),
    description: L("Tepki verenler listesinde rol renklerini göster", "Show role colors in the reactors list"),
    default: true,
  },
  pollResults: {
    type: "switch",
    title: L("Anket sonuçları", "Poll results"),
    description: L("Anket sonuçlarında rol renklerini göster", "Show role colors in the poll results"),
    default: true,
  },
  colorChatMessages: {
    type: "switch",
    title: L("Mesaj metnini renklendir", "Color chat messages"),
    description: L(
      "Sohbet mesajlarını yazarın rol rengine göre renklendir",
      "Color chat messages based on the author's role color",
    ),
    default: false,
  },
  // Vencord's slider: 0–100, markers every 10, sticking to them.
  messageSaturation: {
    type: "slider",
    title: L("Mesaj rengi doygunluğu", "Message saturation"),
    description: L("Mesaj renklendirmesinin yoğunluğu.", "Intensity of message coloring."),
    min: 0,
    max: 100,
    step: 10,
    markers: Array.from({ length: 11 }, (_, i) => i * 10),
    default: 30,
  },
});

const pad = (id) => String(id).padStart(20, "0");

async function sql(query, ...args) {
  try {
    return (await phoenix.stores?.sql?.(query, ...args)) ?? [];
  } catch {
    return [];
  }
}

const parse = (v) => {
  if (typeof v !== "string") return v ?? null;
  try {
    return JSON.parse(v);
  } catch {
    return null;
  }
};

// The guild shown now: its id and each user's top colored role color.
let guildId = null;
let colors = new Map(); // userId -> { primary, secondary }
let loading = null;
let again = false;

/// The member's top colored role: the highest-position role with a non-zero primary color.
function topColor(memberRoles, roles, gradients) {
  let best = null;
  for (const id of memberRoles ?? []) {
    const role = roles.get(String(id));
    if (!role || !role.primary) continue;
    if (!best || role.position > best.position) best = role;
  }
  if (!best) return null;
  return { primary: best.primary, secondary: gradients ? best.secondary : null };
}

const told = new Set(); // servers whose store contents were logged

async function loadGuild(g) {
  const [guildRow] = await sql(
    "SELECT CAST(v AS TEXT) AS v FROM guilds WHERE k = ? OR k LIKE ? ORDER BY k = ? DESC, length(k), k LIMIT 1",
    pad(g),
    `%:${pad(g)}`,
    pad(g),
  );
  const guild = parse(guildRow?.v);
  const props = guild?.properties ?? {};
  const listed = guild?.roles ?? props.roles;
  const roleList = Array.isArray(listed) ? listed : listed && typeof listed === "object" ? Object.values(listed) : [];
  const features = guild?.features ?? props.features ?? [];
  const gradients = Array.isArray(features) && features.includes("ENHANCED_ROLE_COLORS");
  const roles = new Map();
  for (const r of roleList) {
    const primary = r.colors?.primary_color ?? r.color ?? 0;
    roles.set(String(r.id), { position: r.position ?? 0, primary, secondary: r.colors?.secondary_color || null });
  }
  const next = new Map();
  const rows = await sql("SELECT k, CAST(v AS TEXT) AS v FROM members WHERE k LIKE ?", `%${pad(g)}:%`);
  for (const row of rows) {
    const member = parse(row.v);
    const user = member?.user?.id ?? /(\d+)$/.exec(String(row.k))?.[1];
    if (!/^\d+$/.test(String(user ?? ""))) continue;
    const color = topColor(member?.roles, roles, gradients);
    if (color) next.set(String(BigInt(user)), color);
  }
  // Once per server: what the store held, for when nothing gets colored.
  if (!told.has(g)) {
    told.add(g);
    // A warning when nothing got a color, so it reaches fourcord.log.
    (next.size ? phoenix.log?.info : phoenix.log?.warn)?.(
      `server ${g}: guild row ${guildRow ? "found" : "missing"}, ${roles.size} roles, ${rows.length} members stored, ${next.size} with a role color`,
    );
  }
  return next;
}

/// Reloads the current guild's colors, once at a time; a request meanwhile reloads again after.
async function refresh() {
  if (loading) {
    again = true;
    return loading;
  }
  loading = (async () => {
    do {
      again = false;
      const g = phoenix.navigation?.current?.()?.guildId ?? null;
      const next = g ? await loadGuild(g) : new Map();
      const changed = g !== guildId || next.size !== colors.size || [...next].some(([u, c]) => {
        const old = colors.get(u);
        return !old || old.primary !== c.primary || old.secondary !== c.secondary;
      });
      guildId = g;
      colors = next;
      if (changed) publish();
    } while (again);
  })().finally(() => {
    loading = null;
  });
  return loading;
}

// QuickJS has no timers: `phoenix.sleep` stands in for them.
let alive = true;
let soon = false;
async function refreshSoon() {
  if (soon) return;
  soon = true;
  await phoenix.sleep(1000);
  soon = false;
  if (alive) refresh();
}

// Each surface found by its element ID; the number ending the ID is the user's.
const recolors = [];
const addRecolor = phoenix.ui.addTextRecolor;
if (addRecolor) {
  // The `user-mention:<id>` pill. Its icons are never recolored, only text.
  if (settings.chatMentions) recolors.push(addRecolor({ match: { prefix: "user-mention:" }, id: "suffix", inner: "any" }));
  // A reactor row is `reactor-…-<id>`; only its name, not the username under it.
  if (settings.reactorsList) {
    recolors.push(addRecolor({ match: { prefix: "reactor-" }, id: "suffix", inner: { exact: "reactor-name" } }));
  }
  if (settings.pollResults) recolors.push(addRecolor({ match: { prefix: "voter-" }, id: "suffix", inner: "any" }));
  // Voice users under a voice channel: the runtime asks for `voice-user:<id>` while it draws each name.
  if (settings.voiceUsers) recolors.push(addRecolor({ match: { prefix: "voice-user:" }, id: "suffix", inner: "any" }));
}

let accessory = null;

function table() {
  const out = {};
  for (const [user, color] of colors) out[user] = color;
  return out;
}

function publish() {
  const t = table();
  for (const recolor of recolors) recolor.set(t);
  accessory?.update?.();
}

// A number now, or the string a select of the same key saved before 1.2.0.
const saturation = () => {
  const n = Number(settings.messageSaturation);
  return Number.isFinite(n) ? Math.min(100, Math.max(0, Math.round(n / 10) * 10)) : 30;
};

if (settings.colorChatMessages && saturation() > 0) {
  accessory = phoenix.ui.addMessageAccessory({
    placement: "content",
    render(ctx) {
      const author = ctx.message?.author?.id;
      const color = author && guildId ? colors.get(String(author)) : null;
      if (!color) return null;
      // color-mix(in oklab, role X%, text): X% of 255 as the alpha share.
      const share = Math.round((saturation() * 255) / 100);
      return { textColor: ((share << 24) | (color.primary & 0xffffff)) >>> 0, textColorMix: "oklab" };
    },
  });
}

if (recolors.length || accessory) {
  phoenix.navigation?.onChannelSelect?.((location) => {
    if ((location?.guildId ?? null) !== guildId) refresh();
  });
  for (const event of [
    "guildCreate",
    "guildUpdate",
    "guildMemberAdd",
    "guildMemberUpdate",
    "guildMembersChunk",
    "guildMemberListUpdate",
    "guildRoleCreate",
    "guildRoleUpdate",
    "guildRoleDelete",
  ]) {
    const sig = phoenix.gateway?.[event];
    if (!sig) continue;
    phoenix.on(sig, (payload) => {
      const g = payload?.guild_id ?? payload?.id ?? null;
      if (g && String(g) === guildId) refreshSoon();
    });
  }
  // Phoenix's store fills in members as they are seen; pick those up now and then.
  (async () => {
    await refresh();
    while (alive) {
      await phoenix.sleep(60000);
      if (alive && guildId) await refresh();
    }
  })();
}

phoenix.onUnload(() => {
  alive = false;
  for (const recolor of recolors) recolor.remove();
});
