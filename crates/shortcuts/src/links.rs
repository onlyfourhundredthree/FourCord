//! Discord's Start Menu, Desktop and taskbar shortcuts, through the shell's
//! `IShellLinkW`.
//! A hidden PowerShell child is one of the dropper patterns Defender flags.
//!
//! Discord's own shortcuts are pointed at the launcher too. Pinning Discord's
//! window copies its Start Menu shortcut, so once Discord crashed or quit,
//! that pin and the Start Menu entry would start it without FourCord, at the
//! access gate.

use std::{
   ffi::{
      OsStr,
      OsString,
      c_void,
   },
   fs,
   io,
   marker::PhantomData,
   os::windows::ffi::{
      OsStrExt as _,
      OsStringExt as _,
   },
   path::{
      Path,
      PathBuf,
   },
   ptr,
   slice,
};

use crate::{
   install,
   same_path,
   start,
};

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

impl Guid {
   #[expect(
      clippy::cast_possible_truncation,
      reason = "splits the u128 into its fields"
   )]
   const fn new(value: u128) -> Self {
      Self(
         (value >> 96) as u32,
         (value >> 80) as u16,
         (value >> 64) as u16,
         (value as u64).to_be_bytes(),
      )
   }
}

const FOLDER_PROGRAMS: Guid = Guid::new(0xA77F_5D77_2E2B_44C3_A6A2_ABA6_0105_4A51);
const FOLDER_DESKTOP: Guid = Guid::new(0xB4BF_CC3A_DB2C_424C_B029_7FE9_9A87_C641);
const FOLDER_USER_PINNED: Guid = Guid::new(0x9E39_95AB_1F9C_4F13_B827_48B2_4B6C_7174);
const SHELL_LINK: Guid = Guid::new(0x0002_1401_0000_0000_C000_0000_0000_0046);
const ISHELL_LINK_W: Guid = Guid::new(0x0002_14F9_0000_0000_C000_0000_0000_0046);
const IPERSIST_FILE: Guid = Guid::new(0x0000_010B_0000_0000_C000_0000_0000_0046);

const APARTMENT_THREADED: u32 = 2;
const INPROC_SERVER: u32 = 1;
/// `MAX_PATH`, which `GetPath` and `GetIconLocation` truncate to.
const MAX_PATH: u16 = 260;

type SetText = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;

/// `IShellLinkW`'s vtable, with the slots it does not call left as padding.
#[repr(C)]
struct ShellLink {
   query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
   _add_ref:        usize,
   release:         unsafe extern "system" fn(*mut c_void) -> u32,
   get_path:
      unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> i32,
   _ids:            [usize; 3],
   _description:    usize,
   _working_dir:    [usize; 2],
   get_arguments:   unsafe extern "system" fn(*mut c_void, *mut u16, i32) -> i32,
   set_arguments:   SetText,
   _hotkey_show:    [usize; 4],
   get_icon:        unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut i32) -> i32,
   set_icon:        unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
   _relative:       [usize; 2],
   set_path:        SetText,
}

/// `IPersistFile`'s vtable up to `Save`.
#[repr(C)]
struct PersistFile {
   _unknown: [usize; 5],
   load:     unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32,
   save:     unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
}

#[link(name = "ole32")]
unsafe extern "system" {
   fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
   fn CoUninitialize();
   fn CoCreateInstance(
      class: *const Guid,
      outer: *mut c_void,
      context: u32,
      interface: *const Guid,
      out: *mut *mut c_void,
   ) -> i32;
   fn CoTaskMemFree(ptr: *mut c_void);
}

#[link(name = "shell32")]
unsafe extern "system" {
   fn SHGetKnownFolderPath(
      folder: *const Guid,
      flags: u32,
      token: *mut c_void,
      path: *mut *mut u16,
   ) -> i32;
}

