//! Bulut Yedekleme: the settings backup kept on the FourCord site, tied to the
//! Discord account in front, the way Vencord Cloud keeps its settings sync.
//!
//! Linking goes through Discord's own authorize screen ([`discord::authorize`],
//! scope `identify`): Phoenix's session asks Discord for an OAuth2 `code`, and
//! only that code goes to the site, which swaps it for the account's id and
//! hands this computer a secret of its own. The user's Discord token never
//! leaves Discord. The secret is kept in `home/cloud/<user id>.json`, a folder
//! no backup, plugin API or theme reaches, and the site stores only its hash.
//!
//! What goes up is [`backup::export_with`]'s cloud backup: settings, enabled
//! plugins, themes and, when the user asks, plugin data. The message logger's
//! log, the launcher config, secret settings and the remote-access flags
//! never go up and are never overwritten by a restore.

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   Control,
   community,
   discord::{
      self,
      Authorization,
      DiscordError,
   },
   fetch,
   i18n::{
      t,
      tf,
   },
};
use serde::{
   Deserialize,
   Serialize,
};
use serde_json::Value;
use sha2::{
   Digest as _,
   Sha256,
};

use crate::{
   backup,
   modal::{
      self,
      ChoiceOption,
      ModalSection,
   },
};

/// The largest upload the site takes.
const MAX_UPLOAD: usize = 4 * 1024 * 1024;
/// How often the auto backup looks at the settings. A change must still be
/// there at the next look, so a burst of edits is one upload.
const TICK: Duration = Duration::from_secs(20);
/// How long the auto backup waits after a failed upload.
const RETRY: Duration = Duration::from_secs(300);
/// How long a question waits for an answer.
const ASK: Duration = Duration::from_secs(180);

/// What this computer keeps for one linked Discord account.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
   secret:      String,
   id:          String,
   name:        String,
   #[serde(default)]
   avatar:      Option<String>,
   /// Upload after the settings change.
   #[serde(default)]
   auto:        bool,
   /// Include the plugins' own data (never the message log).
   #[serde(default)]
   plugin_data: bool,
   /// The fingerprint of what the cloud last had from or for this computer.
   /// Auto backup only runs once there is one, so linking never overwrites
   /// another computer's backup.
   #[serde(default)]
   synced:      Option<String>,
}

/// What the site says about the account's backup.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Remote {
   Unknown,
   Loading,
   Missing,
   Found { updated: String, size: u64 },
   Failed(String),
}

struct Live {
   user:       Option<u64>,
   saved:      Option<Saved>,
   remote:     Remote,
   busy:       Option<&'static str>,
   /// The fingerprint the last look found changed.
   pending:    Option<String>,
   retry_at:   Option<Instant>,
   /// A restore wrote files the running plugins still hold in memory, so
   /// nothing goes up until Discord restarts.
   restored:   bool,
}

static LIVE: Mutex<Live> = Mutex::new(Live {
   user:     None,
   saved:    None,
   remote:   Remote::Unknown,
   busy:     None,
   pending:  None,
   retry_at: None,
   restored: false,
});

fn live() -> MutexGuard<'static, Live> {
   LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// The file this computer keeps
// ---------------------------------------------------------------------------

fn file(home: &Path, user: u64) -> PathBuf {
   home.join("cloud").join(format!("{user}.json"))
}

fn load(home: &Path, user: u64) -> Option<Saved> {
   let saved: Saved = serde_json::from_str(&fs::read_to_string(file(home, user)).ok()?).ok()?;
   (saved.id == user.to_string() && !saved.secret.is_empty()).then_some(saved)
}

/// Written aside and moved, so a crash never leaves a half-written secret.
fn save(home: &Path, user: u64, saved: &Saved) -> Result<(), String> {
   let path = file(home, user);
   let tmp = path.with_extension("json.tmp");
   let text = serde_json::to_string(saved).map_err(|err| err.to_string())?;
   path.parent()
      .map_or(Ok(()), fs::create_dir_all)
      .and_then(|()| fs::write(&tmp, text))
      .and_then(|()| fs::rename(&tmp, &path))
      .map_err(|err| tf("Bağlantı bilgisi kaydedilemedi: {}", &[&err]))
}

