// @description Mesajın karakter sayısını sınırla karşılaştırır: gönderirken sınırı aşan mesajı uyarıyla durdurur, /charcount ile metni önceden sayar.
// @version 1.0.0
// @author 1078973188718993418
// @platform desktop
// @permissions messages discord-read

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord draws a live counter inside the message box. FourCord has no way to read
// the box's text while it is being typed (only when it is sent), so this port checks
// the text at send time and offers a `/charcount` command to measure a text on demand.

const settings = phoenix.settings.define({
  colorEffects: {
    type: "switch",
    title: L("Renk Efektleri", "Color Effects"),
    description: L(
      "Karakter sınırına yaklaştıkça sarı/kırmızı renklendirmeyi etkinleştir",
      "Enable yellow/red colouring as you get closer to the character limit",
    ),
    default: true,
  },
});

// Same thresholds as Vencord, as 32-bit ARGB (text-muted, yellow, orange, red, primary).
const COLORS = {
  muted: 0xff949ba4,
  yellow: 0xfff0b232,
  orange: 0xfff57731,
  red: 0xffda373c,
  primary: 0xffb5bac1,
};

function counterColor(percentage) {
  if (!settings.colorEffects) return COLORS.primary;
  if (percentage < 50) return COLORS.muted;
  if (percentage < 75) return COLORS.yellow;
  if (percentage < 90) return COLORS.orange;
  return COLORS.red;
}

// The signed-in user's Nitro tier decides the limit: only full Nitro (premium_type 2)
// gets 4000 characters. null until the app's own user record has been read.
let premiumType = null;
let refreshing = false;
let unloaded = false;

async function refreshPremium() {
  if (refreshing || unloaded) return;
  refreshing = true;
  try {
    const me = await phoenix.discord.me();
    if (!unloaded && me) premiumType = me.premium_type ?? 0;
  } catch (e) {
    // The app has not made a request of its own yet; the next send or command retries.
    phoenix.log.warn("character-counter: kullanıcı okunamadı", e);
  } finally {
    refreshing = false;
  }
}

function knownMax() {
  if (premiumType === null) return null;
  return premiumType === 2 ? 4000 : 2000;
}

phoenix.onAccountSwitch(() => {
  premiumType = null;
  refreshPremium();
});
refreshPremium();

function show(count, max, over) {
  const percentage = (count / max) * 100;
  phoenix.ui.notify({
    title: over
      ? L(`Mesaj çok uzun: ${count}/${max}`, `Message too long: ${count}/${max}`)
      : L(`Karakter: ${count}/${max}`, `Characters: ${count}/${max}`),
    body: over
      ? L(
          `Mesaj gönderilmedi, ${count - max} karakter kısaltman gerekiyor.`,
          `The message was not sent, shorten it by ${count - max} characters.`,
        )
      : undefined,
    accent: counterColor(percentage),
    durationMs: over ? 6000 : 4000,
  });
}

const removeSend = phoenix.messages.onSend((text) => {
  const max = knownMax();
  if (max === null) {
    // Unknown tier: let Discord decide, and learn it for the next message.
    refreshPremium();
    return;
  }
  if (text.length <= max) return;
  show(text.length, max, true);
  return false;
});

const removeCommand = phoenix.commands.register({
  name: "charcount",
  description: L(
    "Bir metnin karakter sayısını sınırla birlikte gösterir",
    "Shows a text's character count against the limit",
  ),
  options: [
    {
      name: "text",
      description: L("Sayılacak metin", "The text to count"),
      type: "text",
      required: true,
    },
  ],
  execute(args, ctx) {
    const given = ctx?.options?.text;
    const text = typeof given === "string" ? given : args ?? "";
    refreshPremium();
    // Without a known tier the free limit is the one to compare with.
    const max = knownMax() ?? 2000;
    show(text.length, max, false);
    ctx?.reply?.(`${text.length}/${max}`);
  },
});

phoenix.onUnload(() => {
  unloaded = true;
  removeSend?.();
  removeCommand?.();
});
