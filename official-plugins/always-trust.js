// @description Can sıkan güvenilmeyen alan adı ve şüpheli dosya pencerelerini kaldırır.
// @version 1.0.1
// @author 1078973188718993418
// @platform desktop

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's AlwaysTrust: `domain` makes MaskedLinkStore.isTrustedDomain answer true, so no
// "Leaving Discord" dialog asks before a web link opens, and `file` makes the suspicious download
// check answer null, so no "Potentially Dangerous Download" warning shows. Desktop Phoenix has
// both checks natively; `phoenix.ui.alwaysTrust` skips one while it is held. Protocol links and
// blocked domains keep their checks, as with Vencord. `domain` also covers web links an app opens
// through RPC, as Vencord's store patch does. Both apply at once, no restart needed.
const KINDS = ["domain", "file"];

// The remover for each check this plugin holds off, by kind.
const held = new Map();

function apply(kind, on) {
  if (!on) {
    const remove = held.get(kind);
    held.delete(kind);
    if (remove) {
      try {
        remove();
      } catch (e) {
        phoenix.log.warn(`always-trust: ${kind} geri alınamadı`, e);
      }
    }
    return;
  }
  if (held.has(kind) || typeof phoenix.ui.alwaysTrust !== "function") return;
  try {
    const remove = phoenix.ui.alwaysTrust(kind);
    if (typeof remove === "function") held.set(kind, remove);
  } catch (e) {
    phoenix.log.warn(`always-trust: ${kind} kapatılamadı`, e);
  }
}

const settings = phoenix.settings.define({
  domain: {
    type: "switch",
    title: L("Alan adı penceresi", "Domain popup"),
    description: L(
      "Bağlantı açarken çıkan güvenilmeyen alan adı (\"Discord'dan ayrılıyorsun\") penceresini kaldırır.",
      "Remove the untrusted domain popup when opening links"
    ),
    default: true,
    onChange: (value) => apply("domain", value),
  },
  file: {
    type: "switch",
    title: L("Dosya penceresi", "File popup"),
    description: L(
      "Bağlantı açarken çıkan \"Tehlikeli Olabilecek İndirme\" penceresini kaldırır.",
      "Remove the 'Potentially Dangerous Download' popup when opening links"
    ),
    default: true,
    onChange: (value) => apply("file", value),
  },
});

if (typeof phoenix.ui.alwaysTrust === "function") {
  for (const kind of KINDS) apply(kind, settings[kind]);
} else {
  phoenix.log.warn("always-trust: bu sürüm bağlantı denetimlerini kapatamıyor");
  phoenix.ui.toast(
    L(
      "Bu FourCord sürümü bağlantı denetimlerini kapatamıyor",
      "This FourCord version can't turn off the link checks",
    ),
  );
}

phoenix.onUnload(() => {
  for (const kind of KINDS) apply(kind, false);
});
