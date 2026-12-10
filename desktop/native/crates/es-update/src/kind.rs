//! How this copy of the app gets a new version (update.rs install_kind), and which file of latest.json is its own:
//! tauri-plugin-updater's platform keys `{os}-{arch}[-{installer}]` and the asset names of release-assets.mjs.

use std::path::{Path, PathBuf};

/// The package this binary was shipped in (tauri-utils' BundleType, the ones the app is shipped as).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bundle {
    /// macOS: the .app (the dmg holds one too).
    App,
    Nsis,
    Msi,
    AppImage,
    /// The .deb, and the Arch package that repackages it.
    Deb,
    Rpm,
}

impl Bundle {
    /// The `{installer}` of the plugin's platform keys.
    pub fn installer(self) -> &'static str {
        match self {
            Bundle::App => "app",
            Bundle::Nsis => "nsis",
            Bundle::Msi => "msi",
            Bundle::AppImage => "appimage",
            Bundle::Deb => "deb",
            Bundle::Rpm => "rpm",
        }
    }

    /// The bundle tauri-bundler patched into the marker (tauri-utils' names; the Arch package's is not used).
    pub fn from_marker(marker: &str) -> Option<Bundle> {
        match marker {
            "__TAURI_BUNDLE_TYPE_VAR_DEB" => Some(Bundle::Deb),
            "__TAURI_BUNDLE_TYPE_VAR_RPM" => Some(Bundle::Rpm),
            "__TAURI_BUNDLE_TYPE_VAR_APP" => Some(Bundle::AppImage),
            "__TAURI_BUNDLE_TYPE_VAR_MSI" => Some(Bundle::Msi),
            "__TAURI_BUNDLE_TYPE_VAR_NSS" => Some(Bundle::Nsis),
            _ => None,
        }
    }
}

/// tauri-utils' marker, byte for byte: tauri-bundler (which xtask packages with) finds it in the binary and writes the
/// package type over it, as it did in the Tauri app. Nothing in this crate may contain the same bytes (the bundler
/// patches the first match). macOS bundles and the AppImage xtask makes itself are left as they are.
#[used]
static mut BUNDLE_TYPE: &str = "__TAURI_BUNDLE_TYPE_VAR_UNK";

/// The package the bundler patched into this binary (tauri-utils' bundle_type): unpatched, a macOS build counts as
/// the .app (install_kind then tells a real bundle from `cargo run`), anything else as none.
pub fn bundle_type() -> Option<Bundle> {
    // SAFETY: nothing writes the static while the program runs; the read is volatile, so it is the bytes in the
    // binary that are read (the bundler's patch), never a value the compiler assumed.
    let marker: &str = unsafe { std::ptr::read_volatile(&raw const BUNDLE_TYPE) };
    Bundle::from_marker(marker).or(cfg!(target_os = "macos").then_some(Bundle::App))
}

/// The package of this copy: the marker's, else (Linux) the AppImage it runs from, which xtask makes without the
/// bundler and so without the marker. `appimage` and `appdir` are $APPIMAGE and $APPDIR, set by the AppImage's
/// runtime; the executable must be inside the mounted image, so variables inherited from another AppImage (an editor
/// that started a development build) count for nothing.
pub fn detect_bundle(os: &str, marker: Option<Bundle>, exe: &Path, appimage: Option<&Path>, appdir: Option<&Path>) -> Option<Bundle> {
    if marker.is_some() || os != "linux" {
        return marker;
    }
    let set = |p: Option<&Path>| p.filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf);
    match (set(appimage), set(appdir)) {
        (Some(_), Some(dir)) if exe.starts_with(&dir) => Some(Bundle::AppImage),
        _ => None,
    }
}

/// How this copy of the app gets a new version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Install {
    InApp,
    /// From the release page (packages, a translocated app, a development build).
    Download,
    #[default]
    None,
}

/// What this copy is (the settings say which file it would install).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    App,
    Nsis,
    Appimage,
    Deb,
    Rpm,
    Arch,
    #[default]
    None,
}

/// Why this copy updates from the release page (the app's fixed text for each).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// macOS: a translocated copy, or one started from the dmg: move it to Applications first.
    MoveApp,
    /// Windows: not the NSIS installer's copy (the MSI).
    Installer,
    /// An extracted AppImage: there is no file to replace.
    Extracted,
    Arch,
    Deb,
    Rpm,
    /// A development build (the app's own cfg!(debug_assertions); install_kind never says it).
    Dev,
}

