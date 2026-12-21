//! The FourCord page shell: the content column, the hero card, the tab bar,
//! and the toolbar above the plugin list.

use std::ffi::c_void;

use phoenix_runtime::{
   PluginInfo,
   update,
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   RELEASE,
   RawAnyElement,
   RawDiv,
   SELECT_FN_VTBL,
   Tab,
   UiState,
   W_FULL,
   backup_tab,
   chrome,
   general,
   gpui_px,
   native_select,
   plugins,
   register_action,
   themes,
};
use crate::modal::PageField;

/// Draws the whole page into `sret`, centred in Discord's settings pane.
pub(super) fn render(
   b: &Builder,
   ui: &UiState,
   all: &[PluginInfo],
   sret: *mut RawAnyElement,
   window: *mut c_void,
   app: *mut c_void,
) {
   const ALIGN_CENTER: u8 = 4;
   let mut page = b.v_stack(0.0);
   b.style_div(&mut page, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   let mut column = b.v_stack(14.0);
   b.style_div(&mut column, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.max_size[0], gpui_px(chrome::CONTENT_WIDTH));
   });

   column = b.push_div(column, hero(b, all));
   if !crate::settings::has_sidebar_pages() {
      column = b.push_div(column, tabs(b, ui));
      column = b.push_div(column, b.divider());
   }

   column = match ui.tab {
      Tab::Plugins => {
         let search = crate::modal::search_field(app, window);
         plugins::render_tab(b, column, all, ui, search)
      },
      Tab::Themes => themes::render_tab(b, column),
      Tab::General => general::render_tab(b, column),
      Tab::Updater => b.push_div(column, general::updater_card(b)),
      Tab::Backup => backup_tab::render_tab(b, column),
   };

   page = b.push_div(page, column);
   b.write_any(page, sret);
}

/// The one card above every tab: which FourCord this is, what state it is in,
/// and the two actions that matter everywhere.
fn hero(b: &Builder, all: &[PluginInfo]) -> RawDiv {
   let total = crate::official::list().len();
   let enabled = all
      .iter()
      .filter(|plugin| crate::official::find(&plugin.name).is_some() && plugin.state.is_on())
      .count();
   let counts = if total == 0 {
      phoenix_runtime::i18n::tf("v{} · Henüz eklenti yüklü değil", &[&RELEASE])
   } else {
      phoenix_runtime::i18n::tf("v{} · {} / {} eklenti aktif", &[&RELEASE, &enabled, &total])
   };

   let mut hero = b.card(10.0, 18.0, 12.0, 0.24);
   let mut top = b.h_row(16.0, true);
   let mut names = b.v_stack(4.0);
   // The styled lines need optional symbols; a build without them still names
   // FourCord and its version through the required text block.
   match (
      b.text_line_weighted("4Cord", b.theme.text, 24.0, Some(600.0)),
      b.text_line(&counts, b.theme.muted, 14.0),
   ) {
      (Some(title), Some(sub)) => {
         names = b.push_div(names, title);
         names = b.push_div(names, sub);
      },
      _ => names = b.push_div(names, b.text_block("4Cord", &counts)),
   }
   top = b.push_div(top, names);

   let mut actions = b.h_row(8.0, false);
   actions = b.push_button(
      actions,
      "fourcord-header-reload",
      phoenix_runtime::i18n::t("Tümünü Yenile"),
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::ReloadAll,
   );
   if crate::config::load().developer_mode {
      actions = b.push_button(
         actions,
         "fourcord-header-devtools",
         phoenix_runtime::i18n::t("Geliştirici Araçları"),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::OpenDevTools,
      );
   }
   top = b.push_div(top, actions);
   hero = b.push_div(hero, top);

   // What is wrong or waiting. A healthy, current build shows no chips.
   let mut chips = b.h_row(8.0, false);
   let mut shown = false;
   let health = crate::health::snapshot();
   let failed = health.feature_failures().len();
   if failed > 0 {
      let label = phoenix_runtime::i18n::tf("Bu Discord sürümünde {} yama devre dışı", &[&failed]);
      if let Some(chip) = b.chip(&label, b.theme.danger, 0.16) {
         chips = b.push_div(chips, chip);
         shown = true;
      }
   }
   let degraded = health.degraded().len();
   if degraded > 0 {
      let label = phoenix_runtime::i18n::tf("{} yama kısmen çalışıyor", &[&degraded]);
      if let Some(chip) = b.chip(&label, b.theme.accent, 0.16) {
         chips = b.push_div(chips, chip);
         shown = true;
      }
   }
   if crate::safe_mode::reason().is_some()
      && let Some(chip) = b.chip(phoenix_runtime::i18n::t("Güvenli mod: eklentiler kapalı"), b.theme.danger, 0.16)
   {
      chips = b.push_div(chips, chip);
      shown = true;
   }
   if let Some(found) = update::found()
      && let Some(chip) = b.chip(
         if crate::update_is_staged(&found) {
            phoenix_runtime::i18n::t("Uygulamak için yeniden başlat")
         } else {
            phoenix_runtime::i18n::t("Güncelleme mevcut")
         },
         b.theme.positive,
         0.16,
      )
   {
      chips = b.push_div(chips, chip);
      shown = true;
   }
   if !shown {
      return hero;
   }
   b.push_div(hero, chips)
}

