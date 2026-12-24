// @description Kullanıcıların hangi platformdan (masaüstü, mobil, web...) bağlı olduğunu gösterir.
// @version 1.5.2
// @author 1078973188718993418
// @platform desktop
// @permissions gateway

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Where each indicator draws. Vencord asks for a restart when one changes, here the
// registered decorations read the switches when they draw and are redrawn on change.
// Vencord's `colorMobileIndicator` patches the avatar's status mask, which FourCord has no
// hook for (Phoenix draws the status dot natively), so that option is not offered.
const settings = phoenix.settings.define({
  list: {
    type: "switch",
    title: L("Üye Listesinde", "In the Member List"),
    description: L(
      "Üye listesinde ve DM listesinde platform göstergelerini göster",
      "Show indicators in the member list and the DM list",
    ),
    default: true,
    onChange: () => redraw(),
  },
  badges: {
    type: "switch",
    title: L("Profillerde Rozet Olarak", "In User Profiles, as Badges"),
    description: L(
      "Kullanıcı profillerinde platform göstergelerini rozet olarak göster",
      "Show indicators in user profiles, as badges",
    ),
    default: true,
    onChange: () => {
      badgeRow?.update?.();
      syncBadges(null, true);
    },
  },
  messages: {
    type: "switch",
    title: L("Mesajlarda", "Inside Messages"),
    description: L(
      "Mesajlarda yazarın adının yanında platform göstergelerini göster",
      "Show indicators next to the author's name inside messages",
    ),
    default: true,
    onChange: () => redraw(),
  },
});

// Same shapes as Vencord's icons, filled with the status color by the runtime.
const svg = (path, viewBox = "0 0 24 24") =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${viewBox}"><path d="${path}"/></svg>`;

const PLATFORMS = {
  desktop: {
    tr: "Masaüstü",
    en: "Desktop",
    short: "PC",
    icon: svg(
      "M4 2.5c-1.103 0-2 .897-2 2v11c0 1.104.897 2 2 2h7v2H7v2h10v-2h-4v-2h7c1.103 0 2-.896 2-2v-11c0-1.103-.897-2-2-2H4Zm16 2v9H4v-9h16Z",
    ),
  },
  web: {
    tr: "Web",
    en: "Web",
    short: "Web",
    icon: svg(
      "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2Zm-1 17.93c-3.95-.49-7-3.85-7-7.93 0-.62.08-1.21.21-1.79L9 15v1c0 1.1.9 2 2 2v1.93Zm6.9-2.54c-.26-.81-1-1.39-1.9-1.39h-1v-3c0-.55-.45-1-1-1H8v-2h2c.55 0 1-.45 1-1V7h2c1.1 0 2-.9 2-2v-.41c2.93 1.19 5 4.06 5 7.41 0 2.08-.8 3.97-2.1 5.39Z",
    ),
  },
  mobile: {
    tr: "Mobil",
    en: "Mobile",
    short: L("Mobil", "Mobile"),
    icon: svg(
      "M 187 0 L 813 0 C 916.277 0 1000 83.723 1000 187 L 1000 1313 C 1000 1416.277 916.277 1500 813 1500 L 187 1500 C 83.723 1500 0 1416.277 0 1313 L 0 187 C 0 83.723 83.723 0 187 0 Z M 125 1000 L 875 1000 L 875 250 L 125 250 Z M 500 1125 C 430.964 1125 375 1180.964 375 1250 C 375 1319.036 430.964 1375 500 1375 C 569.036 1375 625 1319.036 625 1250 C 625 1180.964 569.036 1125 500 1125 Z",
      // Square, so it draws in the same box as the 24x24 icons, the phone about as tall as
      // the monitor with little room beside it.
      "-325 -75 1650 1650",
    ),
  },
  embedded: {
    tr: "Gömülü (Konsol veya Oyun)",
    en: "Embedded (Console or Game)",
    short: L("Konsol", "Console"),
    icon: svg(
      "M3.06 20.4q-1.53 0-2.37-1.065T.06 16.74l1.26-9q.27-1.8 1.605-2.97T6.06 3.6h11.88q1.8 0 3.135 1.17t1.605 2.97l1.26 9q.21 1.53-.63 2.595T20.94 20.4q-.63 0-1.17-.225T18.78 19.5l-2.7-2.7H7.92l-2.7 2.7q-.45.45-.99.675t-1.17.225Zm14.94-7.2q.51 0 .855-.345T19.2 12q0-.51-.345-.855T18 10.8q-.51 0-.855.345T16.8 12q0 .51.345 .855T18 13.2Zm-2.4-3.6q.51 0 .855-.345T16.8 8.4q0-.51-.345-.855T15.6 7.2q-.51 0-.855.345T14.4 8.4q0 .51.345 .855T15.6 9.6ZM6.9 13.2h1.8v-2.1h2.1v-1.8h-2.1v-2.1h-1.8v2.1h-2.1v1.8h2.1v2.1Z",
    ),
  },
  vr: {
    tr: "VR",
    en: "VR",
    short: "VR",
    icon: svg(
      "M8.46 8.64a1 1 0 0 1 1 1c0 .44-.3.8-.72.92l-.11.07c-.08.06-.2.19-.2.41a.99.99 0 0 1-.98.86h-.06a1 1 0 0 1-.94-1.05l.02-.32c.05-1.06.92-1.9 1.99-1.9ZM15.55 5a5.5 5.5 0 0 1 5.15 3.67h.3a2 2 0 0 1 2 2v3.18a2 2 0 0 1-2 1.99h-.2A4.54 4.54 0 0 1 16.55 19a4.45 4.45 0 0 1-3.6-1.83 1.2 1.2 0 0 0-1.9 0 4.44 4.44 0 0 1-3.9 1.82 4.54 4.54 0 0 1-3.94-3.15H3a2 2 0 0 1-2-2v-3.18c0-1.1.9-1.99 2-1.99h.3A5.5 5.5 0 0 1 8.46 5h7.09Zm-7.1 2C6.6 7 5.06 8.5 4.97 10.41l-.02.66v3.18c0 1.43 1.05 2.66 2.34 2.74.85.06 1.63-.32 2.14-1.01a3.2 3.2 0 0 1 2.57-1.3c1 0 1.97.48 2.57 1.3.5.69 1.3 1.08 2.14 1.01 1.3-.08 2.34-1.31 2.34-2.74l-.02-3.84a3.54 3.54 0 0 0-3.49-3.43H8.45Z",
      "0 4 24 16",
    ),
  },
};

