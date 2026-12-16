// @description Sesli görüşmede ne kadar süredir bağlı olduğunu gösteren bir sayaç ekler.
// @version 1.0.0
// @author FourCord (Vencord'daki CallTimer eklentisinden uyarlandı)
// @platform desktop
// @permissions gateway

"use strict";

const settings = phoenix.settings.define({
  format: {
    type: "select",
    title: "Sayaç biçimi",
    description: "Geçen sürenin nasıl yazılacağı.",
    options: [
      { value: "stopwatch", label: "Kronometre (1g 02:05:09)" },
      { value: "human", label: "Okunur (1g 2sa 5dk 9sn)" },
    ],
    default: "stopwatch",
  },
});

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/// `ms` as Vencord's CallTimer writes it: `02:05:09` or `2sa 5dk 9sn`, with
/// days in front once there are any.
function formatDuration(ms, human) {
  const days = Math.floor(ms / DAY);
  const hours = Math.floor((ms % DAY) / HOUR);
  const minutes = Math.floor((ms % HOUR) / MINUTE);
  const seconds = Math.floor((ms % MINUTE) / SECOND);
  const prefix = days > 0 ? `${days}g ` : "";

  if (!human) {
    const pad = (n) => String(n).padStart(2, "0");
    return `${prefix}${pad(hours)}:${pad(minutes)}:${pad(seconds)}`;
  }
  const parts = [];
  if (days > 0 || hours > 0) parts.push(`${hours}sa`);
  if (days > 0 || hours > 0 || minutes > 0) parts.push(`${minutes}dk`);
  parts.push(`${seconds}sn`);
  return prefix + parts.join(" ");
}

let me = phoenix.currentUserId();
/// READY's session. A voice state from another session is another device
/// taking the call, which ends it here.
let session = null;
let channel = null;
let started = 0;
/// Bumped whenever a call starts or ends, so an older tick loop stops.
let generation = 0;
let panel = null;

function draw() {
  const elapsed = Math.max(0, Date.now() - started);
  const spec = {
    title: "Sesli görüşmede",
    subtitle: formatDuration(elapsed, settings.format === "human"),
  };
  if (panel) {
    panel.update(spec);
  } else {
    panel = phoenix.ui.addUserPanel(spec);
  }
  return elapsed;
}

function hide() {
  if (panel) {
    panel();
    panel = null;
  }
}

async function tick(mine) {
  while (mine === generation && started) {
    const elapsed = draw();
    await phoenix.sleep(SECOND - (elapsed % SECOND));
  }
}

function follow(next) {
  if (next === channel) return;
  channel = next;
  generation++;
  if (channel) {
    started = Date.now();
    tick(generation);
  } else {
    started = 0;
    hide();
  }
}

phoenix.on(phoenix.gateway.ready, (ready) => {
  me = ready.user?.id ?? me;
  session = ready.session_id ?? null;
});

const voiceStateUpdate = phoenix.gateway.voiceStateUpdate;
if (voiceStateUpdate) {
  phoenix.on(voiceStateUpdate, (state) => {
    me = me ?? phoenix.currentUserId();
    if (!state || state.user_id !== me) return;
    const elsewhere = session && state.session_id && state.session_id !== session;
    follow(elsewhere ? null : state.channel_id ?? null);
  });
} else {
  phoenix.log.warn("Bu Discord sürümünde VOICE_STATE_UPDATE bulunamadı, sayaç çalışmayacak.");
}

phoenix.onAccountSwitch((id) => {
  me = id;
  follow(null);
});

phoenix.onUnload(() => {
  generation++;
  started = 0;
  hide();
});