/// (kind, install, reason) of this copy. Pure: the caller passes the facts (std::env::consts::OS, the bundle,
/// $APPIMAGE, the executable's path, an Arch package marker).
pub fn install_kind(os: &str, bundle: Option<Bundle>, appimage: Option<&Path>, exe: &Path, arch_package: bool) -> (Kind, Install, Option<Reason>) {
    match os {
        "macos" => {
            // An unpatched macOS build counts as the .app, `cargo run` too: only a real bundle counts (target/debug
            // must never be replaced).
            if !in_app_bundle(exe) {
                return (Kind::None, Install::None, None);
            }
            let path = exe.to_string_lossy();
            if path.contains("/AppTranslocation/") || path.starts_with("/Volumes/") {
                (Kind::App, Install::Download, Some(Reason::MoveApp))
            } else {
                (Kind::App, Install::InApp, None)
            }
        }
        "windows" => match bundle {
            Some(Bundle::Nsis) => (Kind::Nsis, Install::InApp, None),
            None => (Kind::None, Install::None, None),
            Some(_) => (Kind::None, Install::Download, Some(Reason::Installer)),
        },
        "linux" => match bundle {
            Some(Bundle::AppImage) if appimage.is_some_and(|p| !p.as_os_str().is_empty()) => (Kind::Appimage, Install::InApp, None),
            // An extracted AppImage (squashfs-root): there is no file to replace.
            Some(Bundle::AppImage) => (Kind::Appimage, Install::Download, Some(Reason::Extracted)),
            // The Arch package repackages the .deb, so its binary says Deb.
            Some(Bundle::Deb) if arch_package => (Kind::Arch, Install::Download, Some(Reason::Arch)),
            Some(Bundle::Deb) => (Kind::Deb, Install::Download, Some(Reason::Deb)),
            Some(Bundle::Rpm) => (Kind::Rpm, Install::Download, Some(Reason::Rpm)),
            _ => (Kind::None, Install::None, None),
        },
        _ => (Kind::None, Install::None, None),
    }
}

/// `…/<name>.app/Contents/MacOS/<binary>`.
pub(crate) fn in_app_bundle(exe: &Path) -> bool {
    let mut up = exe.ancestors().skip(1).map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    up.next().as_deref() == Some("MacOS") && up.next().as_deref() == Some("Contents") && up.next().is_some_and(|n| n.ends_with(".app"))
}

/// The .app folder an executable runs from (what a macOS install replaces), None outside a bundle.
pub fn bundle_path(exe: &Path) -> Option<PathBuf> {
    in_app_bundle(exe).then(|| exe.ancestors().nth(3).map(Path::to_path_buf)).flatten()
}

/// The Arch package (easy-study-bin) is installed here.
pub fn arch_package() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let pacman = std::fs::read_dir("/var/lib/pacman/local")
        .map(|dir| dir.flatten().any(|e| e.file_name().to_string_lossy().starts_with("easy-study-bin-")))
        .unwrap_or(false);
    pacman || Path::new("/etc/arch-release").exists()
}

/// The platform keys of latest.json this copy looks up, in order (`os`, `arch`: std::env::consts). The plugin's own
/// lookup: `{os}-{arch}-{installer}`, then `{os}-{arch}`. deb, rpm, Arch and development builds on Linux only check,
/// through the AppImage's key alone: latest.json has no bare `linux-<arch>` (which they would fall back to and then try
/// to install an AppImage as a package). Empty for an OS or CPU the plugin did not know.
pub fn platform_keys(os: &str, arch: &str, bundle: Option<Bundle>, install: Install) -> Vec<String> {
    let os = match os {
        "macos" => "darwin",
        "windows" => "windows",
        "linux" => "linux",
        _ => return Vec::new(),
    };
    let arch = match arch {
        "x86" => "i686",
        "x86_64" => "x86_64",
        "arm" => "armv7",
        "aarch64" => "aarch64",
        "riscv64" => "riscv64",
        _ => return Vec::new(),
    };
    if os == "linux" && install != Install::InApp {
        return vec![format!("linux-{arch}-appimage")];
    }
    let mut keys: Vec<String> = bundle.map(|b| format!("{os}-{arch}-{}", b.installer())).into_iter().collect();
    keys.push(format!("{os}-{arch}"));
    keys
}

