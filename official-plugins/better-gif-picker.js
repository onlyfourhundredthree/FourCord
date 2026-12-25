// @description GIF seçici varsayılan olarak Favoriler kategorisinde açılır.
// @version 1.0.1
// @author 1078973188718993418
// @platform desktop

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's BetterGifPicker: the picker's start state (`resultType: null`, the category grid)
// becomes Favorites. Desktop Phoenix opens the picker on the same grid; while this plugin holds
// `phoenix.gifPicker.openFavoritesFirst`, every open of the picker that lands on the grid opens its
// Favorites tile, as a click on it does. The back arrow still leads to the grid for that open. No
// settings, as in Vencord.
let remove = null;

const open = phoenix.gifPicker?.openFavoritesFirst;
if (typeof open === "function") {
  try {
    const remover = open();
    if (typeof remover === "function") remove = remover;
  } catch (e) {
    phoenix.log.warn("better-gif-picker: favoriler açılamadı", e);
  }
} else {
  phoenix.log.warn("better-gif-picker: bu sürüm GIF seçiciyi Favorilerde açamıyor");
  phoenix.ui.toast(
    L(
      "Bu FourCord sürümü GIF seçiciyi Favorilerde açamıyor",
      "This FourCord version can't open the GIF picker on Favorites",
    ),
  );
}

phoenix.onUnload(() => {
  if (!remove) return;
  try {
    remove();
  } catch (e) {
    phoenix.log.warn("better-gif-picker: geri alınamadı", e);
  }
  remove = null;
});