/// A COM object, released on drop. Every interface's vtable starts with
/// `IUnknown`, so `release` is always the third slot.
struct Com(*mut c_void);

impl Com {
   fn vtable<T>(&self) -> &T {
      // SAFETY: a COM object starts with a pointer to its vtable.
      unsafe { &**self.0.cast::<*const T>() }
   }
}

impl Drop for Com {
   fn drop(&mut self) {
      // SAFETY: the object is live and this guard holds its reference.
      unsafe { (self.vtable::<ShellLink>().release)(self.0) };
   }
}

fn check(result: i32, call: &str) -> io::Result<()> {
   if result < 0 {
      return Err(io::Error::other(format!("{call} failed ({result:#x})")));
   }
   Ok(())
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
   text.as_ref().encode_wide().chain([0]).collect()
}

/// A known folder's path, which follows a OneDrive-redirected desktop.
fn known_folder(id: &Guid) -> io::Result<PathBuf> {
   let mut raw = ptr::null_mut::<u16>();
   // SAFETY: `raw` receives a CoTaskMem string, freed below.
   check(
      unsafe { SHGetKnownFolderPath(id, 0, ptr::null_mut(), &raw mut raw) },
      "SHGetKnownFolderPath",
   )?;
   // SAFETY: the call succeeded, so `raw` is a NUL-terminated string.
   let path = unsafe {
      let mut len = 0;
      while *raw.add(len) != 0 {
         len += 1;
      }
      OsString::from_wide(slice::from_raw_parts(raw, len))
   };
   // SAFETY: allocated by `SHGetKnownFolderPath`.
   unsafe { CoTaskMemFree(raw.cast()) };
   Ok(path.into())
}

/// A new `IShellLinkW` and its `IPersistFile`.
fn new_link() -> io::Result<(Com, Com)> {
   let mut raw = ptr::null_mut();
   // SAFETY: COM is initialized on this thread.
   check(
      unsafe {
         CoCreateInstance(
            &SHELL_LINK,
            ptr::null_mut(),
            INPROC_SERVER,
            &ISHELL_LINK_W,
            &raw mut raw,
         )
      },
      "CoCreateInstance",
   )?;
   let link = Com(raw);
   let mut raw = ptr::null_mut();
   // SAFETY: a live `IShellLinkW`.
   check(
      unsafe {
         (link.vtable::<ShellLink>().query_interface)(link.0, &IPERSIST_FILE, &raw mut raw)
      },
      "QueryInterface",
   )?;
   Ok((link, Com(raw)))
}

/// FourCord adds no shortcuts of its own: Discord's own start it through the
/// launcher ([`route`]), like Vencord. This removes the `FourCord.lnk` ones
/// older versions added, and on `remove` gives Discord's back to Discord.
///
/// `installs` are every Discord install on the computer: a routed shortcut
/// goes back to the install it was routed from, which is not always `app`
/// (the launcher is shared, so Stable's and Canary's shortcuts can both point
/// at it).
pub fn sync(app: &Path, launcher: &Path, remove: bool, installs: &[PathBuf]) -> io::Result<()> {
   let programs = known_folder(&FOLDER_PROGRAMS)?;
   let desktop = known_folder(&FOLDER_DESKTOP)?;
   for lnk in [programs.join("FourCord.lnk"), desktop.join("FourCord.lnk")] {
      let _ = fs::remove_file(lnk);
   }
   if remove {
      let _com = init_com()?;
      // Back to Discord, since the launcher they start is about to go.
      restore_links(&discord_links()?, app, launcher, installs, None);
   }
   Ok(())
}

/// Gives every routed shortcut that does not belong to `keep` back to its own
/// Discord, for when the launcher's saved install moves to `keep`: a shortcut
/// of another channel would otherwise start `keep` instead.
pub fn release_others(keep: &Path, launcher: &Path, installs: &[PathBuf]) -> io::Result<()> {
   let _com = init_com()?;
   restore_links(&discord_links()?, keep, launcher, installs, Some(keep));
   Ok(())
}