/// The tab row shown when the native sidebar cannot host FourCord's pages.
fn tabs(b: &Builder, ui: &UiState) -> RawDiv {
   let mut bar = b.h_row(8.0, false);
   for tab in Tab::ALL.into_iter().filter(|tab| tab.shown()) {
      let variant = if ui.tab == tab {
         BtnVariant::Primary
      } else {
         BtnVariant::Secondary
      };
      bar = b.push_button(
         bar,
         tab.id(),
         tab.title(),
         variant,
         BtnSize::Small,
         Action::SetTab(tab),
      );
   }
   bar
}

/// A dropdown above the grid: its label, whether its menu shows, and each
/// option with whether it is the chosen one.
pub(super) struct Dropdown {
   pub(super) label:   &'static str,
   pub(super) open:    bool,
   pub(super) toggle:  Action,
   pub(super) options: Vec<(&'static str, bool, Action)>,
}

/// The toolbar: search, then the filter picker with `actions` beside it.
/// Returns what the search box holds.
pub(super) fn toolbar(
   b: &Builder,
   root: RawDiv,
   search: Option<PageField>,
   dropdown: &Dropdown,
   actions: RawDiv,
) -> (RawDiv, String) {
   let mut bar = b.card(10.0, 12.0, 10.0, 0.22);
   let mut query = String::new();
   if let Some(mut field) = search {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
      if b.push_any(&mut wrap, &mut field.element) {
         bar = b.push_div(bar, wrap);
         query = field.text;
      }
   }

   let mut row = b.h_row(10.0, true);
   // Discord's own select, where this build has one.
   let mut native = false;
   let names: Vec<&str> = dropdown.options.iter().map(|&(label, ..)| label).collect();
   let chosen = dropdown.options.iter().position(|&(_, chosen, _)| chosen);
   let choose = register_action(Action::Choose(
      dropdown
         .options
         .iter()
         .map(|(.., action)| action.clone())
         .collect(),
   ));
   let id = "fourcord-plugin-filter";
   if b.sym.div_push_any.is_some()
      && let Some(mut select) = native_select(id, &names, chosen, &raw const SELECT_FN_VTBL, choose)
   {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], gpui_px(190.0)));
      if b.push_any(&mut wrap, &mut select) {
         row = b.push_div(row, wrap);
         native = true;
      }
   }
   let menu = if native {
      None
   } else {
      let labels: Vec<(&str, bool)> = dropdown
         .options
         .iter()
         .map(|&(label, chosen, _)| (label, chosen))
         .collect();
      let (mut picker, picker_menu) =
         b.dropdown(dropdown.label, dropdown.open, &labels, false, |div, at| {
            let action = at.map_or_else(
               || dropdown.toggle.clone(),
               |at| dropdown.options[at].2.clone(),
            );
            b.clickable(div, action)
         });
      b.style_div(&mut picker, |s| s.length(s.at.size[0], gpui_px(190.0)));
      row = b.push_div(row, picker);
      picker_menu
   };
   row = b.push_div(row, actions);
   bar = b.push_div(bar, row);

   if let Some(mut menu) = menu {
      b.style_div(&mut menu, |s| s.length(s.at.size[0], gpui_px(190.0)));
      bar = b.push_div(bar, menu);
   }
   (b.push_div(root, bar), query)
}
