// @description Metin dosyası eklerinin önizlemesine, dosyanın içeriğini panoya kopyalayan bir düğme ekler.
// @version 1.1.0
// @author 1078973188718993418
// @platform desktop
// @permissions http gateway

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord's icons: Discord's copy icon, its check mark and the no-entry sign.
const COPY_ICON =
  '<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M3 16a1 1 0 0 1-1-1v-5a8 8 0 0 1 8-8h5a1 1 0 0 1 1 1v.5a.5.5 0 0 1-.5.5H10a6 6 0 0 0-6 6v5.5a.5.5 0 0 1-.5.5H3Z"/><path fill="currentColor" d="M6 18a4 4 0 0 0 4 4h8a4 4 0 0 0 4-4v-4h-3a5 5 0 0 1-5-5V6h-4a4 4 0 0 0-4 4v8Z"/><path fill="currentColor" d="M21.73 12a3 3 0 0 0-.6-.88l-4.25-4.24a3 3 0 0 0-.88-.61V9a3 3 0 0 0 3 3h2.73Z"/></svg>';
const CHECK_ICON =
  '<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M21.7 5.3a1 1 0 0 1 0 1.4l-12 12a1 1 0 0 1-1.4 0l-6-6a1 1 0 1 1 1.4-1.4L9 16.58l11.3-11.3a1 1 0 0 1 1.4 0Z"/></svg>';
const NO_ENTRY_ICON =
  '<svg width="18" height="18" viewBox="0 0 24 24"><path fill="currentColor" d="M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20Zm-5-11a1 1 0 1 0 0 2h10a1 1 0 1 0 0-2H7Z" fill-rule="evenodd"/></svg>';

const LABEL_COPY = L("Dosya İçeriğini Kopyala", "Copy File Contents");
const LABEL_COPIED = L("Kopyalandı!", "Copied!");
const LABEL_TOO_LARGE = L("Dosya kopyalanamayacak kadar büyük", "File too large to copy");

// Vencord refuses a file whose preview Discord cut short (bytesLeft > 0). The
// runtime can't read how much the preview shows, so files over Discord's
// preview limit count as cut short.
const MAX_BYTES = 1024 * 1024;
// Vencord shows the check mark for two seconds.
const COPIED_MS = 2000;

const TEXT_TYPES = new Set([
  "application/json",
  "application/xml",
  "application/javascript",
  "application/x-javascript",
  "application/x-sh",
  "application/x-yaml",
  "application/yaml",
  "application/toml",
  "application/sql",
  "application/x-httpd-php",
  "image/svg+xml",
]);

const TEXT_EXTENSIONS = new Set([
  "txt", "text", "log", "md", "markdown", "json", "jsonc", "xml", "yml", "yaml", "toml", "ini", "cfg",
  "conf", "csv", "tsv", "html", "htm", "css", "scss", "less", "js", "mjs", "cjs", "jsx", "ts", "tsx",
  "py", "rb", "rs", "go", "java", "kt", "c", "h", "cpp", "hpp", "cs", "php", "sh", "bash", "bat",
  "ps1", "lua", "sql", "diff", "patch", "env", "gitignore", "svg", "srt", "vtt",
]);

function isTextFile(attachment) {
  if (!attachment || typeof attachment.url !== "string") return false;
  const type = String(attachment.content_type ?? "").split(";")[0].trim().toLowerCase();
  if (type.startsWith("text/") || TEXT_TYPES.has(type)) return true;
  const name = String(attachment.filename ?? "").toLowerCase();
  const dot = name.lastIndexOf(".");
  return dot >= 0 && TEXT_EXTENSIONS.has(name.slice(dot + 1));
}

function tooLarge(attachment) {
  return typeof attachment.size === "number" && attachment.size > MAX_BYTES;
}

// Discord numbers the text previews of a message from 0 in attachment order,
// counting only the attachments it previews as text.
function previewedAttachment(messageId, index) {
  let message = null;
  try {
    message = phoenix.stores?.message?.(null, messageId) ?? null;
  } catch (e) {
    phoenix.log.warn("copy-file-contents: mesaj okunamadı", e);
  }
  const list = Array.isArray(message?.attachments) ? message.attachments : [];
  const texts = list.filter(isTextFile);
  return texts[index] ?? list[index] ?? null;
}