fn home() -> Option<PathBuf> {
   phoenix_runtime::state().map(|state| state.home.clone())
}

/// The home, the account in front and what is saved for it, when it is linked.
fn linked() -> Option<(PathBuf, u64, Saved)> {
   let user = phoenix_runtime::account::current_user()?;
   let home = home()?;
   let mut live = live();
   if live.user != Some(user) {
      live.user = Some(user);
      live.saved = load(&home, user);
      live.remote = Remote::Unknown;
      live.pending = None;
   }
   live.saved.clone().map(|saved| (home, user, saved))
}

/// Changes what is saved for `user` and writes it.
fn change(home: &Path, user: u64, edit: impl FnOnce(&mut Saved)) -> Result<(), String> {
   let mut live = live();
   let current = live.user == Some(user);
   let saved = live
      .saved
      .as_mut()
      .filter(|_| current)
      .ok_or_else(|| t("Bulut bağlantısı bulunamadı.").to_owned())?;
   edit(saved);
   save(home, user, saved)
}

fn forget(home: &Path, user: u64) {
   let _ = fs::remove_file(file(home, user));
   let mut live = live();
   if live.user == Some(user) {
      live.saved = None;
      live.remote = Remote::Unknown;
      live.pending = None;
   }
}

fn set_remote(remote: Remote) {
   live().remote = remote;
}

// ---------------------------------------------------------------------------
// The site
// ---------------------------------------------------------------------------

struct Reply {
   status:  i32,
   headers: Vec<(String, String)>,
   body:    Vec<u8>,
}

impl Reply {
   fn header(&self, name: &str) -> Option<&str> {
      self
         .headers
         .iter()
         .find(|(own, _)| own.eq_ignore_ascii_case(name))
         .map(|(_, value)| value.as_str())
   }

   /// The body as JSON when the answer is a success, else what the site says
   /// went wrong.
   fn json(&self) -> Result<Value, String> {
      let value = serde_json::from_slice::<Value>(&self.body).ok();
      if (200..300).contains(&self.status) {
         return value.ok_or_else(|| tf("Site beklenmeyen bir cevap verdi (HTTP {})", &[&self.status]));
      }
      Err(self.problem())
   }

   fn problem(&self) -> String {
      let errors = serde_json::from_slice::<Value>(&self.body)
         .ok()
         .and_then(|value| {
            let list = value.get("errors")?.as_array()?;
            let lines: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
            (!lines.is_empty()).then(|| lines.join("\n"))
         });
      // A 404 that isn't the site's own JSON is a site without the cloud
      // pages: a deploy that didn't go out, not anything on this computer.
      let missing = self.status == 404 && serde_json::from_slice::<Value>(&self.body).is_err();
      errors.unwrap_or_else(|| {
         if missing {
            t("Bulut yedekleme şu an sitede yayında değil (HTTP 404). Daha sonra tekrar deneyin.").to_owned()
         } else {
            tf("Site beklenmeyen bir cevap verdi (HTTP {})", &[&self.status])
         }
      })
   }
}

fn call(method: &str, path: &str, secret: Option<&str>, body: Option<Vec<u8>>) -> Result<Reply, String> {
   let mut headers = vec![("Accept".to_owned(), "application/json".to_owned())];
   if let Some(secret) = secret {
      headers.push(("Authorization".to_owned(), format!("Bearer {secret}")));
   }
   if body.is_some() {
      headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
      headers.push(("X-FourCord-Version".to_owned(), env!("CARGO_PKG_VERSION").to_owned()));
   }
   let response = fetch::send(&fetch::Request {
      url: format!("{}{path}", community::site()),
      method: method.to_owned(),
      headers,
      body,
      follow_redirects: false,
   })
   .map_err(|err| tf("Siteye ulaşılamadı: {}", &[&err]))?;
   Ok(Reply {
      status:  response.status,
      headers: response.headers,
      body:    response.body,
   })
}

fn remote_of(value: &Value) -> Remote {
   match value.get("backup") {
      Some(backup) if backup.is_object() => {
         Remote::Found {
            updated: backup["updatedAt"].as_str().unwrap_or_default().to_owned(),
            size:    backup["size"].as_u64().unwrap_or_default(),
         }
      },
      _ => Remote::Missing,
   }
}