// Discord's status colors (32-bit ARGB), what Vencord's useStatusFillColor returns.
const STATUS_COLORS = {
  online: 0xff23a55a,
  idle: 0xfff0b232,
  dnd: 0xfff23f43,
  streaming: 0xff593695,
};
const OFFLINE_COLOR = 0xff80848e;

const STATUS_NAMES = {
  online: L("Çevrimiçi", "Online"),
  idle: L("Boşta", "Idle"),
  dnd: L("Rahatsız Etmeyin", "Do Not Disturb"),
  streaming: L("Yayında", "Streaming"),
  offline: L("Çevrimdışı", "Offline"),
  invisible: L("Çevrimdışı", "Offline"),
};

const colorOf = (status) => STATUS_COLORS[status] ?? OFFLINE_COLOR;
const statusName = (status) => STATUS_NAMES[status] ?? String(status);

const capitalize = (text) => (text ? text.charAt(0).toUpperCase() + text.slice(1) : text);

/// What Vencord's tooltip says: a known name, else the platform with a capital.
function platformName(platform) {
  const known = PLATFORMS[platform];
  return known ? L(known.tr, known.en) : capitalize(String(platform));
}

/// A platform's icon, falling back to the desktop one like Vencord does.
const iconOf = (platform) => (PLATFORMS[platform] ?? PLATFORMS.desktop).icon;
const shortOf = (platform) => PLATFORMS[platform]?.short ?? capitalize(String(platform));

// Client statuses by user id, from presences. Own sessions are kept apart by account,
// because Discord lists them in the session list only.
const presences = new Map();
const sessions = new Map();
/// Bot accounts seen in gateway payloads. Vencord shows no indicators for bots.
const bots = new Set();

/// Notes the bots among users, or members and presences carrying a `user`.
function noteBots(list) {
  if (!Array.isArray(list)) return;
  for (const entry of list) {
    const user = entry?.user ?? entry;
    if (user?.bot === true && typeof user.id === "string") bots.add(user.id);
  }
}
/// Users whose platforms changed since their badges were last set.
const dirty = new Set();