// Previews showing the check mark, and files being downloaded, so a press
// during either does nothing, as in Vencord.
const copied = new Set();
const busy = new Set();
let unloaded = false;

async function copyPreview(button, messageId, index) {
  const key = `${messageId}:${index}`;
  if (copied.has(key) || busy.has(key)) return;
  const attachment = previewedAttachment(messageId, index);
  if (!attachment?.url) {
    phoenix.log.warn(`copy-file-contents: ${key} eki bulunamadı`);
    return;
  }
  if (tooLarge(attachment)) {
    button.setFor?.(messageId, index, { label: LABEL_TOO_LARGE, icon: NO_ENTRY_ICON });
    return;
  }
  busy.add(key);
  try {
    const res = await phoenix.fetch(attachment.url);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    phoenix.ui.copy(res.text());
    phoenix.ui.toast(L("Panoya kopyalandı!", "Copied to clipboard!"));
  } catch (e) {
    phoenix.log.warn("copy-file-contents: dosya kopyalanamadı", e);
    phoenix.ui.toast(L("Dosya içeriği kopyalanamadı", "Couldn't copy the file contents"));
    return;
  } finally {
    busy.delete(key);
  }
  if (unloaded) return;
  copied.add(key);
  button.setFor?.(messageId, index, { label: LABEL_COPIED, icon: CHECK_ICON });
  await phoenix.sleep(COPIED_MS);
  copied.delete(key);
  if (!unloaded) button.setFor?.(messageId, index);
}

let remove = null;

if (typeof phoenix.ui.addFilePreviewButton === "function") {
  const button = phoenix.ui.addFilePreviewButton({
    label: LABEL_COPY,
    icon: COPY_ICON,
    onPress: ({ messageId, attachmentIndex }) => copyPreview(button, messageId, attachmentIndex),
  });
  remove = button;
} else {
  // Older runtimes have no preview button: the copy lives in the message menu.
  phoenix.log.warn("copy-file-contents: önizleme düğmesi yok, mesaj menüsü kullanılıyor");
  const textAttachments = (ctx) => {
    let message = ctx.message;
    if (!Array.isArray(message?.attachments) && ctx.channelId && phoenix.stores?.message) {
      try {
        message = phoenix.stores.message(ctx.channelId, ctx.messageId) ?? message;
      } catch (e) {
        phoenix.log.warn("copy-file-contents: mesaj okunamadı", e);
      }
    }
    const list = message?.attachments;
    return Array.isArray(list) ? list.filter(isTextFile) : [];
  };
  remove = phoenix.ui.addMessageAction({
    label: LABEL_COPY,
    visible: (ctx) => textAttachments(ctx).length > 0,
    async onPress(ctx) {
      const files = textAttachments(ctx);
      if (!files.length) return;
      let file = files[0];
      if (files.length > 1) {
        const picked = await phoenix.ui.choose({
          title: L("Hangi dosya kopyalansın?", "Which file should be copied?"),
          options: files.map((f) => f.filename ?? f.url),
        });
        if (picked < 0 || picked >= files.length) return;
        file = files[picked];
      }
      if (tooLarge(file)) {
        phoenix.ui.toast(LABEL_TOO_LARGE);
        return;
      }
      try {
        const res = await phoenix.fetch(file.url);
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        phoenix.ui.copy(res.text());
        phoenix.ui.toast(L("Panoya kopyalandı!", "Copied to clipboard!"));
      } catch (e) {
        phoenix.log.warn("copy-file-contents: dosya kopyalanamadı", e);
        phoenix.ui.toast(L("Dosya içeriği kopyalanamadı", "Couldn't copy the file contents"));
      }
    },
  });
}

phoenix.onUnload(() => {
  unloaded = true;
  remove?.();
  copied.clear();
  busy.clear();
});
