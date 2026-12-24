// @description Kanal listesinin altına Spotify oynatıcısı ekler: kapak, parça, ilerleme çubuğu, oynat/duraklat, önceki/sonraki, karıştır ve tekrar. Discord'a bağlı Spotify hesabını kullanır; Spotify Premium gerekir.
// @version 1.2.0
// @author 1078973188718993418
// @platform desktop
// @permissions discord http

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

const settings = phoenix.settings.define({
  hoverControls: {
    type: "switch",
    default: false,
    title: L("Düğmeleri yalnızca üzerine gelince göster", "Show controls only on hover"),
  },
  useSpotifyUris: {
    type: "switch",
    default: false,
    title: L("spotify: bağlantılarını kullan", "Use spotify: URIs"),
    description: L(
      "Bağlantıları web yerine Spotify uygulamasında açar.",
      "Opens links in the Spotify app instead of the web.",
    ),
  },
  showLabels: {
    type: "switch",
    default: false,
    title: L("Etiketleri göster", "Show labels"),
    description: L("Sanatçı ve albüm satırlarının önüne “sanatçı:” / “albüm:” ekler.", "Prefixes the artist and album lines with “by” / “on”."),
  },
  showAlbum: {
    type: "switch",
    default: true,
    title: L("Albümü göster", "Show album"),
  },
  showProgress: {
    type: "switch",
    default: true,
    title: L("İlerleme çubuğunu göster", "Show progress bar"),
  },
  showArt: {
    type: "switch",
    default: true,
    title: L("Kapak resmini göster", "Show album art"),
  },
  startMinimized: {
    type: "switch",
    default: false,
    title: L("Küçük başlat", "Start minimized"),
    description: L("Oynatıcı küçültülmüş (tek satır) açılır.", "The player starts collapsed to a single line."),
  },
  previousButtonRestartsTrack: {
    type: "switch",
    default: true,
    title: L("Önceki düğmesi parçayı başa sarsın", "Previous restarts the track"),
    description: L(
      "Parça 3 saniyeden fazla ilerlediyse önceki parça yerine başa sarar.",
      "Restarts the track instead of going back once it is past 3 seconds.",
    ),
  },
});

// Discord hands out a short-lived Spotify token for the connected account, so the plugin never
// holds Spotify credentials of its own. It is cached until just before it expires.
const API = "https://api.spotify.com/v1/me/player";
/// Player reads while something plays and Discord is in front.
const POLL_MS = 5000;
/// Player reads while nothing plays: no track, paused, or nothing linked.
const IDLE_POLL_MS = 15000;
const TICK_MS = 1000;
const AUTO_HIDE_MS = 5 * 60 * 1000;
const DEBOUNCE_MS = 300;

const icon = (d) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24"><path fill="currentColor" d="${d}"/></svg>`;
const ICONS = {
  play: icon("M8 5v14l11-7z"),
  pause: icon("M6 5h4v14H6zm8 0h4v14h-4z"),
  prev: icon("M6 6h2v12H6zm3.5 6 8.5 6V6z"),
  next: icon("M16 6h2v12h-2zM6 18l8.5-6L6 6z"),
  shuffle: icon(
    "M10.59 9.17 5.41 4 4 5.41l5.17 5.17zM14.5 4l2.04 2.04L4 18.59 5.41 20 17.96 7.46 20 9.5V4zm.33 9.41-1.41 1.41 3.13 3.13L14.5 20H20v-5.5l-2.04 2.04z",
  ),
  collapse: icon("M7.41 15.41 12 10.83l4.59 4.58L18 14l-6-6-6 6z"),
  expand: icon("M7.41 8.59 12 13.17l4.59-4.58L18 10l-6 6-6-6z"),
  repeat: icon("M7 7h10v3l4-4-4-4v3H5v6h2zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2z"),
};