/// A routed shortcut and what it started before: its path, target and
/// arguments.
type Original = (PathBuf, PathBuf, String);

/// Where the original targets of routed shortcuts are kept, beside the
/// launcher, so uninstalling gives each shortcut back to its own channel.
fn backup_file(launcher: &Path) -> PathBuf {
   launcher.with_file_name("routed-shortcuts.txt")
}

fn read_backup(launcher: &Path) -> Vec<Original> {
   let text = fs::read_to_string(backup_file(launcher)).unwrap_or_default();
   text
      .lines()
      .filter_map(|line| {
         let mut parts = line.splitn(3, '|');
         Some((
            PathBuf::from(parts.next()?),
            PathBuf::from(parts.next()?),
            parts.next()?.to_owned(),
         ))
      })
      .collect()
}

fn save_backup(launcher: &Path, all: &[Original]) {
   let text: String = all
      .iter()
      .map(|(lnk, target, args)| format!("{}|{}|{args}\n", lnk.display(), target.display()))
      .collect();
   let _ = fs::write(backup_file(launcher), text);
}

/// What [`route`] did to the shortcuts that started Discord.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Routed {
   /// Now start the launcher.
   pub routed: usize,
   /// Still start Discord: saving the shortcut failed.
   pub failed: usize,
}

fn route_links(links: &[PathBuf], app: &Path, launcher: &Path) -> Routed {
   let mut added = Vec::new();
   let mut done = Routed::default();
   // Every shortcut in these folders is read, so one that fails to load
   // leaves the rest to be routed.
   // A channel's shortcuts start its stub with `--processStart`, which only
   // the updater reads, so those arguments go.
   for lnk in links {
      let before = added.len();
      let saved = retarget(lnk, |path, args, _| {
         start::starts(app, path, args).map(|start| {
            added.push((lnk.clone(), path.to_owned(), args.to_owned()));
            (launcher.to_owned(), start::launcher_args(start, args))
         })
      });
      if added.len() > before {
         if saved.is_ok() {
            done.routed += 1;
         } else {
            done.failed += 1;
         }
      }
   }
   if !added.is_empty() {
      let mut all = read_backup(launcher);
      for entry in added {
         all.retain(|(lnk, ..)| !same_path(lnk, &entry.0));
         all.push(entry);
      }
      save_backup(launcher, &all);
   }
   done
}

/// What the routed shortcut `lnk` (with icon `icon`) started before, and the
/// install it belongs to: its saved original while that target still exists
/// (an update removes old build folders), else where its owner starts now;
/// without one, the install its icon or its name points at, else `app`.
fn original(
   lnk: &Path,
   icon: &Path,
   backup: &[Original],
   installs: &[PathBuf],
   app: &Path,
) -> (PathBuf, String, PathBuf) {
   let from = |install: &Path| {
      let (target, args) = start::discord_target(install);
      (target, args, install.to_owned())
   };
   if let Some((_, target, args)) = backup.iter().find(|(saved, ..)| same_path(saved, lnk)) {
      let owner = start::owner_of_path(installs, target).unwrap_or(app);
      if !target.is_file() {
         return from(owner);
      }
      return (target.clone(), args.clone(), owner.to_owned());
   }
   if let Some(owner) = start::owner_of_path(installs, icon) {
      return from(owner);
   }
   let name = lnk.file_stem().and_then(OsStr::to_str).unwrap_or("");
   if let Some(owner) = start::owner_by_name(installs, name) {
      return from(owner);
   }
   from(app)
}