const signature = (map) => (map ? JSON.stringify(Object.entries(map)) : "");

/// The `client_status` object as a plain {platform: status} map, or null when empty.
function cleanStatus(raw) {
  if (!raw || typeof raw !== "object") return null;
  const out = {};
  for (const [platform, status] of Object.entries(raw)) {
    if (typeof status === "string" && platform !== "unknown") out[platform] = status;
  }
  return Object.keys(out).length ? out : null;
}

/// Takes one presence (a gateway `PRESENCE_UPDATE` or a list entry) in. Returns the
/// user id when their platforms changed.
function ingestPresence(presence) {
  if (!presence || typeof presence !== "object") return null;
  const id = presence.user?.id ?? presence.user_id;
  if (typeof id !== "string") return null;
  if (presence.user?.bot === true) bots.add(id);
  const offline = presence.status === "offline" || presence.status === "invisible";
  let next = null;
  if (!offline && presence.client_status !== undefined) next = cleanStatus(presence.client_status);
  else if (!offline) return null;
  const before = signature(presences.get(id));
  if (next) presences.set(id, next);
  else presences.delete(id);
  if (before === signature(next)) return null;
  dirty.add(id);
  return id;
}

/// Own platforms from the session list, the way Vencord's getOwnStatus builds them: when a
/// platform has several sessions, online wins over idle, and idle over the rest.
function ownStatus(list) {
  const rank = (status) => (status === "online" ? 2 : status === "idle" ? 1 : 0);
  const sorted = [...list].sort((a, b) => rank(a.status) - rank(b.status));
  const out = {};
  for (const session of sorted) {
    const client = session?.client_info?.client ?? session?.clientInfo?.client;
    if (typeof client === "string" && client !== "unknown" && typeof session.status === "string") {
      out[client] = session.status;
    }
  }
  return Object.keys(out).length ? out : null;
}

function setSessions(accountId, list) {
  if (!accountId || !Array.isArray(list)) return false;
  const before = signature(sessions.get(accountId));
  const next = ownStatus(list);
  if (next) sessions.set(accountId, next);
  else sessions.delete(accountId);
  return before !== signature(next);
}

/// The user's {platform: status} map, or null while nothing is known.
function statusOf(userId) {
  if (!userId || bots.has(userId)) return null;
  const me = phoenix.currentUserId?.();
  if (userId === me && sessions.has(me)) return sessions.get(me);
  return presences.get(userId) ?? fromRuntime(userId);
}

/// What the runtime kept from the gateway, which saw every presence from the first frame on,
/// also the READY ones this plugin starts too late for.
function fromRuntime(userId) {
  try {
    return cleanStatus(phoenix.presence?.platforms?.(userId));
  } catch {
    return null;
  }
}

/// A user's platforms in one fixed order, so the same person always draws the same way.
const ORDER = ["desktop", "web", "mobile", "embedded", "vr"];
const rank = (platform) => {
  const at = ORDER.indexOf(platform);
  return at < 0 ? ORDER.length : at;
};
const entriesOf = (status) =>
  status ? Object.entries(status).sort(([a], [b]) => rank(a) - rank(b) || a.localeCompare(b)) : [];

/// What a member list or message header shows after a name.
function indicator(userId) {
  const entries = entriesOf(statusOf(userId));
  if (!entries.length) return null;
  return {
    // Shown where the client can't draw icons.
    text: entries.map(([platform]) => shortOf(platform)).join("/"),
    color: colorOf(entries[0][1]),
    icons: entries.map(([platform, state]) => ({ svg: iconOf(platform), color: colorOf(state) })),
  };
}

const removers = [];

/// Adds a decoration at `side`, or where the runtime puts it by default on runtimes that
/// don't know that side (they throw before adding anything).
function decorate(add, side, render) {
  if (!add) return null;
  try {
    return add({ side, render });
  } catch {
    return add({ render });
  }
}

// After the name in the member list ("inline" draws like "start" until the runtime can put it
// inside the name's box), and in message headers right after the author's name, before the
// server tag ("start").
const members = decorate(phoenix.ui.addMemberDecoration, "inline", ({ userId }) =>
  settings.list ? indicator(userId) : null,
);
if (members) removers.push(members);

