//! Bakes the build's version into `PHOENIX_VERSION`: the commit's UTC date and
//! short hash, `2026.11.22.2049-146126e`, so versions sort by date. Nix builds
//! have no git and pass the same in `SUNBIRD_VERSION`. With neither it is `0`,
//! older than any site build. A prerelease build (`SUNBIRD_PRERELEASE`, the
//! workflow's run number, or the commit time under Nix) appends `-pre.<run>`,
//! so it never matches a stable build or another prerelease run, and the
//! launchers and `update::Channel::of_build` can tell which channel it is.

use std::{
   fmt::Write as _,
   process::Command,
};

#[path = "../platform.rs"] mod platform;

/// Writes `official_compiled.rs`: `official::compiled`, with one arm per plugin
/// in `official-plugins/index.json`, so adding a plugin needs no Rust edit.
/// An id becomes a path, so one that is not `[a-z0-9-]{1,40}` fails the build.
fn official_compiled() {
   let dir = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"))
      .join("../../official-plugins");
   let index = dir.join("index.json");
   println!("cargo:rerun-if-changed={}", index.display());
   println!("cargo:rerun-if-changed={}", dir.display());
   let text = std::fs::read_to_string(&index)
      .unwrap_or_else(|error| panic!("cannot read {}: {error}", index.display()));
   let entries: Vec<serde_json::Value> = serde_json::from_str(&text)
      .unwrap_or_else(|error| panic!("{} is not a JSON array: {error}", index.display()));
   let mut arms = String::new();
   for entry in &entries {
      let id = entry
         .get("id")
         .and_then(serde_json::Value::as_str)
         .unwrap_or_else(|| panic!("an entry of {} has no string `id`", index.display()));
      assert!(
         (1..=40).contains(&id.len())
            && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
         "official plugin id {id:?} must match ^[a-z0-9-]{{1,40}}$"
      );
      let source = dir.join(format!("{id}.js"));
      assert!(source.is_file(), "official plugin {id:?} has no {}", source.display());
      let source = source.canonicalize().unwrap_or(source);
      writeln!(arms, "      {id:?} => Some(include_str!({:?})),", source.to_string_lossy())
         .expect("writing to a String cannot fail");
   }
   let code = format!("match id {{\n{arms}      _ => None,\n   }}\n");
   let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("cargo sets it"))
      .join("official_compiled.rs");
   std::fs::write(&out, code).unwrap_or_else(|error| panic!("cannot write {}: {error}", out.display()));
}

fn main() {
   platform::aliases();
   official_compiled();
   // Moves on every commit, checkout and reset.
   println!("cargo:rerun-if-changed=../../.git/logs/HEAD");
   println!("cargo:rerun-if-env-changed=SUNBIRD_VERSION");
   println!("cargo:rerun-if-env-changed=SUNBIRD_PRERELEASE");
   let git = || {
      Command::new("git")
         .args([
            "log",
            "-1",
            "--no-show-signature",
            "--format=%cd-%h",
            "--date=format-local:%Y.%m.%d.%H%M",
         ])
         .env("TZ", "UTC0")
         .output()
         .ok()
         .filter(|output| output.status.success())
         .and_then(|output| String::from_utf8(output.stdout).ok())
         .map(|version| version.trim().to_owned())
         .filter(|version| !version.is_empty())
   };
   let version = std::env::var("SUNBIRD_VERSION")
      .ok()
      .filter(|version| !version.is_empty())
      .or_else(git)
      .unwrap_or_else(|| "0".to_owned());
   let version = match std::env::var("SUNBIRD_PRERELEASE") {
      Ok(run) if !run.is_empty() => {
         // The site reads the version back with `[\w.-]+` and the stepping
         // stone loaders keep a 47-byte slot for it.
         assert!(
            run.len() <= 10 && run.bytes().all(|byte| byte.is_ascii_digit()),
            "SUNBIRD_PRERELEASE must be a run number, not {run:?}"
         );
         format!("{version}-pre.{run}")
      },
      _ => version,
   };
   println!("cargo:rustc-env=PHOENIX_VERSION={version}");
}
