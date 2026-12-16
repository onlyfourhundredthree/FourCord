// @description Metin dosyası eklerinin mesaj menüsüne, dosyanın içeriğini panoya kopyalayan bir satır ekler.
// @version 1.0.0
// @author 1078973188718993418
// @platform desktop
// @permissions http gateway

"use strict";

// Every text the user sees goes through L, so the plugin follows the interface
// language. The runtime reloads it when that language changes.
const EN = phoenix.language?.() === "en";
const L = (tr, en) => (EN ? en : tr);

// Vencord adds a button to Discord's text preview and refuses files the preview cut
// short ("File too large to copy"). FourCord has no hook into the preview, so the
// copy lives in the message menu and applies the same rule with this size cap.
const MAX_BYTES = 1024 * 1024;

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

function textAttachments(ctx) {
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
}

// Files being copied, so a second press on the same one does nothing while it downloads.
const busy = new Set();

async function copyFile(attachment) {
  if (busy.has(attachment.url)) return;
  if (typeof attachment.size === "number" && attachment.size > MAX_BYTES) {
    phoenix.ui.toast(L("Dosya kopyalanamayacak kadar büyük", "File too large to copy"));
    return;
  }
  busy.add(attachment.url);
  try {
    const res = await phoenix.fetch(attachment.url);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const text = res.text();
    phoenix.ui.copy(text);
    phoenix.ui.toast(L("Panoya kopyalandı!", "Copied to clipboard!"));
  } catch (e) {
    phoenix.log.warn("copy-file-contents: dosya kopyalanamadı", e);
    phoenix.ui.toast(L("Dosya içeriği kopyalanamadı", "Couldn't copy the file contents"));
  } finally {
    busy.delete(attachment.url);
  }
}

const removeAction = phoenix.ui.addMessageAction({
  label: L("Dosya İçeriğini Kopyala", "Copy File Contents"),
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
    await copyFile(file);
  },
});

phoenix.onUnload(() => {
  removeAction?.();
  busy.clear();
});
