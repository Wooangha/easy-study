//! Putting a verified download in place, as tauri-plugin-updater 2.12 did on each OS (DESIGN §24), so the switch
//! release and the ones after it install the same way:
//! - macOS: the <name>.app.tar.gz (one top folder `<name>.app/`) is unpacked next to the app (`tauri_updated_app*`), the
//!   running bundle is moved aside (`tauri_current_app*/current_app`) and the new one moved in; the old one is deleted.
//!   Unlike the plugin, the old one comes back when the new one cannot go in. Without the right to move the bundle
//!   (an app another user put in Applications) the same moves run as one shell script with an administrator's
//!   password (osascript, the system's dialog).
//! - Windows: the NSIS installer is started with the plugin's arguments (passive: `/P /UPDATE /R /ARGS …`) through
//!   ShellExecuteW, which may ask for elevation; the caller then exits at once (the plugin called exit(0)) and the
//!   installer starts the new version.
//! - Linux: the AppImage file ($APPIMAGE) is moved aside (`tauri_current_app*/current_app.AppImage`) and the download
//!   put in its place with the old file's mode.
//!
//! Before any of it the caller stops the local server (files are replaced under it). macOS and Linux then relaunch
//! (relaunch).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::fetch::Downloaded;
use crate::{Error, Problem, io_error};

/// What the plugin's Windows installer is told to show (tauri.conf.json `plugins.updater.windows.installMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InstallMode {
    /// The installer's own pages and a final dialog.
    BasicUi,
    /// Nothing at all.
    Quiet,
    /// Only a progress bar: what the app uses.
    #[default]
    Passive,
}

impl InstallMode {
    fn nsis_args(self) -> &'static [&'static str] {
        match self {
            InstallMode::Passive => &["/P"],
            InstallMode::Quiet => &["/S"],
            InstallMode::BasicUi => &[],
        }
    }

    fn nsis_restart_args(self) -> &'static [&'static str] {
        match self {
            InstallMode::BasicUi => &[],
            _ => &["/R"],
        }
    }
}

/// The NSIS installer's parameters, the plugin's: the mode, `/UPDATE`, then (`restart`: start the app when done)
/// `/R /ARGS` and this run's own arguments (std::env::args_os without the program), escaped for NSIS.
pub fn nsis_parameters(mode: InstallMode, restart: bool, args: &[String]) -> String {
    let mut parts: Vec<String> = mode.nsis_args().iter().map(|a| a.to_string()).collect();
    parts.push("/UPDATE".into());
    if restart {
        parts.extend(mode.nsis_restart_args().iter().map(|a| a.to_string()));
        parts.push("/ARGS".into());
        parts.extend(args.iter().map(|a| escape_nsis_arg(a)));
    }
    parts.join(" ")
}

/// One argument for the installer's `/ARGS` (the plugin's escape_nsis_current_exe_arg: Windows' quoting, and a `/`
/// quoted too so NSIS does not read it as one of its own switches).
pub fn escape_nsis_arg(arg: &str) -> String {
    let quote = arg.is_empty() || arg.contains([' ', '\t', '/']);
    let mut out = String::new();
    if quote {
        out.push('"');
    }
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
        } else {
            if c == '"' {
                // n backslashes before a quote become 2n + 1.
                out.extend(std::iter::repeat_n('\\', backslashes + 1));
            }
            backslashes = 0;
        }
        out.push(c);
    }
    if quote {
        // n backslashes before the closing quote become 2n.
        out.extend(std::iter::repeat_n('\\', backslashes));
        out.push('"');
    }
    out
}

/// The first bytes of a file.
fn head(path: &Path) -> Result<Vec<u8>, Error> {
    use std::io::Read;
    let mut head = Vec::with_capacity(64);
    fs::File::open(path).and_then(|f| f.take(64).read_to_end(&mut head)).map_err(|e| io_error("reading the download", e))?;
    Ok(head)
}

/// A Windows executable (the plugin's check before it runs one).
#[cfg_attr(not(windows), allow(dead_code))]
fn is_exe(head: &[u8]) -> bool {
    head.starts_with(b"MZ")
}

