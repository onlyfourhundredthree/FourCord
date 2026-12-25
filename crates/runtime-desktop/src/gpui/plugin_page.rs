//! A plugin's modal page: what it is and reaches, its actions, and its
//! settings while it is on.

use std::{
   ffi::c_void,
   ptr,
   sync::{
      Arc,
      Mutex,
      PoisonError,
   },
};

use phoenix_runtime::{
   Align,
   Chosen,
   Control,
   PageControl,
   PageEvent,
   PageKind,
   PageNode,
   Platform as _,
   SliderMark,
   Space,
   TextStyle,
   i18n::{
      t,
      tf,
   },
};

use super::{
   Action,
   DesktopCompat,
   run,
   supports_accessories,
};
use crate::modal::{
   ModalButton,
   ModalSection,
   OnPress,
   PageModalSpec,
   SettingField,
};

/// The plugin and shortcut key waiting for keys on a plugin's page.
static RECORDING: Mutex<Option<(String, String)>> = Mutex::new(None);

/// The page the last gear or info icon opened and its plugin, rebuilt after
/// each change on it.
static PLUGIN_PAGE: Mutex<Option<(u64, String)>> = Mutex::new(None);
/// The plugin and setting key whose dropdown is open on a plugin's page.
static OPEN_SELECT: Mutex<OpenSelect> = Mutex::new(OpenSelect {
   opened: 0,
   select: None,
});

struct OpenSelect {
   /// Counts plugin pages opened, so a toggle queued on a closed page does
   /// not open a dropdown on the next one.
   opened: u64,
   select: Option<(String, String)>,
}

/// Opens `name`'s settings page, or its details when it has no settings.
pub(super) fn open(name: &str, window: *mut c_void, app: *mut c_void) {
   // Without text elements every label and option on the page would be blank.
   if !supports_accessories() {
      log::warn!("desktop plugin page: GPUI text elements unavailable, not opening {name}");
      return;
   }
   crate::modal::refill_page_fields();
   stop_recording();
   {
      let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
      open.opened += 1;
      open.select = None;
   }
   if let Some(spec) = page(name) {
      crate::modal::prime_page(&spec, app, window);
      *PLUGIN_PAGE.lock().unwrap_or_else(PoisonError::into_inner) =
         Some((crate::modal::open_page(spec), name.to_owned()));
   }
}

/// The open plugin page's id, if it is `name`'s. A press handled after
/// another plugin's page opened must leave that page alone.
fn page_id(name: &str) -> Option<u64> {
   PLUGIN_PAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|(_, owner)| owner == name)
      .map(|(id, _)| *id)
}

/// Shows `name`'s page again with what changed, and the cards under it.
pub(super) fn refresh(name: &str) {
   if let (Some(id), Some(spec)) = (page_id(name), page(name)) {
      crate::modal::replace_page(id, spec);
   }
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::redraw::invalidate_or_fallback(&[
      crate::redraw::Target::Settings,
      crate::redraw::Target::Overlays,
   ]);
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   crate::modal::force_redraw();
}

fn page_button(
   label: &str,
   primary: bool,
   on_press: impl Fn() + Send + Sync + 'static,
) -> ModalButton {
   ModalButton {
      label: label.to_owned(),
      danger: false,
      primary,
      on_press: Arc::new(on_press),
   }
}

/// A plugin's modal: what it is and reaches, its actions, and its settings
/// while it is on.
fn page(name: &str) -> Option<PageModalSpec> {
   let Some(plugin) = phoenix_runtime::plugins()
      .into_iter()
      .find(|p| p.name == name)
   else {
      // A plugin never switched on isn't loaded yet; its card still opens a
      // page from what the lists say about it.
      return listed_page(name);
   };
   let title = page_title(&plugin.name);
   let mut sections = Vec::new();
   if let Some(desc) = &plugin.header.description {
      sections.push(ModalSection::Text {
         title: None,
         text:  t(desc).to_owned(),
      });
   }
   sections.push(ModalSection::Text {
      title: Some(t("Hakkında").to_owned()),
      text:  about(&plugin),
   });
   sections.push(ModalSection::Footer(page_actions(&plugin)));
   if plugin.settings.is_empty() {
      return Some(PageModalSpec { title, sections });
   }
   if plugin.state.is_on() {
      for setting in &plugin.settings {
         sections.push(setting_section(&plugin.name, setting));
      }
   } else {
      sections.push(ModalSection::Text {
         title: Some(t("Ayarlar").to_owned()),
         text:  t("Ayarları değiştirmek için eklentiyi etkinleştir.").to_owned(),
      });
   }
   Some(PageModalSpec { title, sections })
}