let token = null; // { value, expires }
let accountId = null;
let state = null; // last /me/player reply, plus `at` (ms) it was read
let stopped = false;
let busy = false;
let expanded = false;
// Compact (one line) mode: the last choice is kept in storage; with no choice yet the
// "start minimized" setting decides.
let minimized = phoenix.storage.get("minimized") ?? !!settings.startMinimized;
let lastSig = "null";
let playingSince = 0; // when is_playing last changed, for the 5 min auto-hide
let lastPlaying = null;
let seekGen = 0;
let seekInFlight = false;
let seekFraction = null;
let volumeGen = 0;
let fallbackDevice = null;
let lastPoll = 0; // when the player was last read

// Spotify's REST API is called with plain fetch; only the token comes through Discord.
// A failed lookup (not linked, request error) is not retried for 60 s, doubling up to 5 min, so
// an unlinked account does not hit /users/@me/connections on every poll. Concurrent callers
// share one in-flight lookup.
const FAIL_BACKOFF_MS = 60 * 1000;
const FAIL_BACKOFF_MAX_MS = 5 * 60 * 1000;
// Before the account in front has made a request of its own, Discord has no session for it yet:
// that is retried after 2 s, doubling up to 30 s, and warned about once.
const NO_SESSION_BACKOFF_MS = 2000;
const NO_SESSION_BACKOFF_MAX_MS = 30 * 1000;
let tokenRetryAt = 0;
let tokenFailures = 0;
let noSessionFailures = 0;
let noSessionTold = false;
let tokenJob = null;

const isNoSession = (e) => /no session|has not made an API request/i.test(String(e?.message ?? e));

async function fetchToken() {
  if (!accountId) {
    const list = await phoenix.discord.get("/users/@me/connections");
    const spotify = list.ok ? list.json().find((c) => c.type === "spotify") : null;
    if (!spotify) return null;
    accountId = spotify.id;
  }
  const res = await phoenix.discord.get(`/users/@me/connections/spotify/${accountId}/access-token`);
  if (!res.ok) {
    accountId = null;
    return null;
  }
  const body = res.json();
  token = { value: body.access_token, expires: Date.now() + 50 * 60 * 1000 };
  return token.value;
}

function getToken() {
  if (token && Date.now() < token.expires) return Promise.resolve(token.value);
  if (Date.now() < tokenRetryAt) return Promise.resolve(null);
  tokenJob ??= fetchToken()
    .then(
      (value) => ({ value }),
      (e) => ({ value: null, error: e }),
    )
    .then(({ value, error }) => {
      tokenJob = null;
      if (value) {
        tokenFailures = 0;
        noSessionFailures = 0;
        tokenRetryAt = 0;
      } else if (error && isNoSession(error)) {
        if (!noSessionTold) {
          noSessionTold = true;
          phoenix.log.warn("spotify-controls: no Discord session yet, retrying", error);
        }
        tokenRetryAt =
          Date.now() + Math.min(NO_SESSION_BACKOFF_MS * 2 ** noSessionFailures, NO_SESSION_BACKOFF_MAX_MS);
        noSessionFailures++;
      } else if (error?.budget) {
        // The shared request budget refused it unsent: try again once it allows.
        tokenRetryAt = Date.now() + Math.max(1000, Number(error.retryAfter) || 0);
      } else {
        if (error) phoenix.log.warn("spotify-controls: token", error);
        tokenRetryAt = Date.now() + Math.min(FAIL_BACKOFF_MS * 2 ** tokenFailures, FAIL_BACKOFF_MAX_MS);
        tokenFailures++;
      }
      return value;
    });
  return tokenJob;
}

// Another account in front has its own Spotify connection, or none: forget this one's.
phoenix.onAccountSwitch?.(() => {
  token = null;
  accountId = null;
  state = null;
  fallbackDevice = null;
  tokenRetryAt = 0;
  tokenFailures = 0;
  noSessionFailures = 0;
  lastPoll = 0;
  render();
});

async function spotify(method, path = "", query = "") {
  const value = await getToken();
  if (!value) throw new Error("no-token");
  const res = await phoenix.fetch(`${API}${path}${query}`, {
    method,
    headers: { Authorization: `Bearer ${value}` },
  });
  if (res.status === 401) {
    // A token Spotify refuses before its time: back off before asking Discord for another, so
    // a token Spotify keeps refusing can't turn every poll into a Discord request.
    token = null;
    tokenRetryAt = Math.max(tokenRetryAt, Date.now() + FAIL_BACKOFF_MS);
  }
  return res;
}