fn restore_links(
   links: &[PathBuf],
   app: &Path,
   launcher: &Path,
   installs: &[PathBuf],
   keep: Option<&Path>,
) {
   let backup = read_backup(launcher);
   let mut released = Vec::new();
   for lnk in links {
      let _ = retarget(lnk, |path, _, icon| {
         if !same_path(path, launcher) {
            return None;
         }
         let (target, args, owner) = original(lnk, icon, &backup, installs, app);
         if keep.is_some_and(|keep| install::saved_path(keep) == install::saved_path(&owner)) {
            return None;
         }
         released.push(lnk.clone());
         Some((target, args))
      });
   }
   if keep.is_some() && !released.is_empty() {
      let mut all = backup;
      all.retain(|(lnk, ..)| !released.iter().any(|done| same_path(done, lnk)));
      save_backup(launcher, &all);
   }
}

/// Points the shortcuts that start the Discord in `app` at `launcher`.
///
/// What they started goes to `routed-shortcuts.txt` beside it. Runs on every
/// launcher start and every 4Cord start in Discord, since Discord's setup,
/// its updater and a new pin write them again. Other installs' shortcuts stay
/// as they are.
pub fn route(app: &Path, launcher: &Path) -> io::Result<Routed> {
   let _com = init_com()?;
   let routed = route_links(&discord_links()?, app, launcher);
   // A Discord update that renames its executable deletes the old one, which
   // these shortcuts took their icon from.
   if let Some(client) = install::client(app) {
      for lnk in links()? {
         let _ = repair_icon(&lnk, launcher, &client);
      }
   }
   Ok(routed)
}

/// COM, initialized on this thread until dropped. Never sent elsewhere, since
/// it must be uninitialized on the thread that initialized it.
struct ComThread(PhantomData<*const ()>);

impl Drop for ComThread {
   fn drop(&mut self) {
      // SAFETY: balances the successful `CoInitializeEx` that made this
      // guard, on the same thread; every COM object of this module is
      // released before it, since they live in the guard's scope.
      unsafe { CoUninitialize() };
   }
}

fn init_com() -> io::Result<ComThread> {
   // SAFETY: called on a thread that uses COM only through this module (the
   // launcher's only thread, or the runtime's own routing thread) and
   // balanced by the guard's drop; a second call only counts up.
   check(
      unsafe { CoInitializeEx(ptr::null_mut(), APARTMENT_THREADED) },
      "CoInitializeEx",
   )?;
   Ok(ComThread(PhantomData))
}

/// Every shortcut in the Start Menu and its folders (Discord's setup puts its
/// own in `Discord Inc`), on the Desktop and pinned to the taskbar.
fn links() -> io::Result<Vec<PathBuf>> {
   let mut found = Vec::new();
   // Desktop and Start Menu folders people sort their shortcuts into
   // (`Desktop\Masaüst\Discord.lnk`) hold Discord's too.
   collect_links(&known_folder(&FOLDER_PROGRAMS)?, 3, &mut found);
   collect_links(&known_folder(&FOLDER_DESKTOP)?, 3, &mut found);
   collect_links(&known_folder(&FOLDER_USER_PINNED)?.join("TaskBar"), 0, &mut found);
   Ok(found)
}

/// The `.lnk` files in `folder` and, down to `depth` levels, its folders.
fn collect_links(folder: &Path, depth: u32, found: &mut Vec<PathBuf>) {
   let Ok(entries) = fs::read_dir(folder) else {
      return;
   };
   for entry in entries.flatten() {
      let path = entry.path();
      if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
         if depth > 0 {
            collect_links(&path, depth - 1, found);
         }
      } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk")) {
         found.push(path);
      }
   }
}

/// Shortcuts that may start Discord. FourCord's own are left out.
fn discord_links() -> io::Result<Vec<PathBuf>> {
   Ok(links()?
      .into_iter()
      .filter(|path| {
         !path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with("FourCord"))
      })
      .collect())
}

/// A saved shortcut, loaded with its target and icon file.
struct Shortcut {
   link:   Com,
   file:   Com,
   target: PathBuf,
   args:   String,
   icon:   PathBuf,
}

