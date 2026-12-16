//! The General and Updater tabs: FourCord's own switches and its update state.

use std::sync::{
   Arc,
   OnceLock,
};

use phoenix_runtime::{
   i18n::{
      t,
      tf,
   },
   update::{
      self,
      Channel,
   },
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   ChannelStep,
   RawDiv,
   RELEASE,
};
#[cfg(any(windows, target_os = "linux"))]
use std::sync::PoisonError;
#[cfg(any(windows, target_os = "linux"))]
use super::{
   DiscordStep,
   SELECT_FN_VTBL,
   UI_STATE,
   fraction,
   native_select,
   register_action,
};

pub(super) const SERVER_INVITE: &str = "https://github.com/onlyfourhundredthree/FourCord";
pub(super) const SUPPORT_INVITE: &str = "https://discord.gg/403";
const SUPPORT_LOGO: &str =
   "https://raw.githubusercontent.com/onlyfourhundredthree/FourCord/main/assets/icon-256.png";

pub(super) fn render_tab(b: &Builder, mut root: RawDiv) -> RawDiv {
   root = b.push_div(root, support_card(b));
   root = heading(b, root, t("Dil"));
   root = b.push_div(root, language_card(b));
   root = heading(b, root, t("Geliştirici"));
   root = b.push_div(root, developer_card(b));
   root = heading(b, root, t("Başlangıç"));
   root = b.push_div(root, startup_card(b));
   root
}

/// The interface language, switched with one button to the other language.
fn language_card(b: &Builder) -> RawDiv {
   use phoenix_runtime::i18n::Language;

   let current = phoenix_runtime::i18n::current();
   let other = match current {
      Language::Turkish => Language::English,
      Language::English => Language::Turkish,
   };
   let mut card = b.card(12.0, 16.0, 8.0, 0.20);
   card = b.push_div(
      card,
      b.action_row(
         "fourcord-language",
         &format!("{} · {}", t("Arayüz Dili"), current.label()),
         t("4Cord ayarlarının dili. Henüz çevrilmemiş metinler Türkçe görünür."),
         other.label(),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::SetLanguage(other),
      ),
   );
   card
}

/// A banner above every other card, pointing to FourCord's own Discord
/// server rather than Discord's or sunbird's.
fn support_card(b: &Builder) -> RawDiv {
   let row = b.action_row(
      "fourcord-support-project",
      t("Projeyi Destekle"),
      t("4Cord'u discord.gg/403 sunucusunda destekleyebilir, geri bildirim ve öneride \
         bulunabilirsin."),
      t("Sunucuya Katıl"),
      BtnVariant::Primary,
      BtnSize::Medium,
      Action::SupportProject,
   );
   // The logo sits at the row's right. GPUI fetches the URL itself, so it
   // appears once the file is on the repository's default branch, and the
   // row is left alone where images can't be drawn.
   let Some(mut logo) = super::image_any(SUPPORT_LOGO, 72.0, 72.0, 16.0) else {
      return row;
   };
   let mut wrap = b.push_div(b.h_row(16.0, false), row);
   b.push_any(&mut wrap, &mut logo);
   wrap
}

/// A muted heading above a card, so a long tab reads as groups.
fn heading(b: &Builder, mut root: RawDiv, title: &str) -> RawDiv {
   if let Some(label) = b.text_line_weighted(title, b.theme.muted, 13.0, Some(600.0)) {
      root = b.push_div(root, label);
   }
   root
}