/// Reads what the site keeps for the account, and its current name and avatar.
fn refresh_remote(home: &Path, user: u64, saved: &Saved) -> Result<Remote, String> {
   let value = call("GET", "/api/cloud/backup", Some(&saved.secret), None)?.json()?;
   let name = value["user"]["name"].as_str().map(str::to_owned);
   let avatar = value["user"]["avatar"].as_str().map(str::to_owned);
   if let Some(name) = name
      && (name != saved.name || avatar != saved.avatar)
   {
      let _ = change(home, user, |saved| {
         saved.name = name;
         saved.avatar = avatar;
      });
   }
   Ok(remote_of(&value))
}

// ---------------------------------------------------------------------------
// What the tab shows
// ---------------------------------------------------------------------------

/// The tab's picture of the cloud, read every frame.
pub struct View {
   pub connected:   bool,
   pub name:        String,
   pub avatar:      Option<String>,
   pub auto:        bool,
   pub plugin_data: bool,
   /// When the cloud backup was made, or why that isn't known.
   pub remote:      String,
   /// What is being done now, in the user's language.
   pub busy:        Option<&'static str>,
}

pub fn view() -> View {
   let busy = live().busy.map(t);
   let Some((home, user, saved)) = linked() else {
      return View {
         connected: false,
         name: String::new(),
         avatar: None,
         auto: false,
         plugin_data: false,
         remote: String::new(),
         busy,
      };
   };
   let first_look = {
      let mut live = live();
      let first = live.remote == Remote::Unknown && live.busy.is_none();
      if first {
         live.remote = Remote::Loading;
      }
      first
   };
   let (saved_name, saved_avatar, auto, plugin_data) =
      (saved.name.clone(), saved.avatar.clone(), saved.auto, saved.plugin_data);
   if first_look {
      std::thread::spawn(move || {
         let remote = refresh_remote(&home, user, &saved).unwrap_or_else(Remote::Failed);
         set_remote(remote);
         crate::settings::refresh();
      });
   }
   let remote = match live().remote.clone() {
      Remote::Unknown | Remote::Loading => t("Bulut durumu okunuyor…").to_owned(),
      Remote::Missing => t("Bulutta henüz yedek yok.").to_owned(),
      Remote::Found { updated, size } => tf("Son yedek: {} ({})", &[&when(&updated), &size_text(size)]),
      Remote::Failed(why) => why,
   };
   View {
      connected: true,
      name: saved_name,
      avatar: user_avatar(user, saved_avatar.as_deref()),
      auto,
      plugin_data,
      remote,
      busy,
   }
}

fn user_avatar(user: u64, hash: Option<&str>) -> Option<String> {
   Some(community::avatar_cdn(user, hash))
}

/// `2026-12-16T11:03:45.000Z` as `2026-12-16 11:03 UTC`.
fn when(iso: &str) -> String {
   match (iso.get(..10), iso.get(11..16)) {
      (Some(date), Some(time)) => format!("{date} {time} UTC"),
      _ => iso.to_owned(),
   }
}

#[expect(clippy::cast_precision_loss, reason = "a size shown with one decimal")]
fn size_text(bytes: u64) -> String {
   if bytes >= 1024 * 1024 {
      format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
   } else {
      format!("{:.1} KB", bytes as f64 / 1024.0)
   }
}

// ---------------------------------------------------------------------------
// Doing things
// ---------------------------------------------------------------------------

/// Holds the one cloud operation that may run at a time.
struct Busy;

impl Busy {
   fn begin(what: &'static str) -> Option<Self> {
      let mut live = live();
      if live.busy.is_some() {
         return None;
      }
      live.busy = Some(what);
      drop(live);
      crate::settings::refresh();
      Some(Self)
   }

   /// [`Busy::begin`], saying so when another operation is running.
   fn begin_or_say(what: &'static str) -> Option<Self> {
      let busy = Self::begin(what);
      if busy.is_none() {
         phoenix_ui_desktop::toast(t("Başka bir bulut işlemi sürüyor, bitmesini bekle."));
      }
      busy
   }
}

impl Drop for Busy {
   fn drop(&mut self) {
      live().busy = None;
      crate::settings::refresh();
   }
}

