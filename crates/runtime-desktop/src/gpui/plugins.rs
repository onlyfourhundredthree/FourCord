//! The Plugins tab: one toolbar for search, install and bulk actions, then an
//! equal-height card grid.

use phoenix_runtime::{
   PluginInfo,
   i18n::{
      t,
      tf,
   },
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   PluginFilter,
   RawDiv,
   UiState,
   chain,
   chrome::Theme,
   fraction,
   gpui_px,
   matches_query,
};

/// Settings' gear, for a card whose plugin or theme has settings.
pub(super) const GEAR_SVG: &str =
   "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill-rule=\"evenodd\" \
    d=\"M19.90 9.81 L22.64 10.17 L22.64 13.83 L19.90 14.19 L19.13 16.04 L20.82 18.23 L18.23 20.82 \
    L16.04 19.13 L14.19 19.90 L13.83 22.64 L10.17 22.64 L9.81 19.90 L7.96 19.13 L5.77 20.82 L3.18 \
    18.23 L4.87 16.04 L4.10 14.19 L1.36 13.83 L1.36 10.17 L4.10 9.81 L4.87 7.96 L3.18 5.77 L5.77 \
    3.18 L7.96 4.87 L9.81 4.10 L10.17 1.36 L13.83 1.36 L14.19 4.10 L16.04 4.87 L18.23 3.18 L20.82 \
    5.77 L19.13 7.96Z M12 8.6 A3.4 3.4 0 1 0 12 15.4 A3.4 3.4 0 1 0 12 8.6Z\"/></svg>";

/// An `i` in a ring, for a card whose plugin has only details.
const INFO_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                        fill-rule=\"evenodd\" d=\"M12 2 A10 10 0 1 0 12 22 A10 10 0 1 0 12 2Z M12 \
                        3.8 A8.2 8.2 0 1 1 12 20.2 A8.2 8.2 0 1 1 12 3.8Z M10.9 10.5 H13.1 V17 \
                        H10.9Z M12 6.4 A1.35 1.35 0 1 0 12 9.1 A1.35 1.35 0 1 0 12 6.4Z\"/></svg>";

