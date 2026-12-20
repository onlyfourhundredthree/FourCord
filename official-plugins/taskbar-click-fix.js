// @description Ses kanalındayken görev çubuğundan tıklanınca Discord'un açılıp hemen küçülmesini engeller (Discord hatası için geçici düzeltme).
// @version 1.0.0
// @author 1078973188718993418
// @platform desktop

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// During a call, Discord activates its window at mouse-down on the taskbar button, so at
// mouse-up the taskbar sees it active and minimizes it. While this plugin holds the fix, the
// window ignores a minimize that arrives right after it was activated.
let remove = null;

if (typeof phoenix.ui.fixTaskbarRestore === "function") {
  try {
    const remover = phoenix.ui.fixTaskbarRestore();
    if (typeof remover === "function") remove = remover;
  } catch (e) {
    phoenix.log.warn("taskbar-click-fix: düzeltme açılamadı", e);
  }
} else {
  phoenix.log.warn("taskbar-click-fix: bu sürüm görev çubuğu düzeltmesini desteklemiyor");
  phoenix.ui.toast(
    L(
      "Bu FourCord sürümü görev çubuğu tıklama düzeltmesini desteklemiyor (yalnızca Windows)",
      "This FourCord version doesn't support the taskbar click fix (Windows only)",
    ),
  );
}

phoenix.onUnload(() => {
  if (!remove) return;
  try {
    remove();
  } catch (e) {
    phoenix.log.warn("taskbar-click-fix: geri alınamadı", e);
  }
  remove = null;
});