fn say(text: &str) {
   phoenix_ui_desktop::toast(text);
}

/// The home, the account and its link, or the words that say why not.
fn context() -> Result<(PathBuf, u64, Saved), String> {
   if phoenix_runtime::state().is_none() {
      return Err(t("4Cord henüz hazır değil, biraz sonra tekrar dene.").to_owned());
   }
   linked().ok_or_else(|| t("Önce Bulut Yedekleme'ye bağlan.").to_owned())
}

fn secret_settings() -> Vec<(String, String)> {
   let mut secrets = Vec::new();
   for plugin in phoenix_runtime::plugins() {
      for setting in &plugin.settings {
         if matches!(setting.control, Control::Secret(_)) {
            secrets.push((plugin.name.clone(), setting.key.clone()));
         }
      }
   }
   secrets
}

/// The cloud backup of this computer's settings as they are now.
fn build(home: &Path, saved: &Saved) -> Result<String, String> {
   backup::export_with(home, &backup::Options::cloud(saved.plugin_data, secret_settings()))
}

/// Opens Discord's authorize screen for FourCord's application and links this
/// computer to the account in front.
pub fn connect() {
   std::thread::spawn(|| {
      let Some(_busy) = Busy::begin_or_say("Bağlanılıyor…") else {
         return;
      };
      match link() {
         Ok(name) => {
            say(&tf("Bulut Yedekleme'ye bağlandı: {}", &[&name]));
         },
         Err(why) => say(&why),
      }
   });
}

fn link() -> Result<String, String> {
   let home = home().ok_or_else(|| t("4Cord henüz hazır değil, biraz sonra tekrar dene.").to_owned())?;
   let user = phoenix_runtime::account::current_user()
      .ok_or_else(|| t("Discord hesabın okunamadı, Discord'a giriş yaptığından emin ol").to_owned())?;
   let config = call("GET", "/api/cloud/config", None, None)?.json()?;
   let client_id = config["clientId"].as_str().unwrap_or_default();
   let redirect = config["redirectUri"].as_str().unwrap_or_default();
   if client_id.is_empty()
      || !client_id.bytes().all(|byte| byte.is_ascii_digit())
      || !valid_redirect(redirect)
   {
      return Err(t("Site bulut bağlantısını açamadı, daha sonra tekrar dene.").to_owned());
   }
   // The location holds the one-time code, so it is only ever handed to the
   // site and never logged.
   let location = discord::authorize(&Authorization {
      client_id:     client_id.to_owned(),
      redirect_uri:  redirect.to_owned(),
      scopes:        vec!["identify".to_owned()],
      response_type: "code".to_owned(),
   })
   .map_err(|err| {
      match err {
         DiscordError::Declined => t("Bağlanma iptal edildi.").to_owned(),
         DiscordError::NotAuthorized => t("Discord'da izin verilmedi, bağlanma iptal edildi.").to_owned(),
         other => tf("Discord'un yetkilendirme penceresi açılamadı: {}", &[&other]),
      }
   })?;
   let code = code_from(&location, redirect)
      .ok_or_else(|| t("Discord beklenmeyen bir cevap verdi, bağlanma iptal edildi.").to_owned())?;
   let body = serde_json::json!({ "code": code }).to_string().into_bytes();
   let answer = call("POST", "/api/cloud/link", None, Some(body))?.json()?;
   let secret = answer["secret"].as_str().unwrap_or_default();
   let id = answer["user"]["id"].as_str().unwrap_or_default();
   if secret.is_empty() || id != user.to_string() {
      return Err(t("Bağlanan Discord hesabı, önündeki hesapla uyuşmuyor.").to_owned());
   }
   let name = answer["user"]["name"].as_str().unwrap_or(id).to_owned();
   let saved = Saved {
      secret:      secret.to_owned(),
      id:          id.to_owned(),
      name:        name.clone(),
      avatar:      answer["user"]["avatar"].as_str().map(str::to_owned),
      auto:        false,
      plugin_data: false,
      synced:      None,
   };
   save(&home, user, &saved)?;
   let mut live = live();
   live.user = Some(user);
   live.saved = Some(saved);
   live.remote = Remote::Unknown;
   live.pending = None;
   Ok(name)
}