/// Discord's staff switches, FourCord's developer mode, and the runtime
/// controls.
fn developer_card(b: &Builder) -> RawDiv {
   let mut dev_card = b.card(12.0, 16.0, 8.0, 0.20);
   dev_card = b.push_div(
      dev_card,
      b.switch_row(
         "fourcord-staff-unlock",
         t("Yetkili Kilidini Aç (Staff Unlock)"),
         Some(t("Discord yetkili ayarlarını, deneysel özellikleri ve dahili geliştirici menülerini açar.")),
         phoenix_runtime::staff_enabled(),
         Action::ToggleStaff,
      ),
   );
   dev_card = b.push_div(dev_card, b.divider());
   dev_card = b.push_div(
      dev_card,
      b.switch_row(
         "fourcord-developer-mode",
         t("Geliştirici Modu"),
         Some(t(
            "Manifestlerden herhangi bir Windows Discord sürümü yükleme gibi desteklenmeyen \
             seçenekleri açar. Bu mod açıkken destek verilmez.",
         )),
         crate::config::load().developer_mode,
         Action::ToggleDeveloperMode,
      ),
   );
   dev_card = b.push_div(dev_card, b.divider());
   dev_card = b.push_div(
      dev_card,
      b.action_row(
         "fourcord-open-devtools",
         t("Çalışma Zamanı Konsolu ve Geliştirici Araçları"),
         &tf(
            "QuickJS içinde JavaScript çalıştır ve canlı çalışma zamanı kayıtlarını görüntüle ({}).",
            &[&phoenix_ui_desktop::DEVTOOLS_SHORTCUT],
         ),
         t("Geliştirici Araçlarını Aç"),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::OpenDevTools,
      ),
   );
   dev_card = b.push_div(dev_card, b.divider());
   let (desc, button, action) = if crate::safe_mode::reason().is_some() {
      (
         t("Bu başlatmada eklentiler kapalı. Tekrar yüklemek için yeniden başlat."),
         t("Normal Yeniden Başlat"),
         Action::RestartFourCord,
      )
   } else {
      (
         t("Discord'u bir seferlik tüm eklentiler kapalı başlat; çökme veya donmaya yol açan \
            eklentiyi bulmak için kullanılır. Eklenti seçimlerin korunur."),
         t("Eklentisiz Yeniden Başlat"),
         Action::RestartWithoutPlugins,
      )
   };
   dev_card = b.push_div(
      dev_card,
      b.action_row(
         "fourcord-safe-mode",
         t("Güvenli Mod"),
         desc,
         button,
         BtnVariant::Secondary,
         BtnSize::Medium,
         action,
      ),
   );
   dev_card
}

/// How the launcher starts FourCord (`launcher.conf`), and what failed to hook.
fn startup_card(b: &Builder) -> RawDiv {
   let config = crate::config::load();
   let mut start_card = b.card(12.0, 16.0, 8.0, 0.20);
   start_card = b.push_div(
      start_card,
      b.switch_row(
         "fourcord-auto-start",
         t("Oturum açıldığında 4Cord'u başlat"),
         Some(t("Bilgisayarda oturum açtığında Discord'u 4Cord ile aç.")),
         config.auto_start,
         Action::SetStartupSetting(|config, on| config.auto_start = on),
      ),
   );
   #[cfg(windows)]
   {
      start_card = b.push_div(start_card, b.divider());
      start_card = b.push_div(
         start_card,
         b.switch_row(
            "fourcord-start-minimized",
            t("Başlangıçta küçültülmüş aç"),
            Some(t("Windows oturum açılışında Discord'u sistem tepsisinde başlat.")),
            config.start_minimized,
            Action::SetStartupSetting(|config, on| config.start_minimized = on),
         ),
      );
   }
   start_card = b.push_div(start_card, b.divider());
   start_card = b.push_div(
      start_card,
      b.switch_row(
         "fourcord-auto-update",
         t("Başlangıçta 4Cord'u otomatik güncelle"),
         Some(t("Başlatıcı Discord'u her açtığında en güncel 4Cord yükleyicisini indir.")),
         config.auto_update,
         Action::SetStartupSetting(|config, on| config.auto_update = on),
      ),
   );
   let failed = crate::health::snapshot().feature_failures();
   if !failed.is_empty() {
      let names = failed
         .iter()
         .map(|patch| patch.name)
         .collect::<Vec<_>>()
         .join(", ");
      start_card = b.push_div(start_card, b.divider());
      start_card = b.push_div(
         start_card,
         b.text_block(
            t("Yama Sağlığı"),
            &tf(
               "Bu Discord sürümünde bazı özellikler bağlanamadı ve kapatıldı: {}. 4Cord'un \
                geri kalanı çalışıyor.",
               &[&names],
            ),
         ),
      );
   }
   start_card
}

