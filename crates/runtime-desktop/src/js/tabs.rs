//! `phoenix.ui.showTabs`: a native page with a tab bar over one text per tab,
//! like Vencord's edit history modal. The tabs are the page's buttons, the
//! chosen one drawn as its main action, and pressing one swaps the page's
//! text for that tab's.

use std::sync::{
   Arc,
   atomic::{
      AtomicU64,
      Ordering,
   },
};

use rquickjs::{
   Array,
   Ctx,
   Exception,
   Function,
   Object,
};

use crate::modal::{
   self,
   ModalButton,
   ModalSection,
   PageModalSpec,
};

/// One tab: the bar's button and the text under the bar while it is chosen.
struct Tab {
   label:    String,
   text:     String,
   /// Drawn in the bar, but pressing it does nothing.
   disabled: bool,
}

/// What every press needs: the page to swap, and what to swap it for.
struct Tabs {
   page:   AtomicU64,
   title:  String,
   /// Under the tab bar, whichever tab is chosen.
   notice: Option<String>,
   tabs:   Vec<Tab>,
}

impl Tabs {
   /// The page with tab `selected` chosen.
   fn spec(self: &Arc<Self>, selected: usize) -> PageModalSpec {
      let buttons = self
         .tabs
         .iter()
         .enumerate()
         .map(|(index, tab)| {
            let tabs = Arc::clone(self);
            let disabled = tab.disabled;
            ModalButton {
               label:    tab.label.clone(),
               danger:   false,
               primary:  index == selected,
               on_press: Arc::new(move || {
                  if !disabled {
                     tabs.select(index);
                  }
               }),
            }
         })
         .collect();
      let mut sections = vec![ModalSection::Buttons {
         title: None,
         buttons,
      }];
      if let Some(text) = &self.notice {
         sections.push(ModalSection::Notice {
            title:  String::new(),
            text:   text.clone(),
            danger: false,
         });
      }
      if let Some(tab) = self.tabs.get(selected) {
         sections.push(ModalSection::Text {
            title: None,
            text:  tab.text.clone(),
         });
      }
      PageModalSpec {
         title: self.title.clone(),
         sections,
      }
   }

   /// Swaps the page on screen to tab `index`. False once the page is gone.
   fn select(self: &Arc<Self>, index: usize) -> bool {
      index < self.tabs.len() && modal::replace_page(self.page.load(Ordering::Acquire), self.spec(index))
   }
}

/// Reads `showTabs`' options: `title`, `tabs: [{ label, text, disabled? }]`,
/// `selected` (a tab's index, the last one by default) and `notice`.
fn read(options: &Object<'_>) -> rquickjs::Result<(Arc<Tabs>, usize)> {
   let tabs = options
      .get::<_, Option<Array<'_>>>("tabs")?
      .map(|list| {
         list
            .iter::<Object<'_>>()
            .filter_map(Result::ok)
            .filter_map(|tab| {
               Some(Tab {
                  label:    tab.get::<_, String>("label").ok()?,
                  text:     tab.get::<_, Option<String>>("text").ok()?.unwrap_or_default(),
                  disabled: tab.get::<_, Option<bool>>("disabled").ok()?.unwrap_or(false),
               })
            })
            .collect::<Vec<_>>()
      })
      .unwrap_or_default();
   let selected = options
      .get::<_, Option<u32>>("selected")?
      .map_or(usize::MAX, |index| index as usize)
      .min(tabs.len().saturating_sub(1));
   Ok((
      Arc::new(Tabs {
         page: AtomicU64::new(0),
         title: options
            .get::<_, Option<String>>("title")?
            .unwrap_or_else(|| "4Cord".to_owned()),
         notice: options
            .get::<_, Option<String>>("notice")?
            .filter(|text| !text.is_empty()),
         tabs,
      }),
      selected,
   ))
}

/// Opens the page. The handle it returns closes it (`close()`) or chooses a
/// tab (`select(index)`).
pub fn show_tabs<'js>(ctx: &Ctx<'js>, options: &Object<'js>) -> rquickjs::Result<Object<'js>> {
   let (tabs, selected) = read(options)?;
   if tabs.tabs.is_empty() {
      return Err(Exception::throw_type(ctx, "showTabs needs tabs"));
   }
   let id = modal::open_page(tabs.spec(selected));
   tabs.page.store(id, Ordering::Release);

   let handle = Object::new(ctx.clone())?;
   handle.set(
      "close",
      Function::new(ctx.clone(), move || modal::close_page(id))?,
   )?;
   handle.set(
      "select",
      Function::new(ctx.clone(), move |index: u32| tabs.select(index as usize))?,
   )?;
   Ok(handle)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn tabs(count: usize, notice: Option<&str>) -> Arc<Tabs> {
      Arc::new(Tabs {
         page:   AtomicU64::new(0),
         title:  "History".to_owned(),
         notice: notice.map(str::to_owned),
         tabs:   (0..count)
            .map(|index| {
               Tab {
                  label:    format!("tab {index}"),
                  text:     format!("text {index}"),
                  disabled: index == 0,
               }
            })
            .collect(),
      })
   }

   #[test]
   fn the_chosen_tab_is_the_main_button_and_its_text_shows() {
      let spec = tabs(3, None).spec(2);
      assert_eq!(spec.title, "History");
      let [ModalSection::Buttons { buttons, .. }, ModalSection::Text { text, .. }] =
         spec.sections.as_slice()
      else {
         panic!("a tab bar and one text");
      };
      assert_eq!(
         buttons.iter().map(|button| button.primary).collect::<Vec<_>>(),
         [false, false, true]
      );
      assert_eq!(buttons[1].label, "tab 1");
      assert_eq!(text, "text 2");
   }

   #[test]
   fn a_notice_sits_between_the_bar_and_the_text() {
      let spec = tabs(2, Some("not logged")).spec(1);
      assert!(matches!(spec.sections[1], ModalSection::Notice { ref text, .. } if text == "not logged"));
      assert!(matches!(spec.sections[2], ModalSection::Text { .. }));
   }

   #[test]
   fn a_tab_past_the_end_selects_nothing() {
      assert!(!tabs(2, None).select(2));
   }
}
