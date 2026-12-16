// @description Profil açılır penceresindeki rol listesini her zaman tamamen açık tutar.
// @version 1.0.0
// @author 1078973188718993418
// @platform desktop
// @permissions

"use strict";

const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's AlwaysExpandRoles patches the profile popout so its role list starts
// expanded. FourCord has the same switch built in (the profile roles hold), so
// this plugin only takes it while it is on and gives it back when it is off.
const expand = phoenix.ui?.expandProfileRoles;

if (typeof expand === "function") {
  let release = null;
  try {
    release = expand.call(phoenix.ui);
  } catch (e) {
    phoenix.log.warn("always-expand-roles: roller açılamadı", e);
  }
  phoenix.onUnload(() => {
    try {
      if (typeof release === "function") release();
    } catch (e) {
      phoenix.log.warn("always-expand-roles: bırakılamadı", e);
    }
    release = null;
  });
} else {
  // This build could not find the role list, so there is nothing to hold.
  phoenix.settings.define({
    unsupported: {
      type: "notice",
      variant: "danger",
      title: L("Desteklenmiyor", "Not Supported"),
      description: L(
        "Bu Discord sürümünde profil rol listesi bulunamadı, bu yüzden eklenti bir şey yapamıyor.",
        "This Discord build's profile role list could not be found, so the plugin can't do anything.",
      ),
    },
  });
  phoenix.log.warn("always-expand-roles: phoenix.ui.expandProfileRoles yok");
}