/// FourCord's own update check, Discord's own update on Windows and Linux, then the
/// server invite.
pub(super) fn updater_card(b: &Builder) -> RawDiv {
   let (desc, button, variant, action) = update_state();
   let mut card = b.card(10.0, 16.0, 8.0, 0.20);
   card = b.push_div(
      card,
      b.action_row(
         "fourcord-updates",
         "4Cord Güncellemeleri",
         &desc,
         button,
         variant,
         BtnSize::Medium,
         action,
      ),
   );
   card = b.push_div(b.push_div(card, b.divider()), channel_row(b));
   #[cfg(any(windows, target_os = "linux"))]
   {
      // A switch to prerelease shows its download under the switch.
      if !matches!(crate::channel_gate::gate(), crate::channel_gate::Gate::Staging(_)) {
         card = b.push_div(b.push_div(card, b.divider()), discord_row(b));
      }
      if crate::config::load().developer_mode {
         card = b.push_div(b.push_div(card, b.divider()), discord_manifest_row(b));
      }
   }
   #[cfg(target_os = "macos")]
   if let Some(row) = discord_info_row(b) {
      card = b.push_div(b.push_div(card, b.divider()), row);
   }
   card = b.push_div(b.push_div(card, b.divider()), server_row(b));
   card
}

/// The Stable/Prerelease switch. The launcher fetches the chosen channel's
/// loader when it next starts Discord, and this run keeps the channel it
/// started with until then, so a switch shows a restart. A switch to
/// prerelease waits for the Discord build prerelease needs
/// (`channel_gate`), and the switch stays off meanwhile.
fn channel_row(b: &Builder) -> RawDiv {
   use crate::channel_gate::Gate;

   let chosen = crate::config::load().channel;
   let active = update::channel();
   let gate = crate::channel_gate::gate();
   let desc = match (&gate, chosen, active) {
      (Gate::Checking, ..) => {
         "Ön sürümün ihtiyaç duyduğu Discord derlemesi kontrol ediliyor...".to_owned()
      },
      (_, Channel::Stable, Channel::Stable) => {
         "Yayınlanmadan önce ön sürüm dalındaki 4Cord derlemelerini al. Sorun çıkarsa \
          başlatıcıyı --channel stable ile çalıştır."
            .to_owned()
      },
      (_, Channel::Prerelease, Channel::Prerelease) => {
         format!(
            "Ön sürüm kanalındasın (derleme {}). Kararlı sürüme dönmek için bunu kapat.",
            update::VERSION
         )
      },
      _ => {
         format!(
            "Discord yeniden başlatılana kadar {} kanalında, ardından {}.",
            active.label(),
            chosen.label()
         )
      },
   };
   let switch = b.switch_row(
      "fourcord-prerelease",
      "Ön Sürüm Kanalı (Prerelease)",
      Some(&desc),
      chosen == Channel::Prerelease,
      Action::SetPrerelease,
   );
   let mut stack = b.v_stack(8.0);
   stack = b.push_div(stack, switch);
   stack = channel_prompt(b, stack, &gate);
   if chosen == active {
      return stack;
   }
   // A Discord staged for the switch goes in through the launcher's own
   // restart, which a stale launcher wouldn't do.
   #[cfg(any(windows, target_os = "linux"))]
   let restart = if matches!(
      crate::discord_update::state(),
      crate::discord_update::State::Ready(_)
   ) {
      Action::DiscordUpdate(DiscordStep::Restart)
   } else {
      Action::RestartFourCord
   };
   #[cfg(not(any(windows, target_os = "linux")))]
   let restart = Action::RestartFourCord;
   b.push_div(
      stack,
      b.action_row(
         "fourcord-channel-restart",
         "Yeniden Başlatma Gerekli",
         &format!(
            "Başlatıcı Discord'u tekrar açtığında {} kanalından 4Cord indirecek.",
            chosen.label()
         ),
         "Discord'u Yeniden Başlat",
         BtnVariant::Primary,
         BtnSize::Medium,
         restart,
      ),
   )
}

