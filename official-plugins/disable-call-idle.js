// @description Birebir aramada 3 dakika sonra otomatik atılmayı ve AFK sesli kanalına taşınmayı kapatır.
// @version 1.0.0
// @author 1078973188718993418
// @platform desktop

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Desktop Phoenix already knows both timers: the solo DM call disconnect after 3 minutes
// ("dmCall") and the server's AFK move and disconnect ("guildAfk"). Vencord patches the same two
// places, so this plugin only holds them off while it is on.
const TIMERS = ["dmCall", "guildAfk"];

const removers = [];

if (typeof phoenix.ui.disableCallIdle === "function") {
  for (const timer of TIMERS) {
    try {
      const remove = phoenix.ui.disableCallIdle(timer);
      if (typeof remove === "function") removers.push(remove);
    } catch (e) {
      phoenix.log.warn(`disable-call-idle: ${timer} kapatılamadı`, e);
    }
  }
} else {
  phoenix.log.warn("disable-call-idle: bu sürüm arama zaman aşımlarını kapatamıyor");
  phoenix.ui.toast(
    L(
      "Bu FourCord sürümü arama zaman aşımlarını kapatamıyor",
      "This FourCord version can't turn off the call idle timers",
    ),
  );
}

phoenix.onUnload(() => {
  for (const remove of removers.splice(0)) {
    try {
      remove();
    } catch (e) {
      phoenix.log.warn("disable-call-idle: geri alınamadı", e);
    }
  }
});
