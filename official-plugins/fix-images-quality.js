// @description Görselleri sohbette daha yüksek çözünürlükte yükler; isteğe bağlı olarak orijinal dosyayı getirir.
// @version 1.1.0
// @author 1078973188718993418
// @platform desktop

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord changes the source of the image component. Desktop Phoenix builds and fetches
// attachment images itself, so the runtime applies the same rules there
// (`phoenix.ui.fixImageQuality`):
// - Off (default): a chat image is drawn at the attachment's own size, scaled down to at most
//   2000 x 1200 pixels, instead of the size of the box it fills (the media URL builder is
//   hooked, so the proxy is never asked for more than was uploaded). The image viewer always
//   loads the original from the CDN. `animated` is set to whether the image is not frozen, and a
//   frozen GIF gets `format=webp`, as Vencord does.
// - On: chat images load the original from Discord's CDN too.
// Where the URL builder cannot be found (builds before 2.0.101505, non-Windows), chat images
// keep the size Discord draws them at; the viewer rule still applies.

const settings = phoenix.settings.define({
  about: {
    type: "notice",
    title: L("Varsayılan davranış", "The default behaviour"),
    description: L(
      "Sohbette, optimize edilmiş ama tam çözünürlüklü görseller yüklenir. Görsel penceresinde orijinal görsel yüklenir. Sohbette orijinal görseli de açabilirsin; ancak şunlara dikkat et: Sohbetteki hareketli görseller (GIF, WebP vb.) uygulama odakta olmasa bile sürekli oynar ve takılmalara yol açabilir.",
      "In chat, optimised but full resolution images are loaded. In the image modal, the original image is loaded. You can also enable the original image in chat, but beware of the following caveats: animated images (GIF, WebP, etc.) in chat will always animate, regardless of whether the app is focused, and it may cause lag.",
    ),
  },
  originalImagesInChat: {
    type: "switch",
    title: L("Sohbette Orijinal Görsel", "Original Images in Chat"),
    description: L(
      "Sohbette de orijinal görseli yükle. UYARI: Yukarıdaki uyarıları oku",
      "Also load the original image in Chat. WARNING: Read the caveats above",
    ),
    default: false,
    onChange: (value) => hold(value),
  },
});

let release = null;
let unloaded = false;

function hold(original) {
  if (unloaded) return;
  try {
    release?.();
  } catch (e) {
    phoenix.log.warn("fix-images-quality: eski ayar geri alınamadı", e);
  }
  release = null;
  if (typeof phoenix.ui.fixImageQuality !== "function") {
    phoenix.log.warn("fix-images-quality: bu sürüm görsel kalitesini değiştiremiyor");
    return;
  }
  try {
    release = phoenix.ui.fixImageQuality({ original: !!original });
  } catch (e) {
    phoenix.log.error("fix-images-quality: görsel kalitesi değiştirilemedi", e);
  }
}

hold(settings.originalImagesInChat);

phoenix.onUnload(() => {
  unloaded = true;
  try {
    release?.();
  } catch (e) {
    phoenix.log.warn("fix-images-quality: geri alınamadı", e);
  }
  release = null;
});
