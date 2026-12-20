// @name Aynı Kanalda Kal
// @description Son açık kanalı başlangıçta ve hesap değişiminde geri yükler.
// @version 1.0.1
// @platform desktop
// @permissions gateway-send
// @author 219652216095506433

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

const STORAGE_KEY = "KeepCurrentChannel_previousData";
const VOICE_STORAGE_KEY = "KeepCurrentChannel_voiceData";

let previousCache = null;
let voiceCache = null;
let isRestoring = false;
let restoreGeneration = 0;
let unloaded = false;
let removeChannelSelect = null;
let removeVoiceState = null;

function warn(message, error) {
  phoenix.log.warn("keep-current-channel: " + message, error);
}

function normalizeLocation(value) {
  if (!value || typeof value !== "object") return null;
  if (value.guildId !== null && typeof value.guildId !== "string") return null;
  if (value.channelId !== null && typeof value.channelId !== "string") return null;
  if (value.channelId === null && value.guildId !== "@favorites") return null;

  return {
    guildId: value.guildId,
    channelId: value.channelId,
  };
}

function sameLocation(a, b) {
  return !!a && !!b &&
    a.guildId === b.guildId &&
    a.channelId === b.channelId;
}

function savePrevious(location) {
  previousCache = location;
  phoenix.storage.set(STORAGE_KEY, location);
}

function saveVoice(location) {
  voiceCache = location;
  phoenix.storage.set(VOICE_STORAGE_KEY, location);

  // Keep Vencord's original key pointed at the voice channel while connected.
  savePrevious(location);
}

function clearVoice() {
  voiceCache = null;
  phoenix.storage.delete(VOICE_STORAGE_KEY);
}

async function sendNavigation(location, generation) {
  if (unloaded || generation !== restoreGeneration) return false;

  const guildId = location.guildId ?? "@me";
  const channelId = location.channelId ?? undefined;

  let sent = phoenix.navigation.transitionToGuild(guildId, channelId);
  if (sent) return true;

  // Phoenix drops a second navigation request made within 750 ms.
  await phoenix.sleep(800);

  if (unloaded || generation !== restoreGeneration) return false;

  sent = phoenix.navigation.transitionToGuild(guildId, channelId);
  return sent;
}

async function restoreLocation(location, generation) {
  try {
    if (!location) return false;

    if (location.guildId === "@favorites" && location.channelId === null) {
      return await sendNavigation(location, generation);
    }

    if (!location.channelId) return false;

    // The voice channel may not be in Phoenix's cache on the first startup frame.
    let exists = false;

    for (let attempt = 0; attempt < 6; attempt++) {
      if (unloaded || generation !== restoreGeneration) return false;

      if (phoenix.navigation.channelExists(location.channelId)) {
        exists = true;
        break;
      }

      if (attempt < 5) await phoenix.sleep(500);
    }

    if (!exists) return false;

    return await sendNavigation(location, generation);
  } catch (e) {
    warn(L("kanal açılamadı", "could not open the channel"), e);
    return false;
  }
}

async function restoreSavedLocation() {
  if (unloaded) return;

  const generation = ++restoreGeneration;
  isRestoring = true;

  try {
    // Voice state wins over the message-box channel selected for stream chat.
    const candidates = [];

    if (voiceCache) candidates.push(voiceCache);

    if (previousCache && !sameLocation(previousCache, voiceCache)) {
      candidates.push(previousCache);
    }

    for (const location of candidates) {
      if (await restoreLocation(location, generation)) return;

      if (unloaded || generation !== restoreGeneration) return;
    }
  } catch (e) {
    warn(
      L("önceki kanal geri yüklenemedi", "could not restore the previous channel"),
      e
    );
  } finally {
    if (generation === restoreGeneration) isRestoring = false;
  }
}

// Phoenix's navigation observer only follows channels with a message box.
// Keep this as the fallback while the outgoing voice state tracks actual voice channels.
try {
  removeChannelSelect = phoenix.navigation.onChannelSelect((location) => {
    try {
      const normalized = normalizeLocation(location);
      if (!normalized || unloaded) return;

      // A real user selection cancels a pending restore attempt.
      restoreGeneration++;
      isRestoring = false;

      savePrevious(normalized);
    } catch (e) {
      warn(
        L("kanal değişikliği kaydedilemedi", "could not save the channel change"),
        e
      );
    }
  });
} catch (e) {
  warn(
    L(
      "kanal değişikliği dinleyicisi başlatılamadı",
      "could not start the channel-change listener"
    ),
    e
  );
}

// Opcode 4 carries the actual voice channel, which navigation.current() does not report.
try {
  removeVoiceState = phoenix.gateway?.onSend?.(4, (payload) => {
    try {
      if (
        unloaded ||
        !payload ||
        !Object.prototype.hasOwnProperty.call(payload, "channel_id")
      ) return;

      // The user disconnected from voice.
      if (payload.channel_id === null) {
        if (voiceCache) clearVoice();
        return;
      }

      if (
        typeof payload.channel_id !== "string" ||
        !payload.channel_id
      ) return;

      if (
        payload.guild_id !== null &&
        typeof payload.guild_id !== "string"
      ) return;

      const location = {
        guildId: payload.guild_id,
        channelId: payload.channel_id,
      };

      restoreGeneration++;
      isRestoring = false;

      saveVoice(location);
    } catch (e) {
      warn(
        L("ses kanalı değişikliği kaydedilemedi", "could not save the voice channel change"),
        e
      );
    }
  });

  if (!removeVoiceState) {
    warn(
      L(
        "ses durumu izleme API'si bu sürümde yok",
        "voice-state observation is unavailable in this build"
      )
    );
  }
} catch (e) {
  warn(
    L("ses kanalı izleyicisi başlatılamadı", "could not start the voice channel observer"),
    e
  );
}

try {
  phoenix.onAccountSwitch(() => {
    try {
      void restoreSavedLocation();
    } catch (e) {
      warn(
        L(
          "hesap değişiminde kanal geri yüklenemedi",
          "could not restore the channel after account switching"
        ),
        e
      );
    }
  });
} catch (e) {
  warn(
    L(
      "hesap değişimi dinleyicisi başlatılamadı",
      "could not start the account-switch listener"
    ),
    e
  );
}

// Read the last regular and voice destinations, then prefer the voice channel.
try {
  previousCache = normalizeLocation(
    phoenix.storage.get(STORAGE_KEY)
  );

  voiceCache = normalizeLocation(
    phoenix.storage.get(VOICE_STORAGE_KEY)
  );

  if (!previousCache && voiceCache) {
    savePrevious(voiceCache);
  }

  if (!previousCache && !voiceCache) {
    const current = normalizeLocation(
      phoenix.navigation.current()
    );

    if (current) savePrevious(current);
  }

  void restoreSavedLocation();
} catch (e) {
  warn(
    L("kayıtlı kanal bilgileri okunamadı", "could not read the saved channel locations"),
    e
  );
}

phoenix.onUnload(() => {
  try {
    unloaded = true;
    restoreGeneration++;
    isRestoring = false;

    removeChannelSelect?.();
    removeVoiceState?.();
  } catch (e) {
    warn(
      L("izleyiciler kapatılamadı", "could not stop the observers"),
      e
    );
  }
});

// NOT PORTED:
// - Detecting the voice channel when this plugin is first enabled while already connected:
//   phoenix.d.ts exposes outgoing opcode 4, but no current voice-state getter or incoming
//   voice-state store. The plugin learns it on the next outgoing voice-state update.
// - Preventing the default home redirect during account switching: there is no pre-navigation
//   veto hook, so the home view may briefly appear before the saved voice channel is restored.