/// The filters, the install buttons and the bulk controls, then the plugin
/// grid.
pub(super) fn render_tab(
   b: &Builder,
   root: RawDiv,
   plugins: &[PluginInfo],
   ui: &UiState,
   search: Option<crate::modal::PageField>,
) -> RawDiv {
   const FILTERS: [PluginFilter; 3] = [
      PluginFilter::All,
      PluginFilter::Enabled,
      PluginFilter::Disabled,
   ];
   let dropdown = super::page::Dropdown {
      label:   ui.filter.label(),
      open:    ui.filter_open,
      toggle:  Action::ToggleFilterMenu,
      options: FILTERS
         .into_iter()
         .map(|filter| {
            (
               filter.label(),
               filter == ui.filter,
               Action::SetFilter(filter),
            )
         })
         .collect(),
   };
   let (root, query) = super::page::toolbar(b, root, search, &dropdown, toolbar_actions(b));

   // FourCord's own plugins, like Vencord's fixed set, then the community
   // plugins the maintainers approved. Nothing is downloaded until a plugin is
   // first switched on; other files in the plugins folder are never offered.
   let cards = crate::official::list()
      .iter()
      .filter_map(|official| {
         let info = plugins.iter().find(|plugin| plugin.name == official.id);
         let on = info.is_some_and(|plugin| plugin.state.is_on());
         let name = phoenix_runtime::official::translated_name(official);
         let found = matches_query(&name, Some(t(&official.description)), &query)
            || matches_query(&official.name, None, &query)
            || matches_query(&official.id, Some(&official.tags.join(" ")), &query);
         (ui.filter.keeps(on) && found).then(|| {
            let version = info
               .and_then(|plugin| plugin.header.version.clone())
               .or_else(|| Some(official.version.clone()));
            // The author is a Discord id in the plugin's header, which the
            // site turns into a name and avatar. A plugin not installed yet
            // has its header only in the copy built into this loader.
            let author = info
               .and_then(|plugin| plugin.header.author.clone())
               .or_else(|| {
                  phoenix_runtime::official::compiled(&official.id)
                     .and_then(|source| phoenix_runtime::Header::from(source).author)
               });
            let meta = official_meta(b, version.as_deref(), author.as_deref());
            plugin_card(
               b,
               &official.id,
               &name,
               t(&official.description),
               meta,
               info,
            )
         })
      })
      .collect();
   let root = b.push_div(
      root,
      grid(b, t("Eklentiler"), cards, t("Mevcut filtrelere uyan eklenti yok.")),
   );

   // Read again now and then while the tab is open, so a plugin approved, or
   // taken down, while Discord runs shows without a restart.
   phoenix_runtime::community::refresh_if_stale(REFRESH_EVERY);
   phoenix_runtime::official::refresh_if_stale(REFRESH_EVERY);
   phoenix_runtime::drafts::refresh_reviews_if_stale(REFRESH_EVERY);
   let entries = phoenix_runtime::community::entries();
   let drafts = phoenix_runtime::drafts::list();
   let community = entries
      .iter()
      // The user's draft of their own published plugin stands in for it.
      .filter(|entry| !drafts.contains(&entry.id))
      .filter_map(|entry| {
         let info = plugins.iter().find(|plugin| plugin.name == entry.id);
         let on = info.is_some_and(|plugin| plugin.state.is_on());
         let found = matches_query(&entry.name, Some(&entry.description), &query)
            || matches_query(&entry.id, Some(&entry.tags.join(" ")), &query)
            || matches_query(&entry.author, None, &query);
         (ui.filter.keeps(on) && found).then(|| {
            let mut desc = entry.description.clone();
            let reach = entry.reach();
            if !reach.is_empty() {
               let names: Vec<_> = reach
                  .iter()
                  .map(|permission| phoenix_runtime::community::describe(*permission))
                  .collect();
               desc.push_str(t(" · İzinler: "));
               desc.push_str(&names.join(", "));
            }
            plugin_card(b, &entry.id, &entry.name, &desc, community_meta(b, entry), info)
         })
      })
      .collect();
   let empty = match phoenix_runtime::community::status() {
      phoenix_runtime::community::Status::Failed(err) if entries.is_empty() => {
         tf("Topluluk listesi alınamadı: {}", &[&err])
      },
      phoenix_runtime::community::Status::Loading | phoenix_runtime::community::Status::Idle
         if entries.is_empty() =>
      {
         t("Topluluk eklentileri yükleniyor...").to_owned()
      },
      _ if entries.is_empty() => t("Henüz onaylı topluluk eklentisi yok.").to_owned(),
      _ => t("Mevcut filtrelere uyan topluluk eklentisi yok.").to_owned(),
   };
   let root = b.push_div(root, grid(b, t("Topluluk Eklentileri"), community, &empty));

   // The plugins the user writes here, tried on this machine and sent for
   // review from their cards.
   let own_drafts = drafts
      .iter()
      .filter_map(|id| {
         let info = plugins.iter().find(|plugin| plugin.name == *id);
         let description = info
            .and_then(|plugin| plugin.header.description.as_deref())
            .unwrap_or_default();
         let on = info.is_some_and(|plugin| plugin.state.is_on());
         (ui.filter.keeps(on) && matches_query(id, Some(description), &query))
            .then(|| draft_card(b, id, description, info))
      })
      .collect();
   let root = b.push_div(
      root,
      grid(
         b,
         t("Taslaklarım"),
         own_drafts,
         t("Kendi eklentini yazmak için + Yeni Eklenti Oluştur'a bas."),
      ),
   );

   // Developer mode loads any file in the plugins folder, so an author can try
   // a plugin before submitting it; those files are listed apart.
   if !phoenix_runtime::developer_plugins() {
      return root;
   }
   let own = plugins
      .iter()
      .filter(|plugin| {
         crate::official::find(&plugin.name).is_none()
            && !entries.iter().any(|entry| entry.id == plugin.name)
            && !drafts.contains(&plugin.name)
            && matches_query(&plugin.name, plugin.header.description.as_deref(), &query)
            && ui.filter.keeps(plugin.state.is_on())
      })
      .map(|plugin| {
         plugin_card(
            b,
            &plugin.name,
            &plugin.name,
            plugin.header.description.as_deref().unwrap_or_default(),
            b.chip(t("Geliştirici · onaylanmamış"), BROKEN, 0.12),
            Some(plugin),
         )
      })
      .collect();
   b.push_div(
      root,
      grid(
         b,
         t("Geliştirici Eklentileri"),
         own,
         t("Denemek istediğin .js dosyasını eklentiler klasörüne koy ve Tümünü Yenile'ye bas."),
      ),
   )
}

