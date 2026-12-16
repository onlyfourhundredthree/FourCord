//! Where the launcher reads `version.json` from when GitHub's raw host can't
//! be reached. Behind an app-based tunnel (SplitWire, WireSock) only Discord's
//! own processes get through, so `raw.githubusercontent.com` can hang for
//! FourCord.exe while other hosts answer. jsDelivr serves the same `dist`
//! branch, but not its big files (a 20 MB limit per file, below the loader), so
//! a mirror carries the manifest only: what it says is still checked by the
//! CRC-32s inside it against the bytes downloaded from the primary host.

use std::time::Duration;

/// The `dist` branch the site serves, the primary source.
pub const PRIMARY: &str = "https://raw.githubusercontent.com/onlyfourhundredthree/FourCord/dist";
/// The same branch through jsDelivr's CDN.
const JSDELIVR: &str = "https://cdn.jsdelivr.net/gh/onlyfourhundredthree/FourCord@dist";
/// How long one host gets, so a blocked one costs seconds, not the launch.
pub const PER_HOST: Duration = Duration::from_secs(6);

/// The bases to read a manifest from, in the order to try them: `base` first,
/// then its jsDelivr copy when `base` is the official site (or one of its
/// channels). A test site or any other `FOURCORD_SITE` has no mirror.
pub fn manifest_bases(base: &str) -> Vec<String> {
   let mut bases = vec![base.to_owned()];
   if let Some(rest) = base.strip_prefix(PRIMARY)
      && (rest.is_empty() || rest.starts_with('/'))
   {
      bases.push(format!("{JSDELIVR}{rest}"));
   }
   bases
}

/// The host in `url`, for saying which sources failed.
fn host(url: &str) -> &str {
   let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
   rest.split('/').next().unwrap_or(rest)
}

/// What `fetch` returns for the first of `bases` that answers, with that
/// base's index, trying each for at most `limit` and in order. When every one
/// fails the error names each host and what it said.
pub fn first<T>(
   bases: &[String],
   limit: Duration,
   mut fetch: impl FnMut(&str, Duration) -> misstep::Result<T>,
) -> misstep::Result<(usize, T)> {
   let mut failures = Vec::new();
   for (index, base) in bases.iter().enumerate() {
      match fetch(base, limit) {
         Ok(found) => return Ok((index, found)),
         Err(err) => failures.push(format!("{}: {err}", host(base))),
      }
   }
   if failures.is_empty() {
      misstep::bail!("no source to read from");
   }
   misstep::bail!("{}", failures.join("; "))
}

#[cfg(test)]
mod tests {
   use std::time::Duration;

   use super::{
      PER_HOST,
      PRIMARY,
      first,
      host,
      manifest_bases,
   };

   fn bases(list: &[&str]) -> Vec<String> {
      list.iter().map(|base| (*base).to_owned()).collect()
   }

   #[test]
   fn mirrors_only_the_official_site() {
      let stable = manifest_bases(PRIMARY);
      assert_eq!(stable.len(), 2);
      assert_eq!(stable[0], PRIMARY);
      assert_eq!(
         stable[1],
         "https://cdn.jsdelivr.net/gh/onlyfourhundredthree/FourCord@dist"
      );
      let prerelease = manifest_bases(&format!("{PRIMARY}/prerelease"));
      assert_eq!(
         prerelease[1],
         "https://cdn.jsdelivr.net/gh/onlyfourhundredthree/FourCord@dist/prerelease"
      );
      assert_eq!(manifest_bases("http://127.0.0.1:8765"), ["http://127.0.0.1:8765"]);
      assert_eq!(manifest_bases("https://a.test"), ["https://a.test"]);
      // A lookalike host is not the official one.
      assert_eq!(manifest_bases(&format!("{PRIMARY}x")).len(), 1);
   }

   #[test]
   fn first_success_wins_and_later_hosts_stay_untouched() {
      let list = bases(&["https://a.test", "https://b.test", "https://c.test"]);
      let mut asked = Vec::new();
      let (index, body) = first(&list, PER_HOST, |base, _| {
         asked.push(base.to_owned());
         if base == "https://a.test" {
            misstep::bail!("took over 6 s in WinHttpSendRequest");
         }
         Ok(format!("from {base}"))
      })
      .unwrap();
      assert_eq!((index, body.as_str()), (1, "from https://b.test"));
      assert_eq!(asked, ["https://a.test", "https://b.test"]);
   }

   #[test]
   fn primary_is_tried_first_with_the_per_host_timeout() {
      let list = manifest_bases(PRIMARY);
      let mut limits = Vec::new();
      let (index, ()) = first(&list, PER_HOST, |base, limit| {
         limits.push((base.to_owned(), limit));
         Ok(())
      })
      .unwrap();
      assert_eq!(index, 0);
      assert_eq!(limits, [(PRIMARY.to_owned(), PER_HOST)]);
      assert!(PER_HOST <= Duration::from_secs(10));
   }

   #[test]
   fn every_host_gets_the_timeout_and_all_failures_are_reported() {
      let list = manifest_bases(PRIMARY);
      let mut limits = Vec::new();
      let err = first::<()>(&list, PER_HOST, |base, limit| {
         limits.push(limit);
         misstep::bail!("{base} took over {} s in WinHttpSendRequest", limit.as_secs())
      })
      .unwrap_err();
      assert_eq!(limits, [PER_HOST, PER_HOST]);
      let text = err.to_string();
      assert!(text.contains("raw.githubusercontent.com: "), "{text}");
      assert!(text.contains("cdn.jsdelivr.net: "), "{text}");
      assert!(text.contains("took over 6 s"), "{text}");
   }

   #[test]
   fn no_bases_is_an_error_not_a_panic() {
      assert!(first::<()>(&[], PER_HOST, |_, _| Ok(())).is_err());
   }

   #[test]
   fn names_the_host() {
      assert_eq!(host("https://cdn.jsdelivr.net/gh/a/b@dist"), "cdn.jsdelivr.net");
      assert_eq!(host("http://127.0.0.1:8765"), "127.0.0.1:8765");
   }
}