/// What a switch to prerelease waits on or found, under the switch.
fn channel_prompt(b: &Builder, mut stack: RawDiv, gate: &crate::channel_gate::Gate) -> RawDiv {
   use crate::channel_gate::Gate;

   match gate {
      Gate::Offer(pin) => {
         let (title, body) = crate::channel_gate::offer_text(pin);
         stack = b.push_div(stack, b.text_block(&title, &body));
         let mut buttons = b.h_row(8.0, false);
         buttons = b.push_button(
            buttons,
            "fourcord-channel-download",
            "İndir",
            BtnVariant::Primary,
            BtnSize::Medium,
            Action::ChannelStep(ChannelStep::Download),
         );
         buttons = b.push_button(
            buttons,
            "fourcord-channel-cancel",
            "İptal",
            BtnVariant::Secondary,
            BtnSize::Medium,
            Action::ChannelStep(ChannelStep::Cancel),
         );
         stack = b.push_div(stack, buttons);
      },
      #[cfg(any(windows, target_os = "linux"))]
      Gate::Staging(pin) => {
         let (line, fraction) =
            crate::discord_update::describe(&crate::discord_update::state());
         stack = b.push_div(
            stack,
            b.action_row(
               "fourcord-channel-staging",
               &format!("Ön sürüm için Discord {} indiriliyor", pin.version),
               &line,
               "İptal",
               BtnVariant::Secondary,
               BtnSize::Medium,
               Action::ChannelStep(ChannelStep::Cancel),
            ),
         );
         stack = b.push_div(stack, b.progress_bar(fraction.unwrap_or(0.0)));
      },
      Gate::Refused(why) => {
         stack = b.push_div(stack, b.text_block("Kanal değiştirilmedi", why));
      },
      Gate::Note(note) => {
         stack = b.push_div(stack, b.text_block("Discord", note));
      },
      _ => {},
   }
   stack
}

/// Asks for explicit confirmation before enabling FourCord Developer Mode.
pub(super) fn confirm_developer_mode() {
   use crate::modal::{
      ModalButton,
      ModalSection,
      PageModalSpec,
   };

   let page_id = Arc::new(OnceLock::<u64>::new());
   let close_id = Arc::clone(&page_id);
   let id = crate::modal::open_page(PageModalSpec {
      title:    "4Cord Geliştirici Modu açılsın mı?".to_owned(),
      sections: vec![
         ModalSection::Text {
            title: Some("Bu mod açıkken destek verilmez".to_owned()),
            text:  "Geliştirici Modu, manifestlerden doğrulanmamış veya eski Discord sürümleri \
                    yüklemek gibi desteklenmeyen araçları açar. Bu şekilde yüklenen sürümler 4Cord \
                    yamalarını bozabilir veya Discord'u çökertebilir.\n\nAyrıca eklentiler klasörüne \
                    koyduğun, onaylanmamış eklenti dosyaları da yüklenir; bunu yalnızca kendi \
                    eklentini denemek için kullan.\n\nGeliştirici Modu açıkken \
                    destek verilmeyecektir."
               .to_owned(),
         },
         ModalSection::Footer(vec![ModalButton {
            label:    "Geliştirici Modunu Aç".to_owned(),
            danger:   true,
            primary:  false,
            on_press: Arc::new(move || {
               if let Some(&id) = close_id.get() {
                  crate::modal::close_page(id);
               }
               crate::config::update(|config| config.developer_mode = true);
               phoenix_runtime::set_developer_plugins(true);
               std::thread::spawn(crate::config::save_or_report);
               log::warn!("fourcord developer mode enabled");
               crate::settings::refresh();
            }),
         }]),
      ],
   });
   let _ = page_id.set(id);
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) fn run_discord_step(step: DiscordStep) {
   use crate::discord_update as discord;
   match step {
      DiscordStep::Check => discord::check(),
      DiscordStep::Download => discord::download(),
      DiscordStep::Cancel => discord::cancel(),
      DiscordStep::Restart => discord::restart(),
      DiscordStep::RefreshManifests => discord::refresh_manifests(),
      DiscordStep::SelectManifest(index) => {
         UI_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .manifest_open = false;
         discord::select_manifest(index);
      },
      DiscordStep::ToggleManifestMenu => {
         let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
         ui.manifest_open = !ui.manifest_open;
         drop(ui);
         crate::settings::refresh();
      },
      DiscordStep::InstallSelected => discord::install_selected_manifest(),
      DiscordStep::CustomManifest => open_custom_manifest_prompt(),
   }
}