/// The redirect the site names must be one of its own cloud addresses.
fn valid_redirect(redirect: &str) -> bool {
   (redirect.starts_with("https://") || redirect.starts_with("http://localhost"))
      && redirect.ends_with("/cloud/baglan/callback")
      && !redirect.contains(['?', '#', ' '])
}

/// The `code` Discord put on the redirect it sent the authorize screen to.
fn code_from(location: &str, redirect: &str) -> Option<String> {
   let query = location.strip_prefix(redirect)?.strip_prefix('?')?;
   let query = query.split('#').next()?;
   query
      .split('&')
      .find_map(|pair| pair.strip_prefix("code="))
      .filter(|code| {
         (8..=128).contains(&code.len())
            && code
               .bytes()
               .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
      })
      .map(str::to_owned)
}

/// Uploads the settings now.
pub fn backup_now() {
   std::thread::spawn(|| {
      let result = context().and_then(|(home, user, saved)| {
         let Some(_busy) = Busy::begin_or_say("Yedekleniyor…") else {
            return Ok(None);
         };
         upload(&home, user, &saved).map(Some)
      });
      match result {
         Ok(Some(())) => say(t("Ayarların buluta yedeklendi.")),
         Ok(None) => {},
         Err(why) => say(&why),
      }
   });
}

/// Builds the backup and sends it. The caller holds [`Busy`].
fn upload(home: &Path, user: u64, saved: &Saved) -> Result<(), String> {
   let text = build(home, saved)?;
   if text.len() > MAX_UPLOAD {
      return Err(t("Yedek 4 MB sınırını aşıyor. Eklenti verilerini dahil etmeyi kapat ya da temaları azalt.").to_owned());
   }
   let print = backup::fingerprint(&text);
   let value = call("PUT", "/api/cloud/backup", Some(&saved.secret), Some(text.into_bytes()))?.json()?;
   set_remote(remote_of(&value));
   change(home, user, |saved| saved.synced = print)
}

/// Asks whether to go on, `danger` colouring the first button.
fn confirm(title: &str, text: String, yes: &str) -> bool {
   let picked = modal::ask(
      title.to_owned(),
      Some(ModalSection::Text {
         title: None,
         text,
      }),
      vec![
         ChoiceOption {
            label:  yes.to_owned(),
            danger: true,
         },
         ChoiceOption {
            label:  t("Vazgeç").to_owned(),
            danger: false,
         },
      ],
      ASK,
   );
   picked == 0
}

/// Replaces this computer's settings with the cloud backup, after asking.
pub fn restore() {
   std::thread::spawn(|| {
      let result = context().and_then(|(home, user, saved)| restore_from(&home, user, &saved));
      match result {
         Ok(Some(text)) => say(&text),
         Ok(None) => {},
         Err(why) => say(&why),
      }
   });
}

fn restore_from(home: &Path, user: u64, saved: &Saved) -> Result<Option<String>, String> {
   let remote = match live().remote.clone() {
      Remote::Found { updated, .. } => Some(updated),
      _ => None,
   };
   let remote = match remote {
      Some(updated) => updated,
      None => {
         match refresh_remote(home, user, saved)? {
            Remote::Found { updated, .. } => updated,
            _ => return Err(t("Bulutta geri yüklenecek bir yedek yok.").to_owned()),
         }
      },
   };
   let body = tf(
      "Bulutta {} tarihli bir yedek var. Geri yüklenirse bu bilgisayarın eklenti, tema ve ayar \
       seçimlerinin yerine geçer. Önceki ayarların bilgisayarında ayrıca saklanır.",
      &[&when(&remote)],
   );
   if !confirm(t("Buluttan geri yüklensin mi?"), body, t("Geri Yükle")) {
      return Ok(None);
   }
   let Some(_busy) = Busy::begin_or_say("Geri yükleniyor…") else {
      return Ok(None);
   };
   let reply = call("GET", "/api/cloud/backup/data", Some(&saved.secret), None)?;
   if !(200..300).contains(&reply.status) {
      return Err(reply.problem());
   }
   let mut hash = Sha256::new();
   hash.update(&reply.body);
   let digest = backup::hex(&hash.finalize());
   if reply.header("x-fourcord-sha256").is_some_and(|sent| !sent.eq_ignore_ascii_case(&digest)) {
      return Err(t("Buluttan inen yedek bozuk, geri yükleme iptal edildi.").to_owned());
   }
   let text = String::from_utf8(reply.body)
      .map_err(|_| t("Buluttan inen yedek bozuk, geri yükleme iptal edildi.").to_owned())?;
   let restored = backup::restore_with(home, &text, true)?;
   log::info!("fourcord cloud: restored {} files", restored.files);
   let print = build(home, saved).ok().and_then(|text| backup::fingerprint(&text));
   live().restored = true;
   change(home, user, |saved| saved.synced = print)?;
   Ok(Some(tf(
      "{} dosya geri yüklendi. Değişikliklerin geçerli olması için Discord'u yeniden başlat. \
       Önceki ayarların şuraya yedeklendi: {}",
      &[&restored.files, &restored.saved_to],
   )))
}

