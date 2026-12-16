// @description Mesaj kutusunun sağ altına canlı karakter sayacı ekler: yazdıkça sayı/sınır görünür, sınıra yaklaştıkça renk değişir, metin seçiliyken seçilen/sayı/sınır gösterilir.
// @version 2.0.0
// @author 1078973188718993418
// @platform desktop
// @permissions discord-read

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's characterCounter: a counter in the message box's bottom right corner
// that reads `selected/count/max`, where the selected part only shows while some
// text of the focused box is selected. The runtime tells this plugin what the box
// holds (phoenix.ui.onComposerChange) and draws what it sends back
// (phoenix.ui.addComposerLabel) 12px high, 4px above the bottom and 11px from the
// right of the box, over it and out of its layout, like Vencord's CSS.

const settings = phoenix.settings.define({
  colorEffects: {
    type: "switch",
    title: L("Renk Efektleri", "Color Effects"),
    description: L(
      "Karakter sınırına yaklaştıkça sarı/kırmızı renklendirmeyi etkinleştir",
      "Enable yellow/red colouring as you get closer to the character limit",
    ),
    default: true,
    onChange: () => render(),
  },
});

// Vencord's colours as 32-bit ARGB: text-muted, yellow-330, orange-330, red-360,
// primary-330, and brand-500 for the selected count.
const COLORS = {
  muted: 0xff949ba4,
  yellow: 0xfff0b232,
  orange: 0xfff57731,
  red: 0xffda373c,
  primary: 0xffb5bac1,
  brand: 0xff5865f2,
};

function counterColor(percentage) {
  if (!settings.colorEffects) return COLORS.primary;
  if (percentage < 50) return COLORS.muted;
  if (percentage < 75) return COLORS.yellow;
  if (percentage < 90) return COLORS.orange;
  return COLORS.red;
}

// Only full Nitro (premium_type 2) gets 4000 characters. null until the app's own
// user record has been read, when the free limit is shown.
let premiumType = null;
let refreshing = false;
let unloaded = false;

async function refreshPremium() {
  if (refreshing || unloaded) return;
  refreshing = true;
  try {
    const me = await phoenix.discord.me();
    if (!unloaded && me) {
      premiumType = me.premium_type ?? 0;
      render();
    }
  } catch (e) {
    // The app has not made a request of its own yet; the next change retries.
    phoenix.log.warn("character-counter: kullanıcı okunamadı", e);
  } finally {
    refreshing = false;
  }
}

const charMax = () => (premiumType === 2 ? 4000 : 2000);

// What the message box last held, as phoenix.ui.onComposerChange gave it.
let box = null;
let label = null;

function render() {
  if (!label || unloaded) return;
  // Vencord draws nothing for an empty box.
  if (!box || !box.text.length) {
    label.update({ parts: [] });
    return;
  }
  const count = box.text.length;
  const max = charMax();
  const color = counterColor((count / max) * 100);
  // `selectionchange` counts the selected text, which only shows while the box has focus.
  const selected = box.focused ? Math.max(0, box.selectionEnd - box.selectionStart) : 0;
  const parts = [];
  if (selected > 0) {
    parts.push({ text: String(selected), color: COLORS.brand }, { text: "/", color });
  }
  parts.push({ text: String(count), color }, { text: "/", color }, { text: String(max), color });
  label.update({ parts });
}

let stop = null;

if (
  typeof phoenix.ui?.onComposerChange !== "function" ||
  typeof phoenix.ui?.addComposerLabel !== "function"
) {
  phoenix.log.warn(
    "character-counter: bu sürümde mesaj kutusu okunamıyor ya da çizilemiyor, sayaç gösterilmeyecek",
  );
} else {
  label = phoenix.ui.addComposerLabel({ parts: [] });
  stop = phoenix.ui.onComposerChange((state) => {
    box = state;
    if (premiumType === null) refreshPremium();
    render();
  });
  refreshPremium();
  phoenix.onAccountSwitch(() => {
    premiumType = null;
    refreshPremium();
  });
}

phoenix.onUnload(() => {
  unloaded = true;
  stop?.();
  label?.();
});