/// An ELF executable: every AppImage starts with its runtime.
#[cfg_attr(not(unix), allow(dead_code))]
fn is_elf(head: &[u8]) -> bool {
    head.len() > 52 && head.starts_with(b"\x7fELF")
}

/// Starts the downloaded NSIS installer (`args`: std::env::args_os().skip(1)). On Ok the caller exits right away so
/// the installer can replace the files; the installer then starts the new version.
#[cfg(windows)]
pub fn run_installer(update: &Downloaded, mode: InstallMode, args: &[OsString]) -> Result<(), Error> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW;

    if !is_exe(&head(update.path())?) {
        return Err(Error::new(Problem::WrongFile, "the download is not a Windows installer"));
    }
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let parameters = nsis_parameters(mode, true, &args);
    let wide = |s: &OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (verb, file, parameters) = (wide(OsStr::new("open")), wide(update.path().as_os_str()), wide(OsStr::new(&parameters)));
    // SAFETY: every pointer is a NUL-terminated UTF-16 string that outlives the call; no window owns the dialog.
    let result = unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), parameters.as_ptr(), std::ptr::null(), SW_SHOW)
    };
    if result as isize <= 32 {
        let e = std::io::Error::last_os_error();
        return Err(Error::new(Problem::Installer, format!("starting {}: {e}", update.path().display())));
    }
    Ok(())
}

/// Replaces the .app `bundle` (kind::bundle_path) with the downloaded <name>.app.tar.gz, staged in `staging`
/// (staging::staging_root of the bundle). On failure the old app is where it was (or, if even that failed, kept in its
/// `tauri_current_app*` folder, which the error names).
#[cfg(unix)]
pub fn install_app(bundle: &Path, update: &Downloaded, staging: &Path) -> Result<(), Error> {
    let unpacked = tempfile::Builder::new().prefix("tauri_updated_app").tempdir_in(staging).map_err(|e| io_error("unpack folder", e))?;
    let new_app = unpack_app(update.path(), unpacked.path())?;
    let backup = tempfile::Builder::new().prefix("tauri_current_app").tempdir_in(staging).map_err(|e| io_error("backup folder", e))?.keep();
    let old = backup.join("current_app");
    let result = match fs::rename(bundle, &old) {
        Ok(()) => put_in_place(bundle, &new_app, &old),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => as_administrator(bundle, &new_app, &old),
        Err(e) => Err(io_error("moving the app aside", e)),
    };
    let lost = fs::symlink_metadata(bundle).is_err() && fs::symlink_metadata(&old).is_ok();
    if lost {
        return Err(match result {
            Err(e) => Error::new(e.problem, format!("{}; the old app is in {}", e.detail, old.display())),
            Ok(()) => Error::new(Problem::Other, format!("the app is missing; the old one is in {}", old.display())),
        });
    }
    let _ = fs::remove_dir_all(&backup);
    if result.is_ok() {
        // The plugin's: Launch Services and the Finder notice the new bundle.
        let _ = std::process::Command::new("touch").arg(bundle).status();
    }
    result
}

/// Moves the new app in (the old one is already aside at `old`); deletes the old one, or brings it back when the new
/// one cannot go in.
#[cfg(unix)]
fn put_in_place(bundle: &Path, new_app: &Path, old: &Path) -> Result<(), Error> {
    match fs::rename(new_app, bundle) {
        Ok(()) => {
            let _ = fs::remove_dir_all(old);
            Ok(())
        }
        Err(e) => {
            let e = io_error("moving the new app in", e);
            match fs::rename(old, bundle) {
                Ok(()) => Err(e),
                Err(back) => Err(Error::new(e.problem, format!("{}; putting the old one back: {back}", e.detail))),
            }
        }
    }
}

/// The same moves as one shell script ($1 the app, $2 the new app, $3 where the old one goes): the old app aside, the
/// new one in and the old one deleted, or the old one back when the new one cannot go in.
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const SWAP_SCRIPT: &str = r#"/bin/mv -f "$1" "$3" || exit 1
if /bin/mv -f "$2" "$1"; then /bin/rm -rf "$3"; exit 0; fi
/bin/mv -f "$3" "$1"
exit 1
"#;

