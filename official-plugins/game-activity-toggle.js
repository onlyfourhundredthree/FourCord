// @description Mikrofon ve sağır butonunun yanına oyun etkinliğini açıp kapatan bir buton ekler. Sağ tıklayınca Spotify etkinliği paylaşımı değiştirilir.
// @version 1.2.5
// @author 1078973188718993418
// @platform desktop
// @permissions discord

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's button sits next to Mute/Deafen (PANEL) or in its Vencord Toolbox (TOOLBOX), and a
// right click on it opens a "Share Spotify Activity" menu. Here the toolbox is the channel
// header's toolbar, and the right click opens the same one-row menu over the button.

const settings = phoenix.settings.define({
  oldIcon: {
    type: "switch",
    title: L("Eski Simge", "Old Icon"),
    description: L(
      "Discord simge yenilemesinden önceki simge stilini kullan",
      "Use the old icon style before Discord icon redesign",
    ),
    default: false,
    onChange: () => render(),
  },
  location: {
    type: "select",
    title: L("Konum", "Location"),
    description: L(
      "Oyun etkinliği butonunun gösterileceği yer",
      "Where to show the game activity toggle button",
    ),
    options: [
      { value: "PANEL", label: L("Mikrofon/Sağır Butonunun Yanında", "Next to Mute/Deafen") },
      { value: "TOOLBOX", label: L("Araç Kutusu (kanal üst çubuğu)", "Toolbox (channel header bar)") },
    ],
    default: "PANEL",
    onChange: () => mountButton(),
  },
});

// Discord's danger color (status-danger) as 32-bit ARGB.
const DANGER = 0xfff23f42;

const GAMEPAD_PATH =
  "M3.06 20.4q-1.53 0-2.37-1.065T.06 16.74l1.26-9q.27-1.8 1.605-2.97T6.06 3.6h11.88q1.8 0 3.135 1.17t1.605 2.97l1.26 9q.21 1.53-.63 2.595T20.94 20.4q-.63 0-1.17-.225T18.78 19.5l-2.7-2.7H7.92l-2.7 2.7q-.45.45-.99.675t-1.17.225Zm14.94-7.2q.51 0 .855-.345T19.2 12q0-.51-.345-.855T18 10.8q-.51 0-.855.345T16.8 12q0 .51.345 .855T18 13.2Zm-2.4-3.6q.51 0 .855-.345T16.8 8.4q0-.51-.345-.855T15.6 7.2q-.51 0-.855.345T14.4 8.4q0 .51.345 .855T15.6 9.6ZM6.9 13.2h1.8v-2.1h2.1v-1.8h-2.1v-2.1h-1.8v2.1h-2.1v1.8h2.1v2.1Z";

// The icon, with Vencord's strike-through line when the game activity is off. The row draws the
// SVG in one color, so the line is cut out of the gamepad by a mask and the button is tinted red.
function iconSvg(showCurrentGame, oldIcon) {
  const redLine = oldIcon
    ? "M23 2.27 21.73 1 1 21.73 2.27 23 23 2.27Z"
    : "M22.7 2.7a1 1 0 0 0-1.4-1.4l-20 20a1 1 0 1 0 1.4 1.4Z";
  const maskBlack = oldIcon
    ? "M23.27 4.54 19.46.73 .73 19.46 4.54 23.27 23.27 4.54Z"
    : "M23.27 4.73 19.27 .73 -.27 20.27 3.73 24.27Z";
  const body = showCurrentGame
    ? `<path fill="currentColor" d="${GAMEPAD_PATH}"/>`
    : `<mask id="gameActivityMask"><rect fill="white" x="0" y="0" width="24" height="24"/>` +
      `<path fill="black" d="${maskBlack}"/></mask>` +
      `<path fill="currentColor" mask="url(#gameActivityMask)" d="${GAMEPAD_PATH}"/>` +
      `<path fill="currentColor" d="${redLine}"/>`;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24">${body}</svg>`;
}

function labelFor(showCurrentGame) {
  return showCurrentGame
    ? L("Oyun Etkinliğini Kapat", "Disable Game Activity")
    : L("Oyun Etkinliğini Aç", "Enable Game Activity");
}

// ---- Discord's settings protobuf (PreloadedUserSettings) --------------------------------

const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

function base64Decode(text) {
  const out = [];
  let bits = 0;
  let value = 0;
  for (const char of text) {
    if (char === "=") break;
    const at = B64.indexOf(char);
    if (at < 0) continue;
    value = (value << 6) | at;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out.push((value >> bits) & 0xff);
    }
  }
  return out;
}

function base64Encode(bytes) {
  let out = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i];
    const b = bytes[i + 1];
    const c = bytes[i + 2];
    out += B64[a >> 2];
    out += B64[((a & 3) << 4) | ((b ?? 0) >> 4)];
    out += b === undefined ? "=" : B64[((b & 15) << 2) | ((c ?? 0) >> 6)];
    out += c === undefined ? "=" : B64[c & 63];
  }
  return out;
}

