//! FourCord's own plugins, the only ones it loads or installs. Each is a JS
//! plugin under `official-plugins/`, published on the `dist` branch and built
//! into the loader as a fallback. A file of any other name in the plugins
//! folder is ignored.

pub struct Official {
   /// The plugin's file name in `home/plugins`, and its name to the runtime.
   pub id:          &'static str,
   /// The name the Plugins tab shows, as Vencord names the plugin.
   pub name:        &'static str,
   pub description: &'static str,
   pub tags:        &'static [&'static str],
   /// The source this loader was built with.
   pub bundled:     &'static str,
}

pub const PLUGINS: &[Official] = &[
   Official {
      id:          "call-timer",
      name:        "CallTimer",
      description: "Sesli görüşmede ne kadar süredir bağlı olduğunu gösteren bir sayaç ekler.",
      tags:        &["Ses", "Araç"],
      bundled:     include_str!("../../../official-plugins/call-timer.js"),
   },
   Official {
      id:          "message-logger",
      name:        "MessageLogger",
      description: "Silinen ve düzenlenen mesajları geçici olarak kaydeder.",
      tags:        &["Sohbet", "Araç"],
      bundled:     include_str!("../../../official-plugins/message-logger.js"),
   },
];

#[must_use]
pub fn find(id: &str) -> Option<&'static Official> {
   PLUGINS.iter().find(|plugin| plugin.id == id)
}

/// Whether FourCord loads and installs a plugin named `name`.
#[must_use]
pub fn allowed(name: &str) -> bool {
   find(name).is_some()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn official_plugins_are_unique_and_parse() {
      let mut ids = std::collections::BTreeSet::new();
      for plugin in PLUGINS {
         assert!(ids.insert(plugin.id), "{} listed twice", plugin.id);
         let header = crate::Header::from(plugin.bundled);
         assert!(header.description.is_some(), "{} has no @description", plugin.id);
         assert!(header.version.is_some(), "{} has no @version", plugin.id);
      }
      assert!(allowed("call-timer"));
      assert!(allowed("message-logger"));
      assert!(!allowed("no-telemetry"));
   }
}