/// Developer-mode inline select and controls to install any Discord
/// build from live manifests or a custom channel/version.
#[cfg(any(windows, target_os = "linux"))]
fn discord_manifest_row(b: &Builder) -> RawDiv {
   use crate::discord_update::{
      self as discord,
      ManifestState,
   };

   let state = discord::manifests();
   if matches!(state, ManifestState::Unchecked) {
      discord::refresh_manifests();
   }
   let busy = discord::busy();
   let mut stack = b.v_stack(10.0);

   match state {
      ManifestState::Unchecked | ManifestState::Loading => {
         b.push_div(
            stack,
            b.action_row(
               "fourcord-discord-manifest-loading",
               "Discord Manifest Sürümleri",
               "Canlı Discord manifestleri (canary, development, ptb, stable) ve 4Cord'un \
                sabitlediği sürüm alınıyor...",
               "Yükleniyor...",
               BtnVariant::Secondary,
               BtnSize::Medium,
               Action::DiscordUpdate(DiscordStep::RefreshManifests),
            ),
         )
      },
      ManifestState::Loaded { catalog, selected } => {
         let desc = "Geliştirici Modu: Canlı manifestlerden herhangi bir Discord sürümünü seç \
                     (sürüm düşürme ve kanal değiştirme dahil) veya özel kanal ve sürüm gir.";
         stack = b.push_div(stack, b.text_block("Discord Manifest Sürümleri", desc));
         let actions = discord_manifest_actions(b, !catalog.entries.is_empty(), busy);
         if catalog.entries.is_empty() {
            return b.push_div(stack, actions);
         }
         discord_manifest_picker(b, stack, &catalog.entries, selected, actions)
      },
   }
}

#[cfg(any(windows, target_os = "linux"))]
fn discord_manifest_actions(b: &Builder, has_entries: bool, busy: bool) -> RawDiv {
   let mut actions = b.h_row(8.0, true);
   if has_entries {
      let install_label = if busy { "Çalışıyor..." } else { "Yükle" };
      actions = b.push_button(
         actions,
         "fourcord-discord-manifest-install",
         install_label,
         BtnVariant::Primary,
         BtnSize::Medium,
         Action::DiscordUpdate(DiscordStep::InstallSelected),
      );
   }
   actions = b.push_button(
      actions,
      "fourcord-discord-manifest-custom",
      "Özel...",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::DiscordUpdate(DiscordStep::CustomManifest),
   );
   b.push_button(
      actions,
      "fourcord-discord-manifest-refresh",
      "Yenile",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::DiscordUpdate(DiscordStep::RefreshManifests),
   )
}