// Calls `visit(fieldNumber, wireType, value, raw)` for each field of `bytes`: `value` is a number
// for a varint, a byte array for a length-delimited field and the raw 8 or 4 bytes for a fixed64
// or fixed32 field; `raw` is the whole field as encoded (tag + payload).
function eachField(bytes, visit) {
  let at = 0;
  const varint = () => {
    let result = 0;
    let shift = 0;
    while (at < bytes.length) {
      const byte = bytes[at++];
      result += (byte & 0x7f) * 2 ** shift;
      if ((byte & 0x80) === 0) return result;
      shift += 7;
    }
    return null;
  };
  while (at < bytes.length) {
    const start = at;
    const key = varint();
    if (key === null) return;
    const number = Math.floor(key / 8);
    const wire = key % 8;
    let value;
    if (wire === 0) {
      value = varint();
      if (value === null) return;
    } else if (wire === 2) {
      const length = varint();
      if (length === null || at + length > bytes.length) return;
      value = bytes.slice(at, at + length);
      at += length;
    } else if (wire === 1 || wire === 5) {
      const size = wire === 1 ? 8 : 4;
      if (at + size > bytes.length) return;
      value = bytes.slice(at, at + size);
      at += size;
    } else {
      return;
    }
    visit(number, wire, value, bytes.slice(start, at));
  }
}

function messageField(bytes, wanted) {
  let found = null;
  eachField(bytes, (number, wire, value) => {
    if (number === wanted && wire === 2) found = value;
  });
  return found;
}

// `status.show_current_game`, which Discord takes as on while it is unset.
function showsCurrentGame(proto) {
  const status = messageField(proto, 11);
  const flag = status && messageField(status, 3);
  if (!flag) return true;
  let on = false;
  eachField(flag, (number, wire, value) => {
    if (number === 1 && wire === 0) on = value !== 0;
  });
  return on;
}

// A partial PreloadedUserSettings holding only status.show_current_game, which Discord merges
// into the account's settings.
function encodeVarint(number) {
  const out = [];
  let rest = number;
  while (rest >= 0x80) {
    out.push((rest % 0x80) | 0x80);
    rest = Math.floor(rest / 0x80);
  }
  out.push(rest);
  return out;
}

// The patch is sent with the account's current StatusSettings fields (online/idle/dnd/invisible,
// custom status, expiry) copied over unchanged: a status message holding only show_current_game
// replaces the whole message on the server, which reset the status to Online.
function gameActivityPatch(shown, currentStatus) {
  const flag = shown ? [0x08, 0x01] : [];
  const status = [];
  eachField(currentStatus ?? [], (number, _wire, _value, raw) => {
    if (number !== 3) status.push(...raw);
  });
  status.push(0x1a, flag.length, ...flag);
  return base64Encode([0x5a, ...encodeVarint(status.length), ...status]);
}

// ---- State ------------------------------------------------------------------------------

let unloaded = false;
let showCurrentGame = true;
// The settings reach the cache a moment after the request, so a read right after a press
// would bring the old value back.
let trustLocalUntil = 0;
let refreshing = false;
let noSessionTold = false;
// The account's StatusSettings bytes from the last read; null until one succeeds.
let currentStatus = null;

// Reads the account's real setting, and returns whether it could.
async function refresh() {
  if (refreshing || unloaded) return false;
  refreshing = true;
  try {
    const response = await phoenix.discord.get("/users/@me/settings-proto/1");
    if (!response.ok) return false;
    const settingsText = response.json()?.settings;
    if (typeof settingsText !== "string") return false;
    const proto = base64Decode(settingsText);
    currentStatus = messageField(proto, 11) ?? [];
    if (unloaded || Date.now() < trustLocalUntil) return true;
    const shown = showsCurrentGame(proto);
    if (shown !== showCurrentGame) {
      showCurrentGame = shown;
      render();
    }
    return true;
  } catch (e) {
    // The app has not made a request of its own yet; the startup retries, a press or the next
    // switch try again. Said once, not on every retry.
    const noSession = /no session|has not made an API request/i.test(String(e?.message ?? e));
    if (!noSession || !noSessionTold) {
      if (noSession) noSessionTold = true;
      phoenix.log.warn("game-activity-toggle: ayar okunamadı", e);
    }
    return false;
  } finally {
    refreshing = false;
  }
}

async function toggle() {
  await refresh();
  if (currentStatus === null) {
    // Without the current status the write could reset it, so write nothing.
    phoenix.ui.toast(L("Oyun etkinliği değiştirilemedi", "Couldn't change the game activity"));
    return;
  }
  const next = !showCurrentGame;
  showCurrentGame = next;
  trustLocalUntil = Date.now() + 8000;
  render();
  try {
    const response = await phoenix.discord.patch("/users/@me/settings-proto/1", {
      settings: gameActivityPatch(next, currentStatus),
    });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
  } catch (e) {
    phoenix.log.warn("game-activity-toggle: ayar değiştirilemedi", e);
    if (unloaded) return;
    showCurrentGame = !next;
    trustLocalUntil = 0;
    render();
    phoenix.ui.toast(
      L("Oyun etkinliği değiştirilemedi", "Couldn't change the game activity"),
    );
  }
}