impl Shortcut {
   fn load(path: &Path) -> io::Result<Self> {
      let (link, file) = new_link()?;
      let shell = link.vtable::<ShellLink>();
      let path = wide(path);
      // SAFETY: a live `IPersistFile` and a NUL-terminated path; 0 is
      // STGM_READ.
      check(
         unsafe { (file.vtable::<PersistFile>().load)(file.0, path.as_ptr(), 0) },
         "Load",
      )?;
      let mut target = [0u16; MAX_PATH as usize];
      // SAFETY: a live `IShellLinkW` and a buffer of the length passed.
      check(
         unsafe {
            (shell.get_path)(
               link.0,
               target.as_mut_ptr(),
               i32::from(MAX_PATH),
               ptr::null_mut(),
               0,
            )
         },
         "GetPath",
      )?;
      let mut icon = [0u16; MAX_PATH as usize];
      let mut index = 0;
      // SAFETY: a live `IShellLinkW`, a buffer of the length passed and an
      // index slot.
      check(
         unsafe {
            (shell.get_icon)(
               link.0,
               icon.as_mut_ptr(),
               i32::from(MAX_PATH),
               &raw mut index,
            )
         },
         "GetIconLocation",
      )?;
      // INFOTIPSIZE, the longest arguments a shortcut keeps.
      let mut args = [0u16; 1024];
      // SAFETY: a live `IShellLinkW` and a buffer of the length passed.
      check(
         unsafe { (shell.get_arguments)(link.0, args.as_mut_ptr(), 1024) },
         "GetArguments",
      )?;
      Ok(Self {
         target: OsString::from_wide(until_nul(&target)).into(),
         args: String::from_utf16_lossy(until_nul(&args)),
         icon: OsString::from_wide(until_nul(&icon)).into(),
         link,
         file,
      })
   }

   fn set_target(&self, target: &Path) -> io::Result<()> {
      let target = wide(target);
      // SAFETY: a live `IShellLinkW` and a NUL-terminated string.
      check(
         unsafe { (self.link.vtable::<ShellLink>().set_path)(self.link.0, target.as_ptr()) },
         "SetPath",
      )
   }

   fn set_arguments(&self, args: &str) -> io::Result<()> {
      let args = wide(args);
      // SAFETY: a live `IShellLinkW` and a NUL-terminated string.
      check(
         unsafe { (self.link.vtable::<ShellLink>().set_arguments)(self.link.0, args.as_ptr()) },
         "SetArguments",
      )
   }

   fn set_icon(&self, icon: &Path) -> io::Result<()> {
      let icon = wide(icon);
      // SAFETY: a live `IShellLinkW` and a NUL-terminated string.
      check(
         unsafe { (self.link.vtable::<ShellLink>().set_icon)(self.link.0, icon.as_ptr(), 0) },
         "SetIconLocation",
      )
   }

   fn save(&self) -> io::Result<()> {
      // SAFETY: a live `IPersistFile`; null saves to the file it loaded.
      check(
         unsafe { (self.file.vtable::<PersistFile>().save)(self.file.0, ptr::null(), 1) },
         "Save",
      )
   }
}

/// Points `shortcut` at the target and arguments `to` gives for its own,
/// keeping the icon it showed.
fn retarget(
   shortcut: &Path,
   mut to: impl FnMut(&Path, &str, &Path) -> Option<(PathBuf, String)>,
) -> io::Result<()> {
   let shortcut = Shortcut::load(shortcut)?;
   let Some((target, args)) = to(&shortcut.target, &shortcut.args, &shortcut.icon) else {
      return Ok(());
   };
   if same_path(&target, &shortcut.target) && args == shortcut.args {
      return Ok(());
   }
   shortcut.set_target(&target)?;
   shortcut.set_arguments(&args)?;
   // Without an icon of its own a shortcut shows its target's.
   if shortcut.icon.as_os_str().is_empty() {
      shortcut.set_icon(&shortcut.target)?;
   }
   shortcut.save()
}