/// Shows FourCord's plugins folder in the file manager, off Discord's UI
/// thread since the opener waits for its child.
pub(super) fn open_folder() {
   let Some(dir) = phoenix_runtime::state().map(phoenix_runtime::State::plugins_dir) else {
      return;
   };
   std::thread::spawn(move || crate::gpui_theme::open_dir(&dir));
}

/// How often an open Plugins tab reads the official and community lists and
/// the drafts' review states again.
const REFRESH_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// An official card's last line: the version, then the author's avatar and
/// name, which open their Discord profile. An author who isn't a Discord id,
/// or whom the site hasn't named yet, is left out.
fn official_meta(b: &Builder, version: Option<&str>, author: Option<&str>) -> Option<RawDiv> {
   let version = version.and_then(|version| b.chip(&format!("v{version}"), TAG, 0.12));
   let author = author
      .and_then(phoenix_runtime::authors::user_id)
      .and_then(phoenix_runtime::authors::get)
      .map(|author| author_line(b, &author));
   match (version, author) {
      (Some(version), Some(author)) => {
         let meta = b.push_div(b.h_row(10.0, false), version);
         Some(b.push_div(meta, author))
      },
      (version, author) => version.or(author),
   }
}

/// A Discord user's avatar and name, which open their profile.
fn author_line(b: &Builder, author: &phoenix_runtime::authors::Author) -> RawDiv {
   let mut line = b.h_row(6.0, false);
   if let Some(mut image) = super::image_any(&author.avatar_url(), 20.0, 20.0, 10.0) {
      b.push_any(&mut line, &mut image);
   }
   if let Some(name) = b.text_line_weighted(&author.name, b.theme.text, 13.0, Some(500.0)) {
      line = b.push_div(line, name);
   }
   b.clickable(line, Action::OpenLink(author.profile()))
}

/// A community card's last line: the version, then the author's avatar and
/// name, which open their Discord profile (or the plugin's page on the site
/// when the index has no id for them).
fn community_meta(b: &Builder, entry: &phoenix_runtime::community::Entry) -> Option<RawDiv> {
   let mut meta = b.h_row(10.0, false);
   if let Some(chip) = b.chip(&format!("v{}", entry.version), COMMUNITY, 0.12) {
      meta = b.push_div(meta, chip);
   }
   let mut author = b.h_row(6.0, false);
   if let Some(url) = entry.avatar_url()
      && let Some(mut image) = super::image_any(&url, 20.0, 20.0, 10.0)
   {
      b.push_any(&mut author, &mut image);
   }
   if let Some(name) = b.text_line_weighted(&entry.author, b.theme.text, 13.0, Some(500.0)) {
      author = b.push_div(author, name);
   }
   let link = entry.profile().unwrap_or_else(|| entry.page());
   meta = b.push_div(meta, b.clickable(author, Action::OpenLink(link)));
   Some(meta)
}

/// A plugin's card: its name, description and `meta` line, then the settings
/// gear once it is installed and its switch.
fn plugin_card(
   b: &Builder,
   id: &str,
   name: &str,
   description: &str,
   meta: Option<RawDiv>,
   info: Option<&PluginInfo>,
) -> RawDiv {
   let mut desc = description.to_owned();
   if let Some(err) = info
      .and_then(|plugin| plugin.state.error())
      .and_then(|err| err.lines().next())
   {
      desc.push_str(t(" · Hata: "));
      desc.push_str(err);
   }
   let broken = info.is_some_and(|plugin| {
      plugin.state.is_on() && !crate::holds::missing(&plugin.name).is_empty()
   });
   let badge = if broken {
      b.chip(t("Bu Discord sürümünde çalışmıyor"), BROKEN, 0.14)
   } else {
      meta
   };
   let text = card_text(b, name, &desc, badge, Some(Action::OpenPlugin(id.to_owned())));

   let mut controls = b.h_row(8.0, false);
   if let Some(plugin) = info {
      let (svg, fallback) = if plugin.settings.is_empty() {
         (INFO_SVG, "i")
      } else {
         (GEAR_SVG, "\u{2699}")
      };
      if let Some(icon) = b.icon_button(svg, fallback, Action::OpenPlugin(plugin.name.clone())) {
         controls = b.push_div(controls, icon);
      }
   }
   if info.is_none_or(|plugin| plugin.state.supported()) {
      controls = b.push_div(
         controls,
         b.switch_row(
            &format!("fourcord-plugin-{id}"),
            "",
            None,
            info.is_some_and(|plugin| plugin.state.is_on()),
            Action::TogglePlugin(id.to_owned()),
         ),
      );
   }
   frame(b, text, controls)
}