/// Runs SWAP_SCRIPT through osascript (`admin`: with the system's administrator dialog, as the plugin's AppleScript
/// did). The paths go as arguments (`quoted form`), never into the script's text.
#[cfg(target_os = "macos")]
fn swap_with_osascript(admin: bool, bundle: &Path, new_app: &Path, old: &Path) -> Result<(), String> {
    let privileges = if admin { " with administrator privileges" } else { "" };
    let line = format!(
        "do shell script \"/bin/sh -c \" & quoted form of (item 1 of argv) & \" sh \" & quoted form of (item 2 of argv) & \" \" & \
         quoted form of (item 3 of argv) & \" \" & quoted form of (item 4 of argv){privileges}"
    );
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", &line, "-e", "end run", SWAP_SCRIPT])
        .args([bundle, new_app, old])
        .output()
        .map_err(|e| format!("osascript: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("osascript: {} {}", output.status, String::from_utf8_lossy(&output.stderr).trim()))
    }
}

#[cfg(target_os = "macos")]
fn as_administrator(bundle: &Path, new_app: &Path, old: &Path) -> Result<(), Error> {
    // Cancelled or refused: the user's to fix (another way to install is the release page).
    swap_with_osascript(true, bundle, new_app, old).map_err(|detail| Error::new(Problem::Permission, detail))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn as_administrator(bundle: &Path, _new_app: &Path, _old: &Path) -> Result<(), Error> {
    Err(Error::new(Problem::Permission, format!("no permission to move {}", bundle.display())))
}

/// Unpacks the updater archive into `into` and returns its one top folder, `<name>.app`. Entries are unpacked with
/// tar's own checks (nothing outside `into`, also not through a link the archive made), and an archive of anything
/// else than one .app is refused.
#[cfg(unix)]
fn unpack_app(archive: &Path, into: &Path) -> Result<PathBuf, Error> {
    let wrong = |what: String| Error::new(Problem::WrongFile, format!("the updater archive: {what}"));
    let file = fs::File::open(archive).map_err(|e| io_error("opening the download", e))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
    for entry in tar.entries().map_err(|e| wrong(e.to_string()))? {
        let mut entry = entry.map_err(|e| wrong(e.to_string()))?;
        let path = entry.path().map(|p| p.display().to_string()).unwrap_or_default();
        match entry.unpack_in(into) {
            Ok(true) => {}
            Ok(false) => return Err(wrong(format!("{path:?} points outside its folder"))),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Err(io_error("unpacking the update", e)),
            Err(e) => return Err(wrong(format!("{path:?}: {e}"))),
        }
    }
    let tops: Vec<PathBuf> = fs::read_dir(into).map_err(|e| io_error("unpack folder", e))?.flatten().map(|e| e.path()).collect();
    match tops.as_slice() {
        [top] if top.is_dir() && top.extension().is_some_and(|x| x == "app") => Ok(top.clone()),
        _ => Err(wrong(format!("{} top entries, expected one <name>.app folder", tops.len()))),
    }
}

/// Replaces the AppImage file `appimage` ($APPIMAGE) with the download, keeping its mode; the old file goes to a
/// `tauri_current_app*` folder in `staging` (staging::staging_root of the AppImage: the same file system) and is
/// deleted once the new one is in place, or comes back when it cannot be.
#[cfg(unix)]
pub fn install_appimage(appimage: &Path, update: &Downloaded, staging: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    if !is_elf(&head(update.path())?) {
        return Err(Error::new(Problem::WrongFile, "the download is not an AppImage"));
    }
    let permissions = fs::metadata(appimage).map_err(|e| io_error("the AppImage", e))?.permissions();
    fs::set_permissions(update.path(), permissions.clone()).map_err(|e| io_error("the download's mode", e))?;
    let backup = tempfile::Builder::new()
        .prefix("tauri_current_app")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(staging)
        .map_err(|e| io_error("backup folder", e))?
        .keep();
    let old = backup.join("current_app.AppImage");
    if let Err(e) = fs::rename(appimage, &old) {
        let _ = fs::remove_dir_all(&backup);
        return Err(io_error("moving the AppImage aside", e));
    }
    // A rename when the download is on the same file system (staging_root), else a copy (the plugin wrote the bytes).
    let placed = fs::rename(update.path(), appimage)
        .or_else(|_| fs::copy(update.path(), appimage).and_then(|_| fs::set_permissions(appimage, permissions)))
        .map_err(|e| io_error("putting the new AppImage in place", e));
    match placed {
        Ok(()) => {
            let _ = fs::remove_dir_all(&backup);
            Ok(())
        }
        Err(e) => match fs::rename(&old, appimage) {
            Ok(()) => {
                let _ = fs::remove_dir_all(&backup);
                Err(e)
            }
            Err(back) => Err(Error::new(e.problem, format!("{}; the old AppImage stays in {}: {back}", e.detail, old.display()))),
        },
    }
}

/// `<key>name</key><string>value</string>` of an XML property list (tauri-bundler writes Info.plist as XML).
fn plist_string(xml: &str, key: &str) -> Option<String> {
    let after = &xml[xml.find(&format!("<key>{key}</key>"))? + key.len() + 11..];
    let value = after.trim_start().strip_prefix("<string>")?;
    Some(value[..value.find("</string>")?].to_string())
}

/// What to start after an install (tauri's restart): the AppImage file itself (`appimage`: $APPIMAGE, Linux only),
/// else the bundle's executable as its new Info.plist names it (macOS: an update may rename it), else `exe`.
pub fn relaunch_path(exe: &Path, appimage: Option<&Path>) -> PathBuf {
    if let Some(image) = appimage.filter(|p| !p.as_os_str().is_empty()) {
        return image.to_path_buf();
    }
    if crate::kind::in_app_bundle(exe)
        && let Some(macos) = exe.parent()
        && let Some(contents) = macos.parent()
        && let Some(name) = fs::read_to_string(contents.join("Info.plist")).ok().and_then(|xml| plist_string(&xml, "CFBundleExecutable"))
        && !name.is_empty()
        && !name.contains('/')
    {
        return macos.join(name);
    }
    exe.to_path_buf()
}

/// Starts the new version (relaunch_path with this run's arguments, std::env::args_os().skip(1)); the caller exits.
pub fn relaunch(exe: &Path, appimage: Option<&Path>, args: &[OsString]) -> std::io::Result<()> {
    std::process::Command::new(relaunch_path(exe, appimage)).args(args).spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nsis_gets_the_plugins_arguments() {
        assert_eq!(nsis_parameters(InstallMode::Passive, true, &[]), "/P /UPDATE /R /ARGS");
        assert_eq!(nsis_parameters(InstallMode::Quiet, true, &[]), "/S /UPDATE /R /ARGS");
        assert_eq!(nsis_parameters(InstallMode::BasicUi, true, &[]), "/UPDATE /ARGS");
        assert_eq!(nsis_parameters(InstallMode::Passive, false, &["x".into()]), "/P /UPDATE");
        let args = ["--flag".to_string(), "some space".into()];
        assert_eq!(nsis_parameters(InstallMode::default(), true, &args), "/P /UPDATE /R /ARGS --flag \"some space\"");
    }

    #[test]
    fn nsis_arguments_are_escaped_as_the_plugin_does() {
        // The plugin's own cases.
        let cases = [
            ("something", "something"),
            ("--flag", "--flag"),
            ("--empty=", "--empty="),
            ("--arg=value", "--arg=value"),
            ("some space", "\"some space\""),
            ("--arg value", "\"--arg value\""),
            ("--arg=unwrapped space", "\"--arg=unwrapped space\""),
            ("--arg=\"wrapped\"", "--arg=\\\"wrapped\\\""),
            ("--arg=\"wrapped space\"", "\"--arg=\\\"wrapped space\\\"\""),
            ("--arg=midword\"wrapped space\"", "\"--arg=midword\\\"wrapped space\\\"\""),
            ("", "\"\""),
        ];
        for (arg, escaped) in cases {
            assert_eq!(escape_nsis_arg(arg), escaped, "{arg}");
        }
        // A slash would read as an installer switch; backslashes before a quote are doubled.
        assert_eq!(escape_nsis_arg("/S"), "\"/S\"");
        assert_eq!(escape_nsis_arg("C:\\a b\\"), "\"C:\\a b\\\\\"");
        assert_eq!(escape_nsis_arg("a\\\"b"), "a\\\\\\\"b");
    }

    #[test]
    fn file_kinds() {
        assert!(is_exe(b"MZ\x90\x00") && !is_exe(b"\x7fELF") && !is_exe(b"M"));
        let elf = [b"\x7fELF".as_slice(), &[0; 60]].concat();
        assert!(is_elf(&elf) && !is_elf(b"\x7fELF") && !is_elf(&[b"MZ".as_slice(), &[0; 60]].concat()));
    }

    #[test]
    fn the_new_executable_is_started() {
        let root = tempfile::tempdir().unwrap();
        let macos = root.path().join("easy-study.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("easy-study");
        // No Info.plist (or none that says): the same path.
        assert_eq!(relaunch_path(&exe, None), exe);
        let plist = "<?xml version=\"1.0\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>CFBundleExecutable</key>\n\t\
                     <string>easy-study-2</string>\n</dict>\n</plist>\n";
        fs::write(macos.parent().unwrap().join("Info.plist"), plist).unwrap();
        assert_eq!(relaunch_path(&exe, None), macos.join("easy-study-2"));
        assert_eq!(plist_string(plist, "CFBundleIdentifier"), None);
        assert_eq!(plist_string("<key>CFBundleExecutable</key><string>../x</string>", "CFBundleExecutable").as_deref(), Some("../x"));
        fs::write(macos.parent().unwrap().join("Info.plist"), "<key>CFBundleExecutable</key><string>../x</string>").unwrap();
        assert_eq!(relaunch_path(&exe, None), exe);
        // An AppImage restarts as the file.
        let image = Path::new("/home/me/Apps/easy-study.AppImage");
        assert_eq!(relaunch_path(Path::new("/tmp/.mount_x/usr/bin/easy-study"), Some(image)), image);
        assert_eq!(relaunch_path(&exe, Some(Path::new(""))), exe);
    }

    #[cfg(unix)]
    mod unix {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;

        /// A download as fetch leaves it (the signature is fetch's test).
        fn downloaded(root: &Path, name: &str, bytes: &[u8]) -> Downloaded {
            let dir = crate::staging::download_dir(root, "easy-study", "0.7.0").unwrap();
            let file = dir.join(name);
            fs::write(&file, bytes).unwrap();
            Downloaded { version: "0.7.0".into(), dir, file }
        }

        type Archive = tar::Builder<flate2::write::GzEncoder<Vec<u8>>>;

        /// A .tar.gz made by `build`.
        fn archive_of(build: impl FnOnce(&mut Archive)) -> Vec<u8> {
            let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
            build(&mut builder);
            builder.into_inner().unwrap().finish().unwrap()
        }

        /// A <name>.app.tar.gz with `files` (path, bytes) and `links` (path, target), as CI packs it.
        fn app_archive(files: &[(&str, &[u8])], links: &[(&str, &str)]) -> Vec<u8> {
            archive_of(|b| {
                for (path, bytes) in files {
                    let mut header = tar::Header::new_gnu();
                    header.set_size(bytes.len() as u64);
                    header.set_mode(if path.contains("/MacOS/") { 0o755 } else { 0o644 });
                    header.set_cksum();
                    b.append_data(&mut header, path, *bytes).unwrap();
                }
                for (path, target) in links {
                    let mut header = tar::Header::new_gnu();
                    header.set_entry_type(tar::EntryType::Symlink);
                    header.set_size(0);
                    header.set_mode(0o755);
                    b.append_link(&mut header, path, target).unwrap();
                }
            })
        }

        /// An installed app with an old binary, in a folder of the test.
        fn installed_app(root: &Path) -> PathBuf {
            let bundle = root.join("Applications/easy-study.app");
            fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
            fs::write(bundle.join("Contents/MacOS/easy-study"), b"old").unwrap();
            fs::write(bundle.join("Contents/old-only"), b"old").unwrap();
            bundle
        }

        fn entries(dir: &Path) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        }

        #[test]
        fn the_app_is_swapped() {
            let root = tempfile::tempdir().unwrap();
            let bundle = installed_app(root.path());
            let staging = root.path().join("staging");
            fs::create_dir(&staging).unwrap();
            let archive = app_archive(
                &[("easy-study.app/Contents/MacOS/easy-study", b"new"), ("easy-study.app/Contents/Info.plist", b"<plist/>")],
                &[("easy-study.app/Contents/Current", "MacOS")],
            );
            let update = downloaded(&staging, "easy-study-0.7.0_aarch64.app.tar.gz", &archive);
            install_app(&bundle, &update, &staging).unwrap();
            assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"new");
            assert_eq!(fs::metadata(bundle.join("Contents/MacOS/easy-study")).unwrap().permissions().mode() & 0o777, 0o755);
            assert_eq!(fs::read_link(bundle.join("Contents/Current")).unwrap(), Path::new("MacOS"));
            assert!(!bundle.join("Contents/old-only").exists());
            // Nothing is left but the download, which the caller discards.
            assert_eq!(entries(&staging).len(), 1);
            update.discard();
            assert!(entries(&staging).is_empty());
            // The archive's own top folder name does not matter (a renamed app keeps its name).
            let other = app_archive(&[("Renamed.app/Contents/MacOS/easy-study", b"newer")], &[]);
            let update = downloaded(&staging, "x.app.tar.gz", &other);
            install_app(&bundle, &update, &staging).unwrap();
            assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"newer");
        }

        #[test]
        fn a_bad_archive_changes_nothing() {
            let root = tempfile::tempdir().unwrap();
            let bundle = installed_app(root.path());
            let staging = root.path().join("staging");
            fs::create_dir(&staging).unwrap();
            let two = app_archive(&[("a.app/Contents/x", b"1"), ("b.app/Contents/x", b"2")], &[]);
            let not_app = app_archive(&[("easy-study/Contents/x", b"1")], &[]);
            // A link out of the folder, then a file through it.
            let through_link = archive_of(|b| {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                b.append_link(&mut header, "easy-study.app/Contents/out", "../../../..").unwrap();
                let mut header = tar::Header::new_gnu();
                header.set_size(1);
                header.set_cksum();
                b.append_data(&mut header, "easy-study.app/Contents/out/escaped", &b"x"[..]).unwrap();
            });
            // A raw `..` in a name (tar's builder refuses to write one).
            let dotdot = archive_of(|b| {
                let mut header = tar::Header::new_gnu();
                header.as_gnu_mut().unwrap().name[..18].copy_from_slice(b"../escaped.app/x/y");
                header.set_size(1);
                header.set_cksum();
                b.append(&header, &b"x"[..]).unwrap();
            });
            let cases = [("two apps", two), ("no app", not_app), ("through a link", through_link), ("..", dotdot), ("not gzip", b"plain".to_vec())];
            for (what, bytes) in cases {
                let update = downloaded(&staging, "x.app.tar.gz", &bytes);
                let err = install_app(&bundle, &update, &staging).unwrap_err();
                assert_eq!(err.problem, Problem::WrongFile, "{what}: {err}");
                assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"old", "{what}");
                update.discard();
                assert!(entries(&staging).is_empty(), "{what}: {:?}", entries(&staging));
            }
            assert!(!root.path().join("escaped").exists() && !root.path().join("escaped.app").exists());
            assert_eq!(entries(root.path()), ["Applications", "staging"]);
        }

        #[test]
        fn the_old_app_comes_back() {
            let root = tempfile::tempdir().unwrap();
            let bundle = installed_app(root.path());
            let old = root.path().join("backup/current_app");
            fs::create_dir(root.path().join("backup")).unwrap();
            fs::rename(&bundle, &old).unwrap();
            // The new app cannot go in (here: it is not there).
            let err = put_in_place(&bundle, &root.path().join("missing.app"), &old).unwrap_err();
            assert!(err.detail.starts_with("moving the new app in"), "{err}");
            assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"old");
            assert!(!old.exists());
        }

        #[test]
        fn the_swap_script_swaps_or_puts_back() {
            let root = tempfile::tempdir().unwrap();
            let run = |bundle: &Path, new_app: &Path, old: &Path| {
                let mut sh = std::process::Command::new("/bin/sh");
                sh.args(["-c", SWAP_SCRIPT, "sh"]).args([bundle, new_app, old]).stderr(std::process::Stdio::null());
                sh.status().unwrap().success()
            };
            // Paths with spaces and quotes.
            let bundle = installed_app(&root.path().join("it's here"));
            let new_app = root.path().join("new \"one\".app");
            fs::create_dir_all(new_app.join("Contents/MacOS")).unwrap();
            fs::write(new_app.join("Contents/MacOS/easy-study"), b"new").unwrap();
            let old = root.path().join("current_app");
            assert!(run(&bundle, &new_app, &old));
            assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"new");
            assert!(!old.exists() && !new_app.exists());
            // The new one is missing: the old one comes back, and the script fails.
            assert!(!run(&bundle, &root.path().join("missing.app"), &old));
            assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"new");
            assert!(!old.exists());
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn osascript_gets_the_paths_as_arguments() {
            // Without the administrator dialog: the same script and quoting as the real call.
            let root = tempfile::tempdir().unwrap();
            let bundle = installed_app(&root.path().join("a 'quoted' \"folder\" $HOME"));
            let new_app = root.path().join("new.app");
            fs::create_dir_all(new_app.join("Contents/MacOS")).unwrap();
            fs::write(new_app.join("Contents/MacOS/easy-study"), b"new").unwrap();
            let old = root.path().join("current_app");
            swap_with_osascript(false, &bundle, &new_app, &old).unwrap();
            assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"new");
            assert!(!old.exists());
            assert!(swap_with_osascript(false, &bundle, &root.path().join("missing.app"), &old).is_err());
            assert_eq!(fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"new");
        }

        #[test]
        fn the_appimage_is_replaced_keeping_its_mode() {
            let root = tempfile::tempdir().unwrap();
            let apps = root.path().join("Apps");
            fs::create_dir(&apps).unwrap();
            let appimage = apps.join("easy-study.AppImage");
            let old = [b"\x7fELF".as_slice(), &[1; 100]].concat();
            fs::write(&appimage, &old).unwrap();
            fs::set_permissions(&appimage, fs::Permissions::from_mode(0o750)).unwrap();
            let staging = root.path().join("staging");
            fs::create_dir(&staging).unwrap();
            let new = [b"\x7fELF".as_slice(), &[2; 100]].concat();
            let update = downloaded(&staging, "easy-study-0.7.0_amd64.AppImage", &new);
            install_appimage(&appimage, &update, &staging).unwrap();
            assert_eq!(fs::read(&appimage).unwrap(), new);
            assert_eq!(fs::metadata(&appimage).unwrap().permissions().mode() & 0o7777, 0o750);
            // The download was moved, the backup removed; the folder is the caller's to discard.
            assert_eq!(entries(&staging).len(), 1);
            update.discard();
            assert!(entries(&staging).is_empty() && entries(&apps) == ["easy-study.AppImage"]);
        }

        #[test]
        fn only_an_appimage_replaces_the_appimage() {
            let root = tempfile::tempdir().unwrap();
            let appimage = root.path().join("easy-study.AppImage");
            let old = [b"\x7fELF".as_slice(), &[1; 100]].concat();
            fs::write(&appimage, &old).unwrap();
            let staging = root.path().join("staging");
            fs::create_dir(&staging).unwrap();
            for bytes in [b"MZ not an AppImage".to_vec(), vec![]] {
                let update = downloaded(&staging, "x.AppImage", &bytes);
                assert_eq!(install_appimage(&appimage, &update, &staging).unwrap_err().problem, Problem::WrongFile);
                assert_eq!(fs::read(&appimage).unwrap(), old);
                update.discard();
            }
            // No AppImage to replace: nothing happens.
            let new = [b"\x7fELF".as_slice(), &[2; 100]].concat();
            let update = downloaded(&staging, "x.AppImage", &new);
            assert!(install_appimage(&root.path().join("missing.AppImage"), &update, &staging).is_err());
            assert_eq!(fs::read(update.path()).unwrap(), new);
            update.discard();
            assert!(entries(&staging).is_empty());
        }
    }
}
