// @description Ses kanalındayken görev çubuğu veya Alt+Tab ile geçince Discord'un küçültülmüş kalıp uyarı sesi çıkarmasını engeller (Discord hatası için geçici düzeltme).
// @version 1.1.0
// @author 1078973188718993418
// @platform desktop
// @min-fourcord 2026.12.20.2014

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// During a call, the restore that comes with a taskbar click or Alt+Tab onto the minimized
// Discord window is lost: the window becomes foreground but stays minimized, so keys beep and
// only a second click opens it. While this plugin holds the fix, such a window is restored.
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