/// The page's title: an official plugin's name in the interface language, a
/// community plugin's listed name, else the plugin's own name.
fn page_title(name: &str) -> String {
   if let Some(official) = crate::official::find(name) {
      return phoenix_runtime::official::translated_name(&official);
   }
   phoenix_runtime::community::find(name).map_or_else(|| name.to_owned(), |entry| entry.name)
}

/// The page of an official or community plugin that isn't installed yet:
/// what it is, with its switch on the card.
fn listed_page(name: &str) -> Option<PageModalSpec> {
   let (description, version) = if let Some(official) = crate::official::find(name) {
      (official.translated_description(), official.version)
   } else {
      let entry = phoenix_runtime::community::find(name)?;
      (entry.description, entry.version)
   };
   Some(PageModalSpec {
      title:    page_title(name),
      sections: vec![
         ModalSection::Text {
            title: None,
            text:  description,
         },
         ModalSection::Text {
            title: Some(t("Hakkında").to_owned()),
            text:  format!("v{version}\n{}", t("Henüz yüklenmedi, açınca indirilir")),
         },
      ],
   })
}

/// The version and author the site lists for plugin `name`: its own entry for
/// official plugins, the community index's for community ones, and the
/// signed-in account as the site names it for a draft. A plugin the site
/// lists nowhere has neither.
fn listed(name: &str) -> (Option<String>, Option<String>) {
   if let Some(official) = crate::official::find(name) {
      let author = author_name(official.author_id(), official.author.as_deref());
      return (Some(official.version), author);
   }
   if let Some(entry) = phoenix_runtime::community::find(name) {
      let author = author_name(entry.author_id(), Some(&entry.author));
      return (Some(entry.version), author);
   }
   let me = phoenix_runtime::drafts::signed_in()
      .and_then(phoenix_runtime::authors::get)
      .map(|found| found.name);
   (None, me)
}

/// The name the site gives an author: what `/api/users/{id}.json` last
/// answered, else the copy in the plugin's index entry.
fn author_name(id: Option<u64>, name: Option<&str>) -> Option<String> {
   id.and_then(phoenix_runtime::authors::get)
      .map(|found| found.name)
      .or_else(|| name.map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned))
}

/// What the plugin is, reaches, supports on desktop, and last failed with.
fn about(plugin: &phoenix_runtime::PluginInfo) -> String {
   let mut about = Vec::new();
   let (version, author) = listed(&plugin.name);
   // A draft the site does not list yet keeps the version its own file says.
   let version = version.or_else(|| plugin.header.version.clone());
   match (&version, &author) {
      (Some(version), Some(author)) => about.push(tf("v{} · Geliştirici: {}", &[version, author])),
      (Some(version), None) => about.push(format!("v{version}")),
      (None, Some(author)) => about.push(tf("Geliştirici: {}", &[author])),
      (None, None) => {},
   }
   if plugin.permissions.is_empty() {
      about.push(t("İzin gerekmiyor").to_owned());
   } else {
      let labels = plugin
         .permissions
         .iter()
         .map(|permission| phoenix_runtime::community::describe(*permission));
      about.push(tf("Erişim izinleri: {}", &[&labels.collect::<Vec<_>>().join(", ")]));
   }
   match DesktopCompat::of(&plugin.name, &plugin.header.platform) {
      DesktopCompat::Full => {},
      DesktopCompat::Partial => about.push(t("Kısmi masaüstü desteği").to_owned()),
      DesktopCompat::Unsupported => about.push(t("Bu platformda desteklenmiyor").to_owned()),
   }
   let broken = crate::holds::missing(&plugin.name);
   if plugin.state.is_on() && !broken.is_empty() {
      about.push(tf("Bu Discord sürümünde çalışmıyor: {}", &[&broken.join(", ")]));
   }
   if let Some(err) = plugin.state.error() {
      about.push(tf("Hata: {}", &[&err]));
   }
   about.join("\n")
}

/// Whether plugin `name`'s code may be edited here: not an official plugin,
/// whose file must stay the one the index lists, nor a wasm component.
pub(super) fn can_edit_code(name: &str) -> bool {
   !phoenix_runtime::official::allowed(name) && !phoenix_runtime::runs_wasm(name)
}