// ---- Button -----------------------------------------------------------------------------

let button = null;

function look() {
  return {
    icon: iconSvg(showCurrentGame, settings.oldIcon),
    label: labelFor(showCurrentGame),
    tint: showCurrentGame ? null : DANGER,
  };
}

function render() {
  if (unloaded || !button) return;
  try {
    const now = look();
    // A header button keeps its Mana icon, which an SVG would replace.
    button.update(settings.location === "TOOLBOX" ? { label: now.label } : now);
  } catch (e) {
    phoenix.log.warn("game-activity-toggle: buton güncellenemedi", e);
  }
}

function unmountButton() {
  try {
    button?.();
  } catch (e) {
    phoenix.log.warn("game-activity-toggle: buton kaldırılamadı", e);
  }
  button = null;
}

function mountButton() {
  if (unloaded) return;
  unmountButton();
  const first = look();
  if (settings.location === "TOOLBOX") {
    // The toolbar draws a Mana icon by name and ignores the tint, so the state shows in the
    // tooltip and as a toast.
    if (typeof phoenix.ui.addHeaderButton !== "function") {
      phoenix.log.warn("game-activity-toggle: bu sürümde üst çubuğa buton eklenemiyor");
      return;
    }
    button = phoenix.ui.addHeaderButton({
      icon: "res://ic_mana_game_controller",
      label: first.label,
      onPress: () => {
        toggle().then(() => {
          phoenix.ui.toast(
            showCurrentGame
              ? L("Oyun etkinliği açık", "Game activity is on")
              : L("Oyun etkinliği kapalı", "Game activity is off"),
          );
        });
      },
    });
    return;
  }
  if (typeof phoenix.ui.addAccountButton !== "function") {
    phoenix.log.warn("game-activity-toggle: bu sürümde buton eklenemiyor");
    return;
  }
  button = phoenix.ui.addAccountButton({
    icon: first.icon,
    label: first.label,
    tint: first.tint ?? undefined,
    onPress: () => {
      toggle();
    },
    onContextMenu: () => {
      openSpotifyMenu();
    },
  });
}

// ---- Spotify ----------------------------------------------------------------------------

// Vencord's right-click menu: one "Share Spotify Activity" checkbox, shown only while exactly
// one Spotify account is connected, since several would only confuse.
let spotifyMenuOpen = false;

async function openSpotifyMenu() {
  if (spotifyMenuOpen || unloaded) return;
  spotifyMenuOpen = true;
  try {
    const response = await phoenix.discord.get("/users/@me/connections");
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const accounts = (response.json() ?? []).filter(
      (account) => account.type === "spotify" && !account.revoked,
    );
    if (unloaded) return;
    if (accounts.length !== 1) {
      // Vencord shows no menu then; a right click that does nothing reads as broken, so the
      // menu says why there is nothing to switch.
      if (typeof phoenix.ui.popupMenu === "function") {
        await phoenix.ui.popupMenu({
          title: "Spotify",
          items: [
            {
              label: accounts.length
                ? L("Birden fazla Spotify hesabı bağlı", "Several Spotify accounts are connected")
                : L("Bağlı Spotify hesabı yok", "No Spotify account is connected"),
            },
          ],
        });
      }
      return;
    }
    const [account] = accounts;
    const shared = account.show_activity ?? false;
    const label = L("Spotify Etkinliğini Paylaş", "Share Spotify Activity");
    const picked =
      typeof phoenix.ui.popupMenu === "function"
        ? await phoenix.ui.popupMenu({ title: "Spotify", items: [{ label, checked: shared }] })
        : await phoenix.ui.choose({ title: "Spotify", options: [`${shared ? "\u2611" : "\u2610"} ${label}`] });
    if (picked !== 0 || unloaded) return;
    const result = await phoenix.discord.patch(
      `/users/@me/connections/${account.type}/${encodeURIComponent(account.id)}`,
      { show_activity: !shared },
    );
    if (!result.ok) throw new Error(`HTTP ${result.status}`);
  } catch (e) {
    phoenix.log.warn("game-activity-toggle: Spotify ayarı değiştirilemedi", e);
    phoenix.ui.toast(L("Spotify etkinliği değiştirilemedi", "Couldn't change the Spotify activity"));
  } finally {
    spotifyMenuOpen = false;
  }
}

phoenix.onAccountSwitch(() => {
  trustLocalUntil = 0;
  refresh();
});

mountButton();

// The first request waits (up to 5 s in the runtime) for the app to make one of its own, so try
// again for a while, further apart each time (2 s, 4 s, … 32 s); a press or an account switch
// retries later.
(async () => {
  for (let attempt = 0; attempt < 6 && !unloaded; attempt++) {
    if (await refresh()) {
      noSessionTold = false;
      return;
    }
    await phoenix.sleep(2000 * 2 ** attempt);
  }
})();

phoenix.onUnload(() => {
  unloaded = true;
  unmountButton();
});