// Commands go to the active device, or else the first one Spotify lists.
async function deviceQuery(query) {
  let id = state?.device?.id;
  if (!id) {
    if (!fallbackDevice) {
      try {
        const res = await spotify("GET", "/devices");
        fallbackDevice = res.ok ? (res.json().devices?.[0]?.id ?? null) : null;
      } catch (_) {
        fallbackDevice = null;
      }
    }
    id = fallbackDevice;
  }
  if (!id) return query;
  return `${query}${query ? "&" : "?"}device_id=${encodeURIComponent(id)}`;
}

async function refresh() {
  try {
    const res = await spotify("GET");
    // 204: nothing is playing on any device.
    state = res.status === 200 ? { ...res.json(), at: Date.now() } : null;
    fallbackDevice = null;
  } catch (_) {
    state = null;
  }
  const playing = !!state?.is_playing;
  if (playing !== lastPlaying) {
    lastPlaying = playing;
    playingSince = Date.now();
  }
}

// `patch` is merged into the local state on success (volume and shuffle only); every other
// command waits for the next read, since Spotify applies it a moment later.
async function act(method, path, query, patch) {
  if (busy) return;
  busy = true;
  try {
    const res = await spotify(method, path, await deviceQuery(query));
    if (!res.ok) {
      phoenix.ui.toast(
        res.status === 403
          ? L("Spotify Premium gerekli", "Spotify Premium is required")
          : L("Spotify komutu başarısız", "Spotify command failed"),
      );
    } else if (state && patch) {
      state = { ...state, ...patch, at: Date.now() };
    }
  } catch (_) {
    phoenix.ui.toast(L("Spotify'a ulaşılamadı", "Could not reach Spotify"));
  } finally {
    busy = false;
  }
  render();
  await phoenix.sleep(600);
  await refresh();
  render();
}

const fmt = (ms) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

const currentProgress = () => {
  const item = state.item;
  return Math.min(
    item.duration_ms,
    (state.progress_ms ?? 0) + (state.is_playing ? Date.now() - state.at : 0),
  );
};

// Links to Spotify items: the web page, or the app's URI when the setting asks for it.
const webUrl = (type, id) => `https://open.spotify.com/${type}/${id}`;
const open = (type, id) =>
  phoenix.ui.openUrl?.(settings.useSpotifyUris ? `spotify:${type}:${id}` : webUrl(type, id));

const KIND = {
  track: L("Şarkı", "Song"),
  episode: L("Bölüm", "Episode"),
  artist: L("Sanatçı", "Artist"),
  album: L("Albüm", "Album"),
};

// Right click menu of a linked item: copy its name or link, or open it in Spotify.
async function entityMenu(type, id, name) {
  const kind = KIND[type] ?? type;
  const pick = await phoenix.ui.popupMenu({
    items: [
      { label: L(`${kind} Adını Kopyala`, `Copy ${kind} Name`) },
      { label: L(`${kind} Bağlantısını Kopyala`, `Copy ${kind} Link`) },
      { label: L(`${kind} Spotify'da Aç`, `Open ${kind} in Spotify`) },
    ],
  });
  if (pick === 0) phoenix.ui.copy(name);
  else if (pick === 1) phoenix.ui.copy(webUrl(type, id));
  else if (pick === 2) open(type, id);
}

// A run of text that links to a Spotify item; without an id it is plain text.
const piece = (type, id, name) =>
  id
    ? { text: name, onPress: () => open(type, id), onContextMenu: () => entityMenu(type, id, name) }
    : { text: name };

function setVolume(percent) {
  if (state) state = { ...state, device: { ...state.device, volume_percent: percent } };
  const gen = ++volumeGen;
  // QuickJS has no setTimeout: a newer call makes this one drop out after the wait.
  (async () => {
    await phoenix.sleep(DEBOUNCE_MS);
    if (gen !== volumeGen || stopped) return;
    try {
      await spotify("PUT", "/volume", await deviceQuery(`?volume_percent=${percent}`));
    } catch (_) {}
  })();
}