/// A draft's card: its id, description and review state, the edit, send and
/// delete buttons under them, and its switch.
fn draft_card(b: &Builder, id: &str, description: &str, info: Option<&PluginInfo>) -> RawDiv {
   let mut desc = description.to_owned();
   if let Some(err) = info
      .and_then(|plugin| plugin.state.error())
      .and_then(|err| err.lines().next())
   {
      desc.push_str(t(" · Hata: "));
      desc.push_str(err);
   }
   let (review, rejected) = crate::drafts::review_line(id);
   let badge = b.chip(&review, if rejected { BROKEN } else { DRAFT }, 0.12);
   let title = match info.and_then(|plugin| plugin.header.version.as_deref()) {
      Some(version) => format!("{id} v{version}"),
      None => id.to_owned(),
   };
   let mut body = card_text(b, &title, &desc, badge, Some(Action::OpenPlugin(id.to_owned())));
   let mut buttons = b.h_row(6.0, false);
   buttons = b.push_button(
      buttons,
      &format!("fourcord-draft-edit-{id}"),
      t("Kodu Düzenle"),
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::EditPluginCode(id.to_owned()),
   );
   buttons = b.push_button(
      buttons,
      &format!("fourcord-draft-submit-{id}"),
      t("Gönder"),
      BtnVariant::Primary,
      BtnSize::Small,
      Action::SubmitDraft(id.to_owned()),
   );
   buttons = b.push_button(
      buttons,
      &format!("fourcord-draft-delete-{id}"),
      t("Sil"),
      BtnVariant::Critical,
      BtnSize::Small,
      Action::DeleteDraft(id.to_owned()),
   );
   body = b.push_div(body, buttons);

   let mut controls = b.h_row(8.0, false);
   if let Some(plugin) = info.filter(|plugin| !plugin.settings.is_empty())
      && let Some(icon) = b.icon_button(GEAR_SVG, "\u{2699}", Action::OpenPlugin(plugin.name.clone()))
   {
      controls = b.push_div(controls, icon);
   }
   if info.is_some_and(|plugin| plugin.state.supported()) {
      controls = b.push_div(
         controls,
         b.switch_row(
            &format!("fourcord-plugin-{id}"),
            "",
            None,
            info.is_some_and(|plugin| plugin.state.is_on()),
            Action::TogglePlugin(id.to_owned()),
         ),
      );
   }
   frame(b, body, controls)
}

/// The draft and community buttons and the bulk switches beside the filter.
/// Plugins come only from FourCord's own list, the approved community list
/// and the user's drafts, so there is nothing to install from a URL, file or
/// catalog here.
fn toolbar_actions(b: &Builder) -> RawDiv {
   let mut actions = b.h_row(6.0, false);
   actions = b.push_button(
      actions,
      "fourcord-draft-new",
      t("+ Yeni Eklenti Oluştur"),
      BtnVariant::Primary,
      BtnSize::Small,
      Action::NewDraft,
   );
   actions = b.push_button(
      actions,
      "fourcord-community-refresh",
      t("Topluluk Listesini Yenile"),
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::RefreshCommunity,
   );
   if phoenix_runtime::developer_plugins() {
      actions = b.push_button(
         actions,
         "fourcord-plugins-folder",
         t("Klasörü Aç"),
         BtnVariant::Secondary,
         BtnSize::Small,
         Action::OpenPluginsFolder,
      );
   }
   actions = b.push_button(
      actions,
      "fourcord-bulk-enable",
      t("Tümünü Aç"),
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::SetAllPlugins(true),
   );
   actions = b.push_button(
      actions,
      "fourcord-bulk-disable",
      t("Tümünü Kapat"),
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::SetAllPlugins(false),
   );
   actions
}

/// HSLA red for a plugin whose patch this Discord build lacks.
const BROKEN: [f32; 4] = [0.0, 0.85, 0.68, 1.0];
/// HSLA green for a community plugin's author line.
const COMMUNITY: [f32; 4] = [0.40, 0.60, 0.62, 1.0];
/// HSLA blurple for an official plugin's tags.
const TAG: [f32; 4] = [0.65, 0.83, 0.74, 1.0];
/// HSLA yellow for a draft's review line.
const DRAFT: [f32; 4] = [0.11, 0.86, 0.57, 1.0];