/// Edit Code, then Reload while the plugin runs, or Remove while it is off.
fn page_actions(plugin: &phoenix_runtime::PluginInfo) -> Vec<ModalButton> {
   let mut actions = Vec::new();
   // A wasm plugin has no JS source to edit, and an official plugin runs only
   // as the exact file the index lists, so its code isn't offered for editing.
   if can_edit_code(&plugin.name) {
      let owned = plugin.name.clone();
      actions.push(page_button(t("Kodu Düzenle"), false, move || {
         // Edit Code does not touch the GPUI window or app context.
         run(
            Action::EditPluginCode(owned.clone()),
            ptr::null_mut(),
            ptr::null_mut(),
         );
      }));
   }
   if plugin.state.is_on() && plugin.installed {
      let owned = plugin.name.clone();
      actions.push(page_button(t("Yeniden Yükle"), false, move || {
         phoenix_runtime::reload(&owned);
         refresh(&owned);
      }));
   }
   if !plugin.state.is_on() && plugin.installed {
      let owned = plugin.name.clone();
      actions.push(ModalButton {
         label:    t("Kaldır").to_owned(),
         danger:   true,
         primary:  false,
         on_press: Arc::new(move || {
            // Removing a plugin does not touch the GPUI window or app context.
            run(
               Action::UninstallPlugin(owned.clone()),
               ptr::null_mut(),
               ptr::null_mut(),
            );
            if let Some(id) = page_id(&owned) {
               crate::modal::close_page(id);
            }
         }),
      });
   }
   actions
}

/// One setting on a plugin's modal. Each change shows the page again.
fn setting_section(plugin: &str, setting: &phoenix_runtime::Setting) -> ModalSection {
   let title = |shown: Option<&str>| {
      let mut line = setting.title.clone();
      for part in [setting.description.as_deref(), shown]
         .into_iter()
         .flatten()
      {
         if !part.is_empty() {
            line.push_str(" · ");
            line.push_str(part);
         }
      }
      Some(line)
   };
   let (plugin, key) = (plugin.to_owned(), setting.key.clone());
   match &setting.control {
      Control::Switch(checked) => {
         ModalSection::Switch {
            id:          format!("fourcord-set-{plugin}-{key}"),
            label:       setting.title.clone(),
            description: setting.description.clone(),
            checked:     *checked,
            on_toggle:   Arc::new(move |on| {
               phoenix_runtime::set_setting(&plugin, &key, Chosen::Switch(on));
               refresh(&plugin);
            }),
         }
      },
      Control::Select { options, chosen } => {
         select_section(&plugin, &key, setting, options, Picked::One(chosen))
      },
      Control::Multi { options, chosen } => {
         select_section(&plugin, &key, setting, options, Picked::Many(chosen))
      },
      Control::Slider { .. } => slider_section(&plugin, &key, setting),
      Control::Button => {
         ModalSection::Buttons {
            title:   setting.description.clone(),
            buttons: vec![page_button(&setting.title, false, move || {
               phoenix_runtime::press(&plugin, &key);
            })],
         }
      },
      Control::Shortcut { keys, default } => shortcut_section(plugin, key, setting, keys, default),
      Control::Notice { danger } => {
         ModalSection::Notice {
            title:  setting.title.clone(),
            text:   setting.description.clone().unwrap_or_default(),
            danger: *danger,
         }
      },
      Control::Text(value) => {
         ModalSection::Field {
            id:          format!("fourcord-set-{plugin}-{key}"),
            label:       setting.title.clone(),
            description: setting.description.clone(),
            initial:     value.clone(),
            multiline:   setting.multiline,
            on_change:   Arc::new(move |text| {
               phoenix_runtime::set_setting(&plugin, &key, Chosen::Text(text));
            }),
         }
      },
      Control::Number(value) => {
         ModalSection::Field {
            id:          format!("fourcord-set-{plugin}-{key}"),
            label:       setting.title.clone(),
            description: setting.description.clone(),
            initial:     value.to_string(),
            multiline:   false,
            // Text that is not a number yet waits for the next change.
            on_change:   Arc::new(move |text| {
               if let Ok(number) = text.trim().parse::<f64>()
                  && number.is_finite()
               {
                  phoenix_runtime::set_setting(&plugin, &key, Chosen::Number(number));
               }
            }),
         }
      },
      // A secret is never drawn, so it is typed into the editor, which starts
      // empty.
      Control::Secret(value) => {
         let shown = if value.is_empty() { t("ayarlanmadı") } else { t("ayarlı") };
         let reopen = plugin.clone();
         let field = SettingField {
            plugin,
            key,
            title: setting.title.clone(),
            // Closing the editor brings the page back, still showing the old
            // value.
            then: Some(Arc::new(move || refresh(&reopen))),
         };
         ModalSection::Buttons {
            title:   title(Some(shown)),
            buttons: vec![page_button(t("Düzenle"), false, move || {
               crate::modal::open_setting_editor(field.clone());
            })],
         }
      },
   }
}