/// Deletes the cloud backup, after asking. The link stays.
pub fn delete_backup() {
   std::thread::spawn(|| {
      let result = context().and_then(|(home, user, saved)| {
         let body = t("Buluttaki yedek silinir. Bu işlem geri alınamaz; bilgisayarındaki ayarlara dokunulmaz.")
            .to_owned();
         if !confirm(t("Buluttaki yedek silinsin mi?"), body, t("Sil")) {
            return Ok(false);
         }
         let Some(_busy) = Busy::begin_or_say("Siliniyor…") else {
            return Ok(false);
         };
         let reply = call("DELETE", "/api/cloud/backup", Some(&saved.secret), None)?;
         reply.json()?;
         set_remote(Remote::Missing);
         change(&home, user, |saved| saved.synced = None)?;
         Ok(true)
      });
      match result {
         Ok(true) => say(t("Buluttaki yedek silindi.")),
         Ok(false) => {},
         Err(why) => say(&why),
      }
   });
}

/// Unlinks this computer, and with the user's say-so erases what the site
/// keeps for the account.
pub fn disconnect() {
   std::thread::spawn(|| {
      let result = context().and_then(|(home, user, saved)| {
         let picked = modal::ask(
            t("Bağlantı kesilsin mi?").to_owned(),
            Some(ModalSection::Text {
               title: None,
               text:  t("Bağlantıyı Kes ve Verilerimi Sil: bağlantı kesilir, bu hesaba bağlı tüm \
                         cihazlar çıkarılır ve buluttaki yedek dahil her kayıt silinir; geri \
                         alınamaz. Yalnızca Bu Bilgisayarda Kes: bağlantı yalnızca bu bilgisayardan \
                         kalkar, bulut verisi yerinde kalır.")
                  .to_owned(),
            }),
            vec![
               ChoiceOption {
                  label:  t("Bağlantıyı Kes ve Verilerimi Sil").to_owned(),
                  danger: true,
               },
               ChoiceOption {
                  label:  t("Yalnızca Bu Bilgisayarda Kes").to_owned(),
                  danger: false,
               },
               ChoiceOption {
                  label:  t("Vazgeç").to_owned(),
                  danger: false,
               },
            ],
            ASK,
         );
         if !(0..=1).contains(&picked) {
            return Ok(None);
         }
         let Some(_busy) = Busy::begin_or_say("Bağlantı kesiliyor…") else {
            return Ok(None);
         };
         if picked == 0 {
            call("DELETE", "/api/cloud/account", Some(&saved.secret), None)?.json()?;
         }
         forget(&home, user);
         Ok(Some(picked == 0))
      });
      match result {
         Ok(Some(true)) => say(t("Bağlantı kesildi ve buluttaki verilerin silindi.")),
         Ok(Some(false)) => say(t("Bağlantı bu bilgisayardan kaldırıldı.")),
         Ok(None) => {},
         Err(why) => say(&why),
      }
   });
}