/// Points the icon of `shortcut` at `icon` when it starts `launcher` and its
/// icon file is gone.
fn repair_icon(shortcut: &Path, launcher: &Path, icon: &Path) -> io::Result<()> {
   let shortcut = Shortcut::load(shortcut)?;
   if !same_path(&shortcut.target, launcher)
      || shortcut.icon.as_os_str().is_empty()
      || shortcut.icon.exists()
   {
      return Ok(());
   }
   shortcut.set_icon(icon)?;
   shortcut.save()
}

fn until_nul(units: &[u16]) -> &[u16] {
   &units[..units.iter().position(|&unit| unit == 0).unwrap_or(units.len())]
}

#[cfg(test)]
mod tests {
   use super::*;

   struct Fake {
      root:     PathBuf,
      local:    PathBuf,
      launcher: PathBuf,
      links:    PathBuf,
      /// COM for the test's thread, which reads and writes the shortcuts.
      _com:     ComThread,
   }

   impl Drop for Fake {
      fn drop(&mut self) {
         let _ = fs::remove_dir_all(&self.root);
      }
   }

   /// Needs COM on this thread ([`Fake`] holds it).
   fn make(lnk: &Path, target: &Path, args: &str, icon: &Path) {
      let (link, file) = new_link().unwrap();
      let shell = link.vtable::<ShellLink>();
      // SAFETY: live COM objects and NUL-terminated strings.
      unsafe {
         check((shell.set_path)(link.0, wide(target).as_ptr()), "SetPath").unwrap();
         check((shell.set_arguments)(link.0, wide(args).as_ptr()), "SetArguments").unwrap();
         check((shell.set_icon)(link.0, wide(icon).as_ptr(), 0), "SetIcon").unwrap();
         check(
            (file.vtable::<PersistFile>().save)(file.0, wide(lnk).as_ptr(), 1),
            "Save",
         )
         .unwrap();
      }
   }

   fn read(lnk: &Path) -> (PathBuf, String) {
      let shortcut = Shortcut::load(lnk).unwrap();
      (shortcut.target, shortcut.args)
   }

   /// The temp folder by its long name. A CI runner's `TEMP` is the 8.3 form
   /// (`C:\Users\RUNNER~1\…`), but a saved shortcut reads its target back by
   /// the long one, so the two would never compare equal.
   fn long_temp() -> PathBuf {
      let long = fs::canonicalize(std::env::temp_dir()).unwrap();
      let text = long.to_string_lossy();
      PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
   }