/// The first tree id of plugin sliders, clear of the ids wasm pages count up
/// from 1 and of the theme dialogs' from `1 << 62`.
const SLIDER_TREES: u64 = 1 << 61;
/// The plugin and key of each slider given a tree id, which is its place here
/// plus [`SLIDER_TREES`], so a slider keeps its native state across rebuilds.
static SLIDER_KEYS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn slider_tree(plugin: &str, key: &str) -> u64 {
   let at = {
      let mut keys = SLIDER_KEYS.lock().unwrap_or_else(PoisonError::into_inner);
      keys
         .iter()
         .position(|(owner, held)| owner == plugin && held == key)
         .unwrap_or_else(|| {
            keys.push((plugin.to_owned(), key.to_owned()));
            keys.len() - 1
         })
   };
   SLIDER_TREES + at as u64
}

/// The slider's value as dragging reports it, snapped to the setting's own
/// range and step.
fn dragged_value(plugin: &str, key: &str, text: &str) -> Option<f64> {
   let number = text.trim().parse::<f64>().ok()?;
   let info = phoenix_runtime::plugins()
      .into_iter()
      .find(|info| info.name == plugin)?;
   let setting = info.settings.into_iter().find(|setting| setting.key == key)?;
   let Control::Slider { min, max, step, .. } = setting.control else {
      return None;
   };
   Some(phoenix_runtime::js::snap_slider(number, min, max, step))
}

/// A slider setting as Discord's slider under its title and current value.
/// Where this build has no slider it is a dropdown of the same stops.
#[expect(clippy::cast_possible_truncation, reason = "the slider takes f32")]
fn slider_section(plugin: &str, key: &str, setting: &phoenix_runtime::Setting) -> ModalSection {
   let Control::Slider {
      min,
      max,
      step,
      markers,
      value,
   } = &setting.control
   else {
      unreachable!("only slider settings come here");
   };
   if crate::Desktop.page_control(PageControl::Slider).is_err() {
      let stops = setting.control.stops();
      let shown = value.to_string();
      return select_section(plugin, key, setting, &stops, Picked::One(&shown));
   }
   let node = |key: u32, kind: PageKind| {
      PageNode {
         key,
         kind,
         children: Vec::new(),
      }
   };
   let mut label = format!("{} · {value}", setting.title);
   if let Some(description) = setting.description.as_deref().filter(|text| !text.is_empty()) {
      label.push_str(" · ");
      label.push_str(description);
   }
   let mut root = node(0, PageKind::Column {
      gap:   Space::Xs,
      align: Align::Stretch,
   });
   root.children = vec![
      node(1, PageKind::Text {
         text:  label,
         style: TextStyle::Label,
         color: None,
      }),
      node(2, PageKind::Slider {
         min:   *min as f32,
         max:   *max as f32,
         step:  *step as f32,
         value: *value as f32,
         marks: markers
            .iter()
            .map(|mark| {
               SliderMark {
                  value: *mark as f32,
                  label: Some(mark.to_string()),
               }
            })
            .collect(),
      }),
   ];
   let (owner, held) = (plugin.to_owned(), key.to_owned());
   ModalSection::Tree {
      page: slider_tree(plugin, key),
      root,
      on_event: Arc::new(move |event| {
         if let PageEvent::Typed(2, text) = event
            && let Some(number) = dragged_value(&owner, &held, &text)
         {
            phoenix_runtime::set_setting(&owner, &held, Chosen::Number(number));
            refresh(&owner);
         }
      }),
   }
}