/// The "Otomatik yedekle" switch. Turning it on for the first time makes this
/// computer's settings the cloud's, after asking when the cloud has some.
pub fn set_auto(on: bool) {
   std::thread::spawn(move || {
      let result = context().and_then(|(home, user, saved)| {
         if on && saved.synced.is_none() {
            let remote = refresh_remote(&home, user, &saved)?;
            if let Remote::Found { updated, .. } = &remote {
               let body = tf(
                  "Bulutta {} tarihli bir yedek var. Otomatik yedekleme açılırsa bu bilgisayarın \
                   ayarları onun yerine geçer. İstersen önce Buluttan Geri Yükle ile o yedeği al.",
                  &[&when(updated)],
               );
               if !confirm(t("Buluttaki yedeğin üzerine yazılsın mı?"), body, t("Üzerine Yaz")) {
                  crate::settings::refresh();
                  return Ok(false);
               }
            }
            let Some(_busy) = Busy::begin_or_say("Yedekleniyor…") else {
               return Ok(false);
            };
            upload(&home, user, &saved)?;
         }
         change(&home, user, |saved| saved.auto = on)?;
         Ok(true)
      });
      if let Err(why) = result {
         say(&why);
      }
      crate::settings::refresh();
   });
}

/// The "Eklenti verilerini dahil et" switch.
pub fn set_plugin_data(on: bool) {
   std::thread::spawn(move || {
      match context().and_then(|(home, user, _)| change(&home, user, |saved| saved.plugin_data = on)) {
         Ok(()) if on => {
            say(t("Eklenti verileri bir sonraki yedeğe girer. Mesaj günlüğü hiçbir zaman yüklenmez."));
         },
         Ok(()) => {},
         Err(why) => say(&why),
      }
      crate::settings::refresh();
   });
}

/// Starts the auto backup: every [`TICK`] it looks at the settings, and when
/// they differ from what the cloud has and held still for a whole tick, it
/// uploads them.
pub fn start() {
   std::thread::spawn(|| {
      loop {
         std::thread::sleep(TICK);
         let _ = std::panic::catch_unwind(tick);
      }
   });
}

fn tick() {
   let Some((home, user, saved)) = linked() else {
      return;
   };
   let Some(synced) = saved.synced.as_deref().filter(|_| saved.auto) else {
      return;
   };
   {
      let live = live();
      if live.restored || live.busy.is_some() || live.retry_at.is_some_and(|at| at > Instant::now()) {
         return;
      }
   }
   let Some(print) = build(&home, &saved).ok().and_then(|text| backup::fingerprint(&text)) else {
      return;
   };
   if print == synced {
      live().pending = None;
      return;
   }
   {
      let mut live = live();
      if live.pending.as_deref() != Some(&print) {
         live.pending = Some(print);
         return;
      }
   }
   let Some(_busy) = Busy::begin("Yedekleniyor…") else {
      return;
   };
   match upload(&home, user, &saved) {
      Ok(()) => {
         let mut live = live();
         live.pending = None;
         live.retry_at = None;
      },
      Err(why) => {
         log::info!("fourcord cloud: auto backup failed: {why}");
         live().retry_at = Some(Instant::now() + RETRY);
      },
   }
}

#[cfg(test)]
mod tests {
   use std::sync::atomic::{
      AtomicU32,
      Ordering,
   };

   use super::*;

   fn temp() -> PathBuf {
      static NEXT: AtomicU32 = AtomicU32::new(0);
      let dir = std::env::temp_dir().join(format!(
         "fourcord-cloud-test-{}-{}",
         std::process::id(),
         NEXT.fetch_add(1, Ordering::Relaxed)
      ));
      fs::create_dir_all(&dir).unwrap();
      dir
   }

   const REDIRECT: &str = "https://4cord.com/cloud/baglan/callback";

   #[test]
   fn the_code_is_read_from_the_redirect_discord_names() {
      assert_eq!(
         code_from(&format!("{REDIRECT}?code=NhhvTDYsFcdgNLnn"), REDIRECT).as_deref(),
         Some("NhhvTDYsFcdgNLnn")
      );
      assert_eq!(
         code_from(&format!("{REDIRECT}?state=x&code=abc12345.-_#frag"), REDIRECT).as_deref(),
         Some("abc12345.-_")
      );
   }

   #[test]
   fn a_location_that_is_not_ours_gives_no_code() {
      for location in [
         "https://evil.example/cloud/baglan/callback?code=NhhvTDYsFcdgNLnn".to_owned(),
         format!("{REDIRECT}x?code=NhhvTDYsFcdgNLnn"),
         format!("{REDIRECT}?error=access_denied"),
         format!("{REDIRECT}?code=short"),
         format!("{REDIRECT}?code=bad%20code1234"),
         format!("{REDIRECT}?code="),
         REDIRECT.to_owned(),
      ] {
         assert_eq!(code_from(&location, REDIRECT), None, "{location}");
      }
   }