// The accepted deviation from Vencord's inline menu slider: a small dialog with the slider.
function openVolume() {
  if (!phoenix.ui.openView) return;
  const view = (value) => ({
    type: "column",
    gap: "md",
    children: [
      { type: "text", text: `${Math.round(value)}%` },
      { type: "slider", min: 0, max: 100, step: 1, value, onChange: (v) => change(Number(v)) },
    ],
  });
  let handle;
  const change = (v) => {
    setVolume(v);
    handle?.update(view(v));
  };
  handle = phoenix.ui.openView({
    title: L("Ses", "Volume"),
    size: "small",
    root: view(state?.device?.volume_percent ?? 0),
  });
}

function viewCover(url) {
  if (!url || !phoenix.ui.openView) return;
  phoenix.ui.openView({
    title: L("Albüm Kapağı", "Album Cover"),
    size: "large",
    root: { type: "image", url, width: 640, height: 640 },
  });
}

async function coverMenu(album, coverUrl) {
  const items = [];
  const actions = [];
  if (album?.id) {
    items.push({ label: L("Albümü Aç", "Open Album") });
    actions.push(() => open("album", album.id));
  }
  if (coverUrl) {
    items.push({ label: L("Albüm Kapağını Görüntüle", "View Album Cover") });
    actions.push(() => viewCover(coverUrl));
  }
  items.push({ label: L("Ses", "Volume") });
  actions.push(openVolume);
  const pick = await phoenix.ui.popupMenu({ items });
  actions[pick]?.();
}

// Seeking is debounced, and a drag during an in-flight seek is dropped.
function onSeek(fraction) {
  if (!state?.item || seekInFlight) return;
  seekFraction = fraction;
  const gen = ++seekGen;
  (async () => {
    await phoenix.sleep(DEBOUNCE_MS);
    if (gen !== seekGen || stopped) return;
    const f = seekFraction;
    seekInFlight = true;
    try {
      const ms = Math.round(f * state.item.duration_ms);
      const res = await spotify("PUT", "/seek", await deviceQuery(`?position_ms=${ms}`));
      if (res.ok && state) state = { ...state, progress_ms: ms, at: Date.now() };
    } catch (_) {
    } finally {
      seekInFlight = false;
      seekFraction = null;
    }
    render();
  })();
}

function previous() {
  if (settings.previousButtonRestartsTrack && currentProgress() > 3000) {
    return act("PUT", "/seek", "?position_ms=0");
  }
  return act("POST", "/previous");
}