/// The end of the updater file's name for this build (release-assets.mjs UPDATER_ARTIFACTS): the signature's `file:`
/// must end with it. None: this copy never installs in the app.
pub fn expected_file_suffix(os: &str, arch: &str, kind: Kind) -> Option<&'static str> {
    match (os, arch, kind) {
        ("macos", "aarch64", Kind::App) => Some("_aarch64.app.tar.gz"),
        ("macos", "x86_64", Kind::App) => Some("_x64.app.tar.gz"),
        ("windows", "x86_64", Kind::Nsis) => Some("_x64-setup.exe"),
        ("linux", "x86_64", Kind::Appimage) => Some("_amd64.AppImage"),
        ("linux", "aarch64", Kind::Appimage) => Some("_aarch64.AppImage"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_kinds() {
        let p = Path::new;
        let app = p("/Applications/easy-study.app/Contents/MacOS/easy-study");
        assert_eq!(install_kind("macos", Some(Bundle::App), None, app, false), (Kind::App, Install::InApp, None));
        let translocated = p("/private/var/folders/x/T/AppTranslocation/1234/d/easy-study.app/Contents/MacOS/easy-study");
        assert_eq!(install_kind("macos", Some(Bundle::App), None, translocated, false), (Kind::App, Install::Download, Some(Reason::MoveApp)));
        let dmg = p("/Volumes/easy-study/easy-study.app/Contents/MacOS/easy-study");
        assert_eq!(install_kind("macos", Some(Bundle::App), None, dmg, false).1, Install::Download);
        // `cargo run`: an unpatched macOS build says App too, but there is no bundle to replace.
        let dev = p("/home/me/easy-study/desktop/native/target/debug/easy-study");
        assert_eq!(install_kind("macos", Some(Bundle::App), None, dev, false), (Kind::None, Install::None, None));
        assert_eq!(install_kind("macos", Some(Bundle::App), None, p("/x/Contents/MacOS/easy-study"), false).1, Install::None);

        let exe = p("C:\\Apps\\easy-study\\easy-study.exe");
        assert_eq!(install_kind("windows", Some(Bundle::Nsis), None, exe, false), (Kind::Nsis, Install::InApp, None));
        assert_eq!(install_kind("windows", Some(Bundle::Msi), None, exe, false), (Kind::None, Install::Download, Some(Reason::Installer)));
        assert_eq!(install_kind("windows", None, None, exe, false), (Kind::None, Install::None, None));

        let bin = p("/tmp/.mount_easyXYZ/usr/bin/easy-study");
        let image = p("/home/me/Apps/easy-study_0.5.0_amd64.AppImage");
        assert_eq!(install_kind("linux", Some(Bundle::AppImage), Some(image), bin, false), (Kind::Appimage, Install::InApp, None));
        let extracted = p("/ci/squashfs-root/usr/bin/easy-study");
        let extracted_kind = (Kind::Appimage, Install::Download, Some(Reason::Extracted));
        assert_eq!(install_kind("linux", Some(Bundle::AppImage), None, extracted, false), extracted_kind);
        assert_eq!(install_kind("linux", Some(Bundle::AppImage), Some(p("")), bin, false).1, Install::Download);
        let usr = p("/usr/bin/easy-study");
        assert_eq!(install_kind("linux", Some(Bundle::Deb), None, usr, true), (Kind::Arch, Install::Download, Some(Reason::Arch)));
        assert_eq!(install_kind("linux", Some(Bundle::Deb), None, usr, false), (Kind::Deb, Install::Download, Some(Reason::Deb)));
        assert_eq!(install_kind("linux", Some(Bundle::Rpm), None, usr, false), (Kind::Rpm, Install::Download, Some(Reason::Rpm)));
        assert_eq!(install_kind("linux", None, None, p("/home/me/easy-study/target/debug/easy-study"), false), (Kind::None, Install::None, None));
        assert_eq!(install_kind("freebsd", Some(Bundle::Deb), None, usr, false), (Kind::None, Install::None, None));
    }

    #[test]
    fn the_bundle_of_this_copy() {
        assert_eq!(Bundle::from_marker("__TAURI_BUNDLE_TYPE_VAR_NSS"), Some(Bundle::Nsis));
        assert_eq!(Bundle::from_marker("__TAURI_BUNDLE_TYPE_VAR_APP"), Some(Bundle::AppImage));
        assert_eq!(Bundle::from_marker("__TAURI_BUNDLE_TYPE_VAR_DEB"), Some(Bundle::Deb));
        assert_eq!(Bundle::from_marker("__TAURI_BUNDLE_TYPE_VAR_RPM"), Some(Bundle::Rpm));
        assert_eq!(Bundle::from_marker("__TAURI_BUNDLE_TYPE_VAR_MSI"), Some(Bundle::Msi));
        // The Arch package's own marker is never written (it repackages the .deb).
        assert_eq!(Bundle::from_marker("__TAURI_BUNDLE_TYPE_VAR_PAC"), None);
        // A test binary is not patched.
        assert_eq!(bundle_type(), cfg!(target_os = "macos").then_some(Bundle::App));

        let p = Path::new;
        let (bin, image, mount) = (p("/tmp/.mount_easyXYZ/usr/bin/easy-study"), p("/home/me/a.AppImage"), p("/tmp/.mount_easyXYZ"));
        assert_eq!(detect_bundle("linux", None, bin, Some(image), Some(mount)), Some(Bundle::AppImage));
        // Variables inherited from another AppImage: this executable is not inside it.
        let dev = p("/home/me/easy-study/target/debug/easy-study");
        assert_eq!(detect_bundle("linux", None, dev, Some(image), Some(mount)), None);
        assert_eq!(detect_bundle("linux", None, bin, Some(image), None), None);
        assert_eq!(detect_bundle("linux", None, bin, Some(p("")), Some(mount)), None);
        // The marker wins; other OSes only have the marker.
        assert_eq!(detect_bundle("linux", Some(Bundle::Deb), bin, Some(image), Some(mount)), Some(Bundle::Deb));
        assert_eq!(detect_bundle("windows", None, bin, Some(image), Some(mount)), None);

        let app = p("/Applications/easy-study.app/Contents/MacOS/easy-study");
        assert_eq!(bundle_path(app).as_deref(), Some(p("/Applications/easy-study.app")));
        assert_eq!(bundle_path(dev), None);
    }

    #[test]
    fn platform_keys_are_the_plugins() {
        let keys = |os, arch, bundle, install| platform_keys(os, arch, bundle, install);
        // latest.json has darwin-<arch> only: the -app key is looked up first and missing.
        assert_eq!(keys("macos", "aarch64", Some(Bundle::App), Install::InApp), ["darwin-aarch64-app", "darwin-aarch64"]);
        assert_eq!(keys("macos", "x86_64", Some(Bundle::App), Install::Download), ["darwin-x86_64-app", "darwin-x86_64"]);
        assert_eq!(keys("windows", "x86_64", Some(Bundle::Nsis), Install::InApp), ["windows-x86_64-nsis", "windows-x86_64"]);
        assert_eq!(keys("windows", "x86_64", Some(Bundle::Msi), Install::Download), ["windows-x86_64-msi", "windows-x86_64"]);
        assert_eq!(keys("windows", "x86_64", None, Install::None), ["windows-x86_64"]);
        assert_eq!(keys("linux", "x86_64", Some(Bundle::AppImage), Install::InApp), ["linux-x86_64-appimage", "linux-x86_64"]);
        // deb, rpm, Arch, an extracted AppImage, a development build: the AppImage's key alone.
        for (bundle, install) in [(Some(Bundle::Deb), Install::Download), (Some(Bundle::Rpm), Install::Download), (None, Install::None)] {
            assert_eq!(keys("linux", "aarch64", bundle, install), ["linux-aarch64-appimage"]);
        }
        assert_eq!(keys("linux", "x86_64", Some(Bundle::AppImage), Install::Download), ["linux-x86_64-appimage"]);
        assert!(keys("freebsd", "x86_64", None, Install::None).is_empty() && keys("linux", "mips", None, Install::None).is_empty());
    }

    #[test]
    fn file_suffixes_are_the_release_assets() {
        assert_eq!(expected_file_suffix("macos", "aarch64", Kind::App), Some("_aarch64.app.tar.gz"));
        assert_eq!(expected_file_suffix("macos", "x86_64", Kind::App), Some("_x64.app.tar.gz"));
        assert_eq!(expected_file_suffix("windows", "x86_64", Kind::Nsis), Some("_x64-setup.exe"));
        assert_eq!(expected_file_suffix("linux", "x86_64", Kind::Appimage), Some("_amd64.AppImage"));
        assert_eq!(expected_file_suffix("linux", "aarch64", Kind::Appimage), Some("_aarch64.AppImage"));
        // Packages and development builds are never installed in the app.
        assert_eq!(expected_file_suffix("linux", "x86_64", Kind::Deb), None);
        assert_eq!(expected_file_suffix("macos", "aarch64", Kind::None), None);
        assert_eq!(expected_file_suffix("windows", "aarch64", Kind::Nsis), None);
    }
}