   #[test]
   fn only_the_sites_own_cloud_address_is_a_redirect() {
      assert!(valid_redirect(REDIRECT));
      assert!(valid_redirect("http://localhost:3000/cloud/baglan/callback"));
      for bad in [
         "",
         "http://4cord.com/cloud/baglan/callback",
         "https://4cord.com/api/auth/callback",
         "https://4cord.com/cloud/baglan/callback?x=1",
         "https://4cord.com/cloud/baglan/callback#x",
      ] {
         assert!(!valid_redirect(bad), "{bad}");
      }
   }

   #[test]
   fn the_secret_is_kept_per_account_and_never_in_a_backup() {
      let home = temp();
      let saved = Saved {
         secret:      "fcs_secret-value".to_owned(),
         id:          "1078973188718993418".to_owned(),
         name:        "Zem".to_owned(),
         avatar:      None,
         auto:        true,
         plugin_data: false,
         synced:      Some("abc".to_owned()),
      };
      save(&home, 1_078_973_188_718_993_418, &saved).unwrap();
      let read = load(&home, 1_078_973_188_718_993_418).unwrap();
      assert_eq!(read.secret, saved.secret);
      assert!(read.auto && read.synced.as_deref() == Some("abc"));
      assert!(load(&home, 219_652_216_095_506_433).is_none(), "another account has no link");
      // The file named for one account does not answer to another's id.
      fs::copy(file(&home, 1_078_973_188_718_993_418), file(&home, 219_652_216_095_506_433)).unwrap();
      assert!(load(&home, 219_652_216_095_506_433).is_none());

      fs::write(home.join("plugins.json"), r#"{"enabled":[]}"#).unwrap();
      for options in [backup::Options::default(), backup::Options::cloud(true, Vec::new())] {
         let text = backup::export_with(&home, &options).unwrap();
         assert!(!text.contains("fcs_secret-value"));
         assert!(!text.contains("cloud/"));
      }
   }

   #[test]
   fn a_saved_file_without_the_new_fields_still_reads() {
      let home = temp();
      fs::create_dir_all(home.join("cloud")).unwrap();
      fs::write(file(&home, 7), r#"{"secret":"s","id":"7","name":"n"}"#).unwrap();
      let read = load(&home, 7).unwrap();
      assert!(!read.auto && !read.plugin_data && read.synced.is_none());
   }

   #[test]
   fn times_and_sizes_read_plainly() {
      assert_eq!(when("2026-12-16T11:03:45.000Z"), "2026-12-16 11:03 UTC");
      assert_eq!(when("soon"), "soon");
      assert_eq!(size_text(1536), "1.5 KB");
      assert_eq!(size_text(3 * 1024 * 1024), "3.0 MB");
   }

   #[test]
   fn the_site_s_complaint_is_what_the_user_reads() {
      let reply = Reply {
         status:  413,
         headers: Vec::new(),
         body:    r#"{"ok":false,"errors":["yedek çok büyük"]}"#.as_bytes().to_vec(),
      };
      assert_eq!(reply.json().unwrap_err(), "yedek çok büyük");
      let odd = Reply {
         status:  502,
         headers: Vec::new(),
         body:    b"<html>".to_vec(),
      };
      assert!(odd.json().unwrap_err().contains("502"));
      let fine = Reply {
         status:  200,
         headers: vec![("X-FourCord-Sha256".to_owned(), "abc".to_owned())],
         body:    br#"{"ok":true,"backup":{"size":12,"updatedAt":"2026-12-16T11:03:45.000Z"}}"#.to_vec(),
      };
      assert_eq!(fine.header("x-fourcord-sha256"), Some("abc"));
      assert_eq!(remote_of(&fine.json().unwrap()), Remote::Found {
         updated: "2026-12-16T11:03:45.000Z".to_owned(),
         size:    12,
      });
      assert_eq!(remote_of(&serde_json::json!({ "ok": true, "backup": null })), Remote::Missing);
   }
}