function buildPanel() {
  const item = state?.item;
  if (!item || !state.device) return null;
  const playing = !!state.is_playing;
  if (!playing && Date.now() - playingSince > AUTO_HIDE_MS) return null;
  const progress = seekFraction == null ? currentProgress() : seekFraction * item.duration_ms;
  const images = item.album?.images ?? item.images ?? [];
  const cover = images.length ? images[images.length - 1].url : undefined;
  const big = images.length ? images[0].url : undefined;
  const repeat = state.repeat_state ?? "off";
  const nextRepeat = { off: "context", context: "track", track: "off" }[repeat];
  const type = item.type === "episode" ? "episode" : "track";

  const toggle = {
    label: minimized ? L("Genişlet", "Expand") : L("Küçült", "Minimize"),
    icon: minimized ? ICONS.expand : ICONS.collapse,
    onPress: () => {
      minimized = !minimized;
      phoenix.storage.set("minimized", minimized);
      render();
    },
  };
  const artists = item.artists ?? [];
  const subtitle = [];
  if (artists.length) {
    if (settings.showLabels) subtitle.push({ text: L("sanatçı: ", "by ") });
    artists.forEach((a, i) => {
      if (i) subtitle.push({ text: ", " });
      subtitle.push(piece("artist", a.id, a.name));
    });
  } else if (item.show?.name) {
    subtitle.push({ text: item.show.name });
  }
  const album = item.album;
  const lines = [];
  if (album?.name && settings.showAlbum) {
    const line = settings.showLabels ? [{ text: L("albüm: ", "on ") }] : [];
    lines.push([...line, piece("album", album.id, album.name)]);
  }

  const playButton = {
    label: playing ? L("Duraklat", "Pause") : L("Oynat", "Play"),
    icon: playing ? ICONS.pause : ICONS.play,
    onPress: () => act("PUT", playing ? "/pause" : "/play", ""),
  };
  if (minimized) {
    // Compact: "track – artist" on one line, with play/pause and the expand button.
    const title = [piece(type, item.id, item.name)];
    if (artists.length) {
      title.push({ text: " – " });
      artists.forEach((a, i) => {
        if (i) title.push({ text: ", " });
        title.push(piece("artist", a.id, a.name));
      });
    }
    return {
      background: big ?? cover,
      hoverControls: !!settings.hoverControls,
      title,
      buttons: [playButton, toggle],
    };
  }

  const panel = {
    image: settings.showArt ? (expanded ? (big ?? cover) : cover) : undefined,
    imageExpanded: expanded && !!settings.showArt,
    onImagePress: () => {
      expanded = !expanded;
      render();
    },
    onImageContextMenu: () => coverMenu(album, big ?? cover),
    background: big ?? cover,
    hoverControls: !!settings.hoverControls,
    title: [piece(type, item.id, item.name)],
    progress: settings.showProgress
      ? {
          value: item.duration_ms ? progress / item.duration_ms : 0,
          start: fmt(progress),
          end: fmt(item.duration_ms),
          onSeek,
        }
      : undefined,
    buttons: [
      {
        label: L("Karıştır", "Shuffle"),
        icon: ICONS.shuffle,
        active: !!state.shuffle_state,
        onPress: () =>
          act("PUT", "/shuffle", `?state=${!state.shuffle_state}`, {
            shuffle_state: !state.shuffle_state,
          }),
      },
      { label: L("Önceki", "Previous"), icon: ICONS.prev, onPress: previous },
      playButton,
      { label: L("Sonraki", "Next"), icon: ICONS.next, onPress: () => act("POST", "/next") },
      {
        label: L("Tekrarla", "Repeat"),
        icon: ICONS.repeat,
        active: repeat !== "off",
        badge: repeat === "track" ? "1" : undefined,
        onPress: () => act("PUT", "/repeat", `?state=${nextRepeat}`),
      },
      toggle,
    ],
  };
  if (subtitle.length) panel.subtitle = subtitle;
  if (lines.length) panel.lines = lines;
  return panel;
}

const panel = phoenix.ui.addUserPanel({ title: "" });
panel.update(null);

// Only redraws when what is shown changed. JSON drops the handlers, so the ids go in beside it.
function render() {
  if (stopped) return;
  const next = buildPanel();
  const item = state?.item;
  const sig = next
    ? JSON.stringify(next) +
      [item.id, item.album?.id, ...(item.artists ?? []).map((a) => a.id)].join("|")
    : "null";
  if (sig === lastSig) return;
  lastSig = sig;
  panel.update(next);
}

phoenix.onUnload(() => {
  stopped = true;
  panel();
});

/// Whether Discord is in front; true where the runtime can't tell.
function inFront() {
  try {
    return phoenix.isForeground?.() !== false;
  } catch {
    return true;
  }
}

// One loop: re-read Spotify every POLL_MS while a track plays (IDLE_POLL_MS when nothing does),
// only while Discord is in front, and redraw every TICK_MS so the bar moves between reads.
(async () => {
  while (!stopped) {
    // Waiting on a session for the account in front: try again as soon as its short backoff ends.
    const every = noSessionFailures
      ? 0
      : state?.item && state.is_playing
        ? POLL_MS
        : IDLE_POLL_MS;
    // No token and inside the backoff window: don't poll the player, check again afterwards.
    if (Date.now() - lastPoll >= every && inFront() && (token || Date.now() >= tokenRetryAt)) {
      lastPoll = Date.now();
      await refresh();
    }
    render();
    await phoenix.sleep(TICK_MS);
  }
})();