/// A shortcut as Discord's keybind field: Edit Keybind records the next keys
/// pressed with Ctrl or Alt, Stop Recording gives up, and Reset goes back to
/// the default.
fn shortcut_section(
   plugin: String,
   key: String,
   setting: &phoenix_runtime::Setting,
   keys: &str,
   default: &str,
) -> ModalSection {
   let recording = RECORDING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|(owner, held)| *owner == plugin && *held == key);
   let on_edit: crate::modal::OnPress = if recording {
      let owner = plugin.clone();
      Arc::new(move || {
         stop_recording();
         refresh(&owner);
      })
   } else {
      let (owner, held) = (plugin.clone(), key.clone());
      Arc::new(move || {
         *RECORDING.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((owner.clone(), held.clone()));
         let (recorder, held) = (owner.clone(), held.clone());
         crate::shortcuts::record(move |pressed| {
            let owner = recorder;
            // A recording left behind by a page that closed takes nothing.
            let shown = crate::modal::is_open() && page_id(&owner).is_some();
            RECORDING.lock().unwrap_or_else(PoisonError::into_inner).take();
            if shown {
               phoenix_runtime::set_setting(&owner, &held, Chosen::Text(pressed.label()));
               refresh(&owner);
            }
            shown
         });
         refresh(&owner);
      })
   };
   let on_reset: Option<crate::modal::OnPress> = (keys != default && !recording).then(|| {
      let default = default.to_owned();
      Arc::new(move || {
         phoenix_runtime::set_setting(&plugin, &key, Chosen::Text(default.clone()));
         refresh(&plugin);
      }) as crate::modal::OnPress
   });
   ModalSection::Keybind {
      label: setting.title.clone(),
      description: setting.description.clone(),
      keys: keys.to_owned(),
      recording,
      on_edit,
      on_reset,
   }
}

fn stop_recording() {
   RECORDING.lock().unwrap_or_else(PoisonError::into_inner).take();
   crate::shortcuts::stop_recording();
}

/// What a select (one value) or multiselect (any number) setting holds.
#[derive(Clone, Copy)]
enum Picked<'a> {
   One(&'a str),
   Many(&'a [String]),
}

impl Picked<'_> {
   fn has(self, value: &str) -> bool {
      match self {
         Self::One(chosen) => chosen == value,
         Self::Many(chosen) => chosen.iter().any(|picked| picked == value),
      }
   }
}

/// A select or multiselect setting as a dropdown, open while [`OPEN_SELECT`]
/// names it. A multiselect's menu stays open while options are ticked.
fn select_section(
   plugin: &str,
   key: &str,
   setting: &phoenix_runtime::Setting,
   options: &[phoenix_runtime::Choice],
   picked: Picked<'_>,
) -> ModalSection {
   let this = (plugin.to_owned(), key.to_owned());
   let (opened, open) = {
      let open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
      (open.opened, open.select.as_ref() == Some(&this))
   };
   let labels: Vec<&str> = options
      .iter()
      .filter(|option| picked.has(&option.value))
      .map(|option| option.label.as_str())
      .collect();
   let shown = match (picked, labels.as_slice()) {
      (Picked::One(chosen), []) => chosen.to_owned(),
      (Picked::Many(_), []) => t("Hiçbiri").to_owned(),
      (_, [one]) => (*one).to_owned(),
      (_, [first, second]) => format!("{first}, {second}"),
      (_, [first, rest @ ..]) => tf("{} ve {} daha", &[first, &rest.len()]),
   };
   let many = matches!(picked, Picked::Many(_));
   let options = options
      .iter()
      .map(|option| {
         let (plugin, key, value) = (plugin.to_owned(), key.to_owned(), option.value.clone());
         // A second tick can land before the page rebuilds, so the press reads
         // what the setting holds then, and finds its option by value.
         let pick: OnPress = Arc::new(move || {
            if !many {
               let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
               if open
                  .select
                  .as_ref()
                  .is_some_and(|(owner, open_key)| *owner == plugin && *open_key == key)
               {
                  open.select = None;
               }
               drop(open);
            }
            if let Some(next) = phoenix_runtime::plugins()
               .into_iter()
               .find(|info| info.name == plugin)
               .and_then(|info| info.settings.into_iter().find(|setting| setting.key == key))
               .and_then(|setting| {
                  let options = match &setting.control {
                     Control::Select { options, .. } | Control::Multi { options, .. } => {
                        options.clone()
                     },
                     Control::Slider { .. } => setting.control.stops(),
                     _ => return None,
                  };
                  let at = options.iter().position(|choice| choice.value == value)?;
                  setting.control.pick(at)
               })
            {
               phoenix_runtime::set_setting(&plugin, &key, next);
            }
            refresh(&plugin);
         });
         (option.label.clone(), picked.has(&option.value), pick)
      })
      .collect();
   ModalSection::Select {
      id: format!("fourcord-set-{plugin}-{key}"),
      label: setting.title.clone(),
      description: setting.description.clone(),
      chosen: shown,
      open,
      checks: many,
      toggle: Arc::new(move || {
         let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
         if open.opened != opened {
            return;
         }
         open.select = if open.select.as_ref() == Some(&this) {
            None
         } else {
            Some(this.clone())
         };
         drop(open);
         refresh(&this.0);
      }),
      options,
   }
}