#[cfg(any(windows, target_os = "linux"))]
fn discord_manifest_picker(
   b: &Builder,
   mut stack: RawDiv,
   entries: &[crate::discord_update::ManifestEntry],
   selected: usize,
   actions: RawDiv,
) -> RawDiv {
   let chosen = selected.min(entries.len().saturating_sub(1));
   let names: Vec<&str> = entries.iter().map(|entry| entry.label.as_str()).collect();
   let choose = register_action(Action::Choose(
      (0..entries.len())
         .map(|idx| Action::DiscordUpdate(DiscordStep::SelectManifest(idx)))
         .collect(),
   ));

   let mut controls = b.h_row(12.0, true);
   if b.sym.div_push_any.is_some()
      && let Some(mut select) = native_select(
         "fourcord-discord-manifest-select",
         &names,
         Some(chosen),
         &raw const SELECT_FN_VTBL,
         choose,
      )
   {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], fraction(0.55)));
      if b.push_any(&mut wrap, &mut select) {
         controls = b.push_div(controls, wrap);
         controls = b.push_div(controls, actions);
         return b.push_div(stack, controls);
      }
   }

   let open = UI_STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .manifest_open;
   let labels: Vec<(&str, bool)> = names
      .iter()
      .enumerate()
      .map(|(idx, &label)| (label, idx == chosen))
      .collect();
   let current_label = names.get(chosen).copied().unwrap_or("Sürüm seç");
   let (picker, menu) = b.dropdown(current_label, open, &labels, false, |div, at| {
      let action = at.map_or(
         Action::DiscordUpdate(DiscordStep::ToggleManifestMenu),
         |idx| Action::DiscordUpdate(DiscordStep::SelectManifest(idx)),
      );
      b.clickable(div, action)
   });
   controls = b.push_div(controls, picker);
   controls = b.push_div(controls, actions);
   stack = b.push_div(stack, controls);
   if let Some(menu) = menu {
      stack = b.push_div(stack, menu);
   }
   stack
}

#[cfg(any(windows, target_os = "linux"))]
fn open_custom_manifest_prompt() {
   use crate::modal::Prompt;

   if crate::discord_update::busy() {
      phoenix_ui_desktop::toast("Zaten bir Discord indirmesi devam ediyor.");
      return;
   }
   let known = crate::discord_update::known_manifests();
   crate::modal::open_prompt(Prompt {
      title:     "Kanal ve sürüm (ör. canary 2.0.100809 veya development 2.0.1)".to_owned(),
      on_submit: Arc::new(move |text| {
         match crate::discord_update::parse_custom_manifest(&text, &known) {
            Ok(entry) => crate::discord_update::install_manifest(entry),
            Err(err) => phoenix_ui_desktop::toast(&err),
         }
      }),
   });
}

/// Discord's own update: the pinned build, downloaded only on a press, with
/// a bar while it downloads.
#[cfg(any(windows, target_os = "linux"))]
fn discord_row(b: &Builder) -> RawDiv {
   use crate::discord_update::{
      self as discord,
      State,
   };
   let state = discord::state();
   if matches!(state, State::Unchecked) {
      discord::check();
   }
   let (line, fraction) = discord::describe(&state);
   let (label, variant, step) = match state {
      State::Unchecked | State::Checking => {
         ("Denetleniyor...", BtnVariant::Secondary, DiscordStep::Check)
      },
      State::Current => ("Tekrar Denetle", BtnVariant::Secondary, DiscordStep::Check),
      #[cfg(target_os = "linux")]
      State::Unmanaged => ("Tekrar Denetle", BtnVariant::Secondary, DiscordStep::Check),
      #[cfg(windows)]
      State::ChannelInstall => ("Tekrar Denetle", BtnVariant::Secondary, DiscordStep::Check),
      State::Available(_) => ("İndir", BtnVariant::Primary, DiscordStep::Download),
      State::Downloading { .. } => ("İptal", BtnVariant::Secondary, DiscordStep::Cancel),
      State::Unpacking(_) => ("Çalışıyor...", BtnVariant::Secondary, DiscordStep::Check),
      State::Ready(_) => ("Discord'u Yeniden Başlat", BtnVariant::Primary, DiscordStep::Restart),
      State::Failed(_) => ("Tekrar Dene", BtnVariant::Secondary, DiscordStep::Check),
   };
   let row = b.action_row(
      "fourcord-discord-update",
      "Discord",
      &line,
      label,
      variant,
      BtnSize::Medium,
      Action::DiscordUpdate(step),
   );
   let Some(fraction) = fraction else {
      return row;
   };
   let mut stack = b.v_stack(8.0);
   stack = b.push_div(stack, row);
   b.push_div(stack, b.progress_bar(fraction))
}