const headers = decorate(phoenix.ui.addMessageHeaderDecoration, "start", ({ userId }) =>
  settings.messages ? indicator(userId) : null,
);
if (headers) removers.push(headers);

// On profiles, one icon per platform in the colour of its status with the platform's name as
// the tooltip: right of the display name on every profile where its row is found, else right
// of the badges. Where the runtime can't draw there, they are badges like Vencord's badge API
// (`setProfileBadges`, which paints each icon in its colour).
const badgeRow = phoenix.ui.addProfileBadgeDecoration?.({
  fullProfile: "name",
  render: ({ userId }) =>
    settings.badges
      ? entriesOf(statusOf(userId)).map(([platform, state]) => ({
          text: shortOf(platform),
          color: colorOf(state),
          icons: [{ svg: iconOf(platform), color: colorOf(state) }],
          tooltip: platformName(platform),
        }))
      : null,
});
if (badgeRow) removers.push(badgeRow);
const setBadges = badgeRow ? null : phoenix.ui.setProfileBadges;
/// Users whose badges are set, so they can be taken back when the switch goes off.
const badged = new Set();

/// Sets, or takes away, one user's badges.
function syncBadge(userId) {
  if (!setBadges || !userId) return;
  const entries = settings.badges ? entriesOf(statusOf(userId)) : [];
  try {
    if (!entries.length) {
      if (badged.delete(userId)) setBadges(userId, null);
      return;
    }
    setBadges(
      userId,
      entries.map(([platform, state]) => ({
        id: `platform-${platform}`.replace(/[^a-z0-9_-]/g, "-"),
        description: platformName(platform),
        icon: { svg: iconOf(platform), color: colorOf(state) },
      })),
    );
    badged.add(userId);
  } catch (e) {
    phoenix.log.warn("platform-indicators: rozetler ayarlanamadı", e);
  }
}

/// Sets the badges of one user, of those whose platforms changed, or with `everyone`, of all.
function syncBadges(userId, everyone = false) {
  if (userId) {
    dirty.delete(userId);
    return syncBadge(userId);
  }
  const ids = new Set(dirty);
  dirty.clear();
  if (everyone) {
    for (const id of [...presences.keys(), ...badged]) ids.add(id);
    const me = phoenix.currentUserId?.();
    if (me) ids.add(me);
  }
  for (const id of ids) syncBadge(id);
}

/// Draws one user's indicators again, or everyone's.
function redraw(userId) {
  for (const handle of [members, headers, badgeRow]) {
    try {
      handle?.update?.(userId);
    } catch (e) {
      phoenix.log.warn("platform-indicators: yeniden çizilemedi", e);
    }
  }
  syncBadges(userId);
}

/// Spells out what the badges' tooltips say, one line per platform.
function describe(userId) {
  const lines = entriesOf(statusOf(userId)).map(
    ([platform, state]) => `${platformName(platform)}: ${statusName(state)}`,
  );
  return lines.join("\n");
}

// Where profiles can't take badges, a row in the user menu stands in for them.
const menu =
  setBadges || badgeRow
  ? null
  : phoenix.ui.addMenuAction?.({
      target: "user",
      label: L("Platformları Göster", "Show Platforms"),
      visible: (ctx) => !!settings.badges && !!statusOf(ctx?.userId ?? ctx?.id),
      onPress: (ctx) => {
        const text = describe(ctx?.userId ?? ctx?.id);
        if (!text) return;
        Promise.resolve(phoenix.ui.showSheet({ title: L("Platformlar", "Platforms"), text })).catch(() => {});
      },
    });
if (menu) removers.push(menu);

phoenix.onUnload(() => {
  for (const remove of removers.splice(0)) {
    try {
      remove();
    } catch (e) {
      phoenix.log.warn("platform-indicators: kaldırılamadı", e);
    }
  }
  presences.clear();
  sessions.clear();
  bots.clear();
  // The runtime takes the badges back when the plugin goes, this only keeps `badged` honest.
  badged.clear();
  dirty.clear();
});