   /// Stable, Canary and PTB channel installs and one shortcut each, all in a
   /// temp folder.
   fn fake(name: &str) -> Fake {
      let com = init_com().unwrap();
      let root = long_temp().join(format!("fourcord-lnk-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&root);
      let local = root.join("Local");
      let links = root.join("Links");
      fs::create_dir_all(&links).unwrap();
      fs::create_dir_all(root.join("Local").join("FourCord")).unwrap();
      for (dir, exe, shortcut) in [
         ("Discord", "Discord.exe", "Discord"),
         ("DiscordCanary", "DiscordCanary.exe", "Discord Canary"),
         ("DiscordPTB", "DiscordPTB.exe", "Discord PTB"),
      ] {
         let channel = local.join(dir);
         let build = channel.join("phoenix-2.0.100");
         fs::create_dir_all(&build).unwrap();
         fs::write(channel.join("Update.exe"), b"MZ").unwrap();
         fs::write(channel.join(exe), b"MZ").unwrap();
         fs::write(build.join(exe), b"MZ").unwrap();
         fs::write(build.join("discord_media.exe"), b"").unwrap();
         make(
            &links.join(format!("{shortcut}.lnk")),
            &channel.join("Update.exe"),
            &format!("--processStart {exe}"),
            &channel.join(exe),
         );
      }
      Fake {
         launcher: local.join("FourCord").join("FourCord.exe"),
         root,
         local,
         links,
         _com: com,
      }
   }

   fn lnks(fake: &Fake) -> Vec<PathBuf> {
      ["Discord", "Discord Canary", "Discord PTB"]
         .map(|name| fake.links.join(format!("{name}.lnk")))
         .to_vec()
   }

   fn app(fake: &Fake, dir: &str) -> PathBuf {
      fake.local.join(dir).join("phoenix-2.0.100")
   }

   fn assert_starts(lnk: &Path, dir: &Path, exe: &str) {
      let (target, args) = read(lnk);
      assert!(target.parent().is_some_and(|parent| same_path(parent, dir)), "{lnk:?} -> {target:?}");
      assert_eq!(args, format!("--processStart {exe}"));
   }

   #[test]
   fn uninstall_gives_each_shortcut_back_to_its_own_channel() {
      let fake = fake("uninstall");
      let installs = install::installs(&fake.local);
      assert_eq!(installs.len(), 3);
      let [stable, canary, ptb] = lnks(&fake).try_into().unwrap();
      let (stable_app, canary_app) = (app(&fake, "Discord"), app(&fake, "DiscordCanary"));
      let before = (fs::read(&canary).unwrap(), fs::read(&ptb).unwrap());

      // FourCord was installed into Stable (and once into Canary, which is
      // the install the launcher saved last).
      route_links(&lnks(&fake)[..1], &stable_app, &fake.launcher);
      route_links(&lnks(&fake)[1..2], &canary_app, &fake.launcher);
      assert!(same_path(&read(&stable).0, &fake.launcher));
      assert!(same_path(&read(&canary).0, &fake.launcher));

      // Uninstalling with Canary as the picked install must not move Stable.
      restore_links(&lnks(&fake), &canary_app, &fake.launcher, &installs, None);
      assert_starts(&stable, &fake.local.join("Discord"), "Discord.exe");
      assert_starts(&canary, &fake.local.join("DiscordCanary"), "DiscordCanary.exe");
      assert_eq!(fs::read(&ptb).unwrap(), before.1);
      // Canary's file was routed and restored to the same target and args.
      assert_eq!(read(&canary).1, "--processStart DiscordCanary.exe");
   }

   #[test]
   fn stable_only_install_leaves_canary_and_ptb_untouched() {
      let fake = fake("stable-only");
      let installs = install::installs(&fake.local);
      let [stable, canary, ptb] = lnks(&fake).try_into().unwrap();
      let stable_app = app(&fake, "Discord");
      let before = (fs::read(&canary).unwrap(), fs::read(&ptb).unwrap());

      // Only Stable's shortcut starts Stable, and a second pass finds it done.
      let once = Routed { routed: 1, failed: 0 };
      assert_eq!(route_links(&lnks(&fake), &stable_app, &fake.launcher), once);
      assert_eq!(route_links(&lnks(&fake), &stable_app, &fake.launcher), Routed::default());
      assert!(same_path(&read(&stable).0, &fake.launcher));
      assert_eq!(fs::read(&canary).unwrap(), before.0);
      assert_eq!(fs::read(&ptb).unwrap(), before.1);

      // Even when the uninstall's own install guess is wrong (the saved one
      // is Canary), Stable goes back to Stable.
      restore_links(&lnks(&fake), &app(&fake, "DiscordCanary"), &fake.launcher, &installs, None);
      assert_starts(&stable, &fake.local.join("Discord"), "Discord.exe");
      assert_eq!(fs::read(&canary).unwrap(), before.0);
      assert_eq!(fs::read(&ptb).unwrap(), before.1);
   }

   #[test]
   fn finds_the_owner_without_a_backup() {
      let fake = fake("no-backup");
      let installs = install::installs(&fake.local);
      let [stable, canary, _] = lnks(&fake).try_into().unwrap();
      route_links(&lnks(&fake), &app(&fake, "Discord"), &fake.launcher);
      route_links(&lnks(&fake), &app(&fake, "DiscordCanary"), &fake.launcher);
      fs::remove_file(backup_file(&fake.launcher)).unwrap();
      restore_links(&lnks(&fake), &app(&fake, "DiscordPTB"), &fake.launcher, &installs, None);
      assert_starts(&stable, &fake.local.join("Discord"), "Discord.exe");
      assert_starts(&canary, &fake.local.join("DiscordCanary"), "DiscordCanary.exe");
   }

   #[test]
   fn switching_the_saved_install_releases_the_others() {
      let fake = fake("switch");
      let installs = install::installs(&fake.local);
      let [stable, canary, _] = lnks(&fake).try_into().unwrap();
      route_links(&lnks(&fake), &app(&fake, "Discord"), &fake.launcher);
      // Canary becomes the saved install: Stable's shortcut stops starting it.
      release_links_for_test(&fake, &installs, &app(&fake, "DiscordCanary"));
      route_links(&lnks(&fake), &app(&fake, "DiscordCanary"), &fake.launcher);
      assert_starts(&stable, &fake.local.join("Discord"), "Discord.exe");
      assert!(same_path(&read(&canary).0, &fake.launcher));
   }

   #[test]
   fn finds_shortcuts_in_nested_folders() {
      let fake = fake("nested");
      let deep = fake.links.join("Masaüst").join("Games");
      fs::create_dir_all(&deep).unwrap();
      fs::write(fake.links.join("Masaüst").join("a.lnk"), b"").unwrap();
      fs::write(deep.join("b.LNK"), b"").unwrap();
      fs::write(deep.join("c.txt"), b"").unwrap();
      let mut found = Vec::new();
      collect_links(&fake.links, 3, &mut found);
      assert_eq!(found.len(), 3 + 2);
      let mut shallow = Vec::new();
      collect_links(&fake.links, 0, &mut shallow);
      assert_eq!(shallow.len(), 3);
   }

   #[test]
   fn a_backed_up_target_that_is_gone_falls_back_to_its_owner() {
      let root = std::env::temp_dir().join(format!("fourcord-lnk-gone-{}", std::process::id()));
      let _ = fs::remove_dir_all(&root);
      let channel = root.join("DiscordPTB");
      let build = channel.join("phoenix-2.0.101");
      fs::create_dir_all(&build).unwrap();
      fs::write(channel.join("Update.exe"), b"MZ").unwrap();
      fs::write(channel.join("DiscordPTB.exe"), b"MZ").unwrap();
      fs::write(build.join("DiscordPTB.exe"), b"MZ").unwrap();
      let installs = vec![build.clone()];
      let lnk = root.join("Discord PTB.lnk");
      let elsewhere = root.join("elsewhere");
      // Routed from a build an update has since removed.
      let gone = channel.join("phoenix-2.0.100").join("DiscordPTB.exe");
      let backup = vec![(lnk.clone(), gone, "--x".to_owned())];
      assert_eq!(
         original(&lnk, Path::new(""), &backup, &installs, &elsewhere),
         (
            channel.join("DiscordPTB.exe"),
            "--processStart DiscordPTB.exe".to_owned(),
            build.clone()
         )
      );
      // A target still there is given back as it was.
      let kept = vec![(lnk.clone(), build.join("DiscordPTB.exe"), "--x".to_owned())];
      assert_eq!(
         original(&lnk, Path::new(""), &kept, &installs, &elsewhere),
         (build.join("DiscordPTB.exe"), "--x".to_owned(), build.clone())
      );
      fs::remove_dir_all(root).unwrap();
   }

   fn release_links_for_test(fake: &Fake, installs: &[PathBuf], keep: &Path) {
      restore_links(&lnks(fake), keep, &fake.launcher, installs, Some(keep));
   }
}