/// The installed Discord and the builds FourCord is tested with. Discord's
/// own updater keeps it current on macOS, so there is nothing to download.
#[cfg(target_os = "macos")]
fn discord_info_row(b: &Builder) -> Option<RawDiv> {
   static FETCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

   let Some(pins) = crate::discord_pins::last() else {
      if !FETCHING.swap(true, std::sync::atomic::Ordering::Relaxed) {
         std::thread::spawn(|| {
            if crate::discord_pins::fetch().is_ok() {
               crate::settings::refresh();
            }
         });
      }
      return None;
   };
   let line = pins.summary(crate::discord_version::installed().as_deref());
   (!line.is_empty()).then(|| b.text_block("Discord", &line))
}

fn server_row(b: &Builder) -> RawDiv {
   b.action_row(
      "fourcord-join-server",
      "4Cord GitHub",
      "Kaynak kodunu incele, hata bildir ve yeni sürümleri takip et.",
      "GitHub'ı Aç",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::JoinServer,
   )
}

fn update_state() -> (String, &'static str, BtnVariant, Action) {
   let status = update::status();
   if update::busy() {
      return (
         status.unwrap_or_else(|| "Güncellemeler denetleniyor...".to_owned()),
         "Çalışıyor...",
         BtnVariant::Secondary,
         Action::CheckUpdates,
      );
   }
   if let Some(found) = update::found() {
      if let Some(version) = &found.loader
         && crate::update_is_staged(&found)
      {
         return (
            format!("4Cord {version} hazır. Uygulamak için yeniden başlat."),
            "4Cord'u Yeniden Başlat",
            BtnVariant::Primary,
            Action::RestartFourCord,
         );
      }
      if let Some(version) = &found.loader
         && let Some(why) = crate::managed::kept(version)
         && !crate::loader_is_installed(version)
      {
         return (
            status.unwrap_or_else(|| {
               format!(
                  "4Cord {version} yüklendi ancak yeniden başlatma yükleyemedi: {}.",
                  why.describe()
               )
            }),
            "Güncellemeleri Uygula",
            BtnVariant::Primary,
            Action::ApplyUpdates,
         );
      }
      if !found.plugins.is_empty() {
         let plugins = found.plugins.join(", ");
         let desc = found.loader.as_ref().map_or_else(
            || {
               development_note().map_or_else(
                  || format!("Eklenti güncellemeleri hazır: {plugins}"),
                  |note| format!("Eklenti güncellemeleri hazır: {plugins} · {note}"),
               )
            },
            |version| {
               let hint = if crate::loader_is_installed(version) {
                  " (uygulamak için yeniden başlat)"
               } else if crate::recovery::installs_loader() {
                  ""
               } else {
                  " (güncellemek için yeniden başlat)"
               };
               format!("Eklenti güncellemeleri hazır: {plugins} · 4Cord {version} mevcut{hint}")
            },
         );
         return (
            desc,
            "Güncellemeleri Uygula",
            BtnVariant::Primary,
            Action::ApplyUpdates,
         );
      }
      if let Some(version) = found.loader {
         if crate::recovery::installs_loader() {
            return (
               status.unwrap_or_else(|| format!("4Cord {version} mevcut.")),
               "Güncellemeleri Uygula",
               BtnVariant::Primary,
               Action::ApplyUpdates,
            );
         }
         return (
            format!("4Cord {version} mevcut — güncellemek için 4Cord'u yeniden başlat."),
            "Güncellemeleri Denetle",
            BtnVariant::Secondary,
            Action::CheckUpdates,
         );
      }
   }
   (
      status.unwrap_or_else(|| {
         development_note().map_or_else(
            || {
               format!(
                  "4Cord {RELEASE} güncel (derleme {}).",
                  update::VERSION
               )
            },
            |note| format!("{note}. 4Cord {RELEASE} (derleme {}).", update::VERSION),
         )
      }),
      "Güncellemeleri Denetle",
      BtnVariant::Secondary,
      Action::CheckUpdates,
   )
}

/// The update page's line for a development build, which never takes the
/// site's loader.
fn development_note() -> Option<String> {
   crate::managed::loader().updates().development_note()
}