/// Hooks a gateway event when this build has it.
/// Events seen per name, logged once each so a log shows where presences come from.
const seen = new Set();
function listen(name, handler) {
  const sig = phoenix.gateway?.[name];
  if (!sig) {
    phoenix.log.info(`platform-indicators: bu sürümde ${name} olayı yok`);
    return;
  }
  phoenix.on(sig, (payload) => {
    try {
      handler(payload);
    } catch (e) {
      phoenix.log.warn(`platform-indicators: ${name}`, e);
    }
    if (!seen.has(name)) {
      seen.add(name);
      phoenix.log.info(`platform-indicators: ilk ${name}, bilinen kullanıcı: ${presences.size}`);
    }
  });
}

/// Takes a list of presences in. Returns whether any of them changed.
function ingestAll(list) {
  let changed = false;
  if (Array.isArray(list)) for (const presence of list) changed = ingestPresence(presence) !== null || changed;
  return changed;
}

/// `merged_presences`: friends, and a list per server. Returns whether anything changed.
function ingestMerged(merged) {
  if (!merged || typeof merged !== "object") return false;
  let changed = ingestAll(merged.friends);
  if (Array.isArray(merged.guilds)) for (const guild of merged.guilds) changed = ingestAll(guild) || changed;
  return changed;
}

/// Draws everyone again once, when a batch changed anything.
const redrawIf = (changed) => {
  if (changed) redraw();
};
listen("ready", (ready) => {
  // A new connection starts from what it is told, so nobody stays on a stale platform.
  // Whoever was known before may be gone now, so their badges are looked at again.
  for (const id of presences.keys()) dirty.add(id);
  presences.clear();
  const ownId = ready?.user?.id ?? phoenix.currentUserId?.();
  if (setSessions(ownId, ready?.sessions) && ownId) dirty.add(ownId);
  noteBots(ready?.users);
  ingestMerged(ready?.merged_presences);
  ingestAll(ready?.presences);
  redraw();
});
listen("readySupplemental", (data) => redrawIf(ingestMerged(data?.merged_presences)));
listen("presenceUpdate", (presence) => {
  const id = ingestPresence(presence);
  if (id) redraw(id);
});
listen("presencesReplace", (list) => redrawIf(ingestAll(list)));
listen("guildCreate", (guild) => {
  noteBots(guild?.members);
  redrawIf(ingestAll(guild?.presences));
});
listen("guildMembersChunk", (chunk) => {
  noteBots(chunk?.members);
  redrawIf(ingestAll(chunk?.presences));
});
/// One member list entry's member, whose `presence` carries the platforms. Discord fills the
/// member list it shows (and the presences behind it) with these, not with PRESENCE_UPDATEs.
function ingestMember(member) {
  if (!member || typeof member !== "object") return false;
  noteBots([member]);
  const presence = member.presence;
  if (!presence || typeof presence !== "object") return false;
  const user = presence.user?.id ? presence.user : member.user;
  return ingestPresence({ ...presence, user }) !== null;
}
listen("guildMemberListUpdate", (update) => {
  let changed = false;
  for (const op of Array.isArray(update?.ops) ? update.ops : []) {
    const items = Array.isArray(op?.items) ? op.items : op?.item ? [op.item] : [];
    for (const item of items) changed = ingestMember(item?.member) || changed;
  }
  redrawIf(changed);
});
listen("guildMemberAdd", (member) => redrawIf(ingestMember(member)));
listen("guildMemberUpdate", (member) => redrawIf(ingestMember(member)));
listen("messageCreate", (message) => {
  const author = message?.author;
  if (author?.bot === true && typeof author.id === "string" && !bots.has(author.id)) {
    bots.add(author.id);
    if (presences.has(author.id)) redraw(author.id);
  }
});
listen("sessionsReplace", (list) => {
  const me = phoenix.currentUserId?.();
  if (setSessions(me, list) && me) redraw(me);
});

phoenix.onAccountSwitch?.(() => redraw());

// Everyone the runtime already knows, drawn once at start: rows drawn before this plugin
// loaded asked for indicators nobody had yet.
try {
  const known = phoenix.presence?.known?.() ?? [];
  for (const id of known) {
    if (presences.has(id)) continue;
    const status = fromRuntime(id);
    if (status) {
      presences.set(id, status);
      dirty.add(id);
    }
  }
  phoenix.log.info(`platform-indicators: başlangıçta bilinen kullanıcı: ${known.length}`);
  redraw();
} catch (e) {
  phoenix.log.warn("platform-indicators: başlangıç durumları okunamadı", e);
}