/// A card's name over its description, with `badge` under them.
pub(super) fn card_text(
   b: &Builder,
   name: &str,
   desc: &str,
   badge: Option<RawDiv>,
   open: Option<Action>,
) -> RawDiv {
   let mut text = b.v_stack(6.0);
   // The name and description are what a press opens; the badge line under
   // them holds its own links (the author's profile), so it stays outside, or
   // pressing the author would open the page too.
   let mut head = b.v_stack(6.0);
   // The styled lines need optional symbols; a build without them still names
   // the plugin and shows its description through the required text block.
   match (
      b.text_line_weighted(name, b.theme.text, 15.0, Some(600.0)),
      b.text_line(desc, b.theme.muted, 13.0),
   ) {
      (Some(title), Some(line)) => {
         head = b.push_div(head, title);
         head = b.push_div(head, line);
      },
      _ => head = b.push_div(head, b.text_block(name, desc)),
   }
   if let Some(action) = open {
      head = b.clickable(head, action);
   }
   text = b.push_div(text, head);
   match badge {
      Some(badge) => b.push_div(text, badge),
      None => text,
   }
}

/// `title` and its count over `cards`, two to a row and as tall as the
/// tallest in their row, or `empty` when there are none.
pub(super) fn grid(b: &Builder, title: &str, cards: Vec<RawDiv>, empty: &str) -> RawDiv {
   const ALIGN_STRETCH: u8 = 6;
   let mut body = b.v_stack(10.0);
   if let Some(label) = b.text_line_weighted(
      &format!("{title} ({})", cards.len()),
      b.theme.text,
      16.0,
      Some(600.0),
   ) {
      body = b.push_div(body, label);
   }
   if cards.is_empty() {
      let mut message = b.card(8.0, 16.0, 8.0, 0.18);
      message = b.push_div(message, b.text_block(t("Burada bir şey yok"), empty));
      return b.push_div(body, message);
   }
   let mut rows = b.v_stack(12.0);
   let mut cards = cards.into_iter();
   while let Some(first) = cards.next() {
      let mut row = b.h_row(12.0, false);
      b.style_div(&mut row, |s| s.set(s.at.align_items, ALIGN_STRETCH));
      row = b.push_div(row, first);
      if let Some(second) = cards.next() {
         row = b.push_div(row, second);
      } else {
         // An empty half keeps a lone last card as wide as the others.
         let mut spacer = b.raw_div();
         b.style_div(&mut spacer, |s| {
            s.length(s.at.size[0], fraction(0.5));
            s.float(s.at.flex_shrink, 0.0);
         });
         row = b.push_div(row, spacer);
      }
      rows = b.push_div(rows, row);
   }
   b.push_div(body, rows)
}

/// A half-width card: `body` on the left, `controls` on the right.
pub(super) fn frame(b: &Builder, body: RawDiv, controls: RawDiv) -> RawDiv {
   const ALIGN_START: u8 = 2;
   const JUSTIFY_SPACE_BETWEEN: u8 = 6;
   let mut card = chain(b.sym.div_flex, b.raw_div());
   b.style_div(&mut card, |s| {
      s.lengths(&s.at.gap, gpui_px(12.0));
      s.set(s.at.align_items, ALIGN_START);
      s.set(s.at.justify_content, JUSTIFY_SPACE_BETWEEN);
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.lengths(&s.at.corner_radii, gpui_px(10.0));
      s.lengths(&s.at.padding, gpui_px(14.0));
      s.hsla(s.at.border_color, Theme::alpha(b.theme.border, 0.24));
      // A faint tint of the text color lifts the card off whatever the theme
      // paints behind it, where a solid surface gray clashed with dark themes.
      s.solid_background(Theme::alpha(b.theme.text, 0.03));
      s.length(s.at.size[0], fraction(0.5));
      // Flex items keep their content's width unless allowed below it, which
      // pushed the pair past the page and the text past the controls.
      s.length(s.at.min_size[0], gpui_px(0.0));
   });
   let mut body = body;
   b.style_div(&mut body, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
   card = b.push_div(card, body);
   let mut controls = controls;
   b.style_div(&mut controls, |s| s.float(s.at.flex_shrink, 0.0));
   b.push_div(card, controls)
}
