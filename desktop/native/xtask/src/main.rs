// Packaging for the native app with the Tauri CLI's own bundler (tauri-bundler as a library), so the bundles keep the
// layout, names and installer behaviour of the Tauri builds they update (desktop/src-tauri/tauri*.conf.json).
//   cargo run -p xtask -- package --bin-dir <dir with easy-study[.exe]> --version <v> [--identifier <id>]
//                                 [--target <triple>] [--types app,dmg,deb,rpm,nsis,appimage] [--resources <dir>]
//                                 [--appimage-runtime <AppImage type 2 runtime>]
// The bundles land in <bin-dir>/bundle/<kind>/. The identifier must be the one the binary was built with (ES_IDENTIFIER,
// app/src/lib.rs): by default the trial app's, whose bundles are named "easy-study next" (macOS, Windows), so
// installing one never replaces the installed app. They carry desktop/resources (what desktop/scripts/prepare.mjs fills:
// node, server, whisper, ffmpeg; on Linux also resources/bin/es-*-<triple>, which go to /usr/bin as in the Tauri
// packages). Linux packages depend on what the app links (GPUI: Vulkan, xkbcommon, Wayland/X11; cpal: ALSA) instead
// of WebKitGTK and OpenSSL; Windows installs for the current user with no WebView2.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tauri_bundler::{
    AppCategory, BundleBinary, BundleSettings, DebianSettings, Entitlements, MacOsSettings, NsisSettings, PackageSettings,
    PackageType, PlistKind, RpmSettings, SettingsBuilder, WindowsSettings, bundle_project,
};
use tauri_utils::config::{RpmCompression, WebviewInstallMode};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

/// The release key's id (desktop/scripts/release-assets.mjs UPDATER_KEY_ID): the spike signs only with throwaway keys.
const RELEASE_KEY_ID: &str = "8428B81A03E58D53";

/// `xtask sign --key <tauri key file> --version <v> <file>`: <file>.sig exactly as `tauri signer sign -p "" --app-version`
/// writes it (base64 of the minisign signature, trusted comment `timestamp:…\tfile:<name>\tversion:<v>`).
fn sign(args: &[String]) {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let key_file = arg(args, "--key").expect("--key");
    let version = arg(args, "--version").expect("--version");
    let file = PathBuf::from(args.last().expect("file"));
    let key_text = String::from_utf8(b64.decode(std::fs::read_to_string(&key_file).unwrap().trim()).unwrap()).unwrap();
    let secret = minisign::SecretKeyBox::from_string(&key_text).unwrap().into_secret_key(Some(String::new())).unwrap();
    let public = minisign::PublicKey::from_secret_key(&secret).unwrap();
    let key_id = public.keynum().iter().rev().map(|b| format!("{b:02X}")).collect::<String>();
    if key_id == RELEASE_KEY_ID {
        eprintln!("the spike never signs with the release key");
        std::process::exit(2);
    }
    let name = file.file_name().unwrap().to_string_lossy().to_string();
    let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let trusted = format!("timestamp:{timestamp}\tfile:{name}\tversion:{version}");
    let data = std::fs::File::open(&file).unwrap();
    let signature = minisign::sign(Some(&public), &secret, data, Some(&trusted), Some("signature from tauri secret key")).unwrap();
    let sig_file = PathBuf::from(format!("{}.sig", file.display()));
    std::fs::write(&sig_file, b64.encode(signature.to_string())).unwrap();
    println!("{} (key {key_id})", sig_file.display());
}

/// The identifier of builds without ES_IDENTIFIER (the installed app's is dev.easystudy.desktop, tauri.conf.json).
const TRIAL_IDENTIFIER: &str = "dev.easystudy.desktop.next";

/// The folders of desktop/resources the app runs (server.rs, paths.rs resource_dir), as the Tauri bundles carry them.
const RESOURCE_FOLDERS: [&str; 4] = ["node", "server", "whisper", "ffmpeg"];

fn resources_map(resources: &Path) -> HashMap<String, String> {
    RESOURCE_FOLDERS
        .iter()
        .map(|name| {
            let dir = resources.join(name);
            assert!(dir.is_dir(), "{} is missing (node desktop/scripts/prepare.mjs fills it)", dir.display());
            (format!("{}/", dir.display()), format!("{name}/"))
        })
        .collect()
}

/// Linux: resources/bin/es-<name>[-<variant>]-<triple>, installed as /usr/bin/es-<name>[-<variant>].
fn linux_bins(resources: &Path, triple: &str) -> Vec<String> {
    let mut bins: Vec<String> = std::fs::read_dir(resources.join("bin"))
        .map(|dir| {
            dir.flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&format!("-{triple}"))))
                .map(|p| p.display().to_string())
                .collect()
        })
        .unwrap_or_default();
    bins.sort();
    assert!(!bins.is_empty(), "no resources/bin/es-*-{triple} (node desktop/scripts/prepare.mjs --target {triple})");
    bins
}

fn strings(items: &[&str]) -> Option<Vec<String>> {
    Some(items.iter().map(|s| s.to_string()).collect())
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().unwrap();
        assert!(!kind.is_symlink(), "{}: a symbolic link (the bundles carry none)", src.display());
        if kind.is_dir() {
            copy_dir(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
        }
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}
#[cfg(not(unix))]
fn make_executable(_: &Path) {}

/// The Linux AppImage, made here: tauri-bundler's (linuxdeploy with its GTK plugin) is for WebKitGTK apps. The AppDir has
/// the .deb's layout (usr/bin/easy-study and es-*, usr/lib/easy-study/<resources>, which paths.rs resource_dir finds
/// next to the exe, the desktop file and icons) and no libraries: the app links only what every desktop has
/// (xkbcommon, fontconfig, freetype, ALSA), and the Vulkan loader and libwayland-client must be the user's own
/// (desktop/scripts/appimage.mjs). The image is AppImage's type 2 runtime followed by a squashfs of the AppDir
/// (squashfs-tools 4.4 or later; files owned by root, no xattrs, a fixed time, like appimagetool).
fn appimage(bin_dir: &Path, resources: &Path, triple: &str, version: &str, runtime: &Path, icons: &Path) -> PathBuf {
    let runtime = std::fs::read(runtime).expect("--appimage-runtime");
    assert!(runtime.starts_with(b"\x7fELF"), "--appimage-runtime: not an ELF executable");
    let out = bin_dir.join("bundle/appimage");
    let appdir = out.join("easy-study.AppDir");
    let _ = std::fs::remove_dir_all(&appdir);
    let usr_bin = appdir.join("usr/bin");
    std::fs::create_dir_all(&usr_bin).unwrap();
    std::fs::copy(bin_dir.join("easy-study"), usr_bin.join("easy-study")).expect("the easy-study binary");
    for bin in linux_bins(resources, triple) {
        let name = Path::new(&bin).file_name().unwrap().to_string_lossy().replace(&format!("-{triple}"), "");
        std::fs::copy(&bin, usr_bin.join(name)).unwrap();
    }
    for name in RESOURCE_FOLDERS {
        copy_dir(&resources.join(name), &appdir.join("usr/lib/easy-study").join(name));
    }
    // tauri-bundler's freedesktop template, as the .deb and .rpm install it.
    let desktop = "[Desktop Entry]\nCategories=Education;\nComment=Study lecture PDFs slide by slide with an LLM tutor\n\
                   Exec=easy-study\nStartupWMClass=easy-study\nIcon=easy-study\nName=easy-study\nTerminal=false\nType=Application\n";
    std::fs::create_dir_all(appdir.join("usr/share/applications")).unwrap();
    std::fs::write(appdir.join("usr/share/applications/easy-study.desktop"), desktop).unwrap();
    std::fs::write(appdir.join("easy-study.desktop"), desktop).unwrap();
    for size in ["32x32", "64x64", "128x128", "256x256"] {
        let dir = appdir.join(format!("usr/share/icons/hicolor/{size}/apps"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(icons.join(format!("{size}.png")), dir.join("easy-study.png")).unwrap();
    }
    std::fs::copy(icons.join("256x256.png"), appdir.join("easy-study.png")).unwrap();
    std::fs::copy(icons.join("256x256.png"), appdir.join(".DirIcon")).unwrap();
    let app_run = appdir.join("AppRun");
    std::fs::write(&app_run, "#!/bin/sh\nHERE=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"$HERE/usr/bin/easy-study\" \"$@\"\n").unwrap();
    make_executable(&app_run);

    let image = out.join("easy-study.squashfs");
    let _ = std::fs::remove_file(&image);
    let status = std::process::Command::new("mksquashfs")
        .arg(&appdir)
        .arg(&image)
        .args(["-comp", "zstd", "-root-owned", "-noappend", "-no-xattrs", "-mkfs-time", "0", "-quiet", "-no-progress"])
        .status()
        .expect("mksquashfs (squashfs-tools)");
    assert!(status.success(), "mksquashfs failed");
    let arch = if triple.starts_with("x86_64") { "amd64" } else { "aarch64" };
    let file = out.join(format!("easy-study_{version}_{arch}.AppImage"));
    let mut bytes = runtime;
    bytes.extend(std::fs::read(&image).unwrap());
    std::fs::write(&file, bytes).unwrap();
    make_executable(&file);
    std::fs::remove_file(&image).unwrap();
    std::fs::remove_dir_all(&appdir).unwrap();
    file
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("sign") {
        return sign(&args);
    }
    if args.first().map(String::as_str) != Some("package") {
        eprintln!("usage: xtask package --bin-dir <dir> --version <v> [--identifier <id>] [--target <triple>] [--types app,dmg,…]");
        std::process::exit(2);
    }
    let bin_dir = PathBuf::from(arg(&args, "--bin-dir").expect("--bin-dir")).canonicalize().expect("--bin-dir");
    let version = arg(&args, "--version").expect("--version");
    let version_for_appimage = version.clone();
    let identifier = arg(&args, "--identifier").unwrap_or_else(|| TRIAL_IDENTIFIER.into());
    let tauri_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri").canonicalize().unwrap();
    let resources = arg(&args, "--resources").map(PathBuf::from).unwrap_or_else(|| tauri_dir.join("../resources")).canonicalize().expect("the resources folder");
    let triple = arg(&args, "--target").unwrap_or_else(|| {
        let arch = std::env::consts::ARCH;
        match std::env::consts::OS {
            "macos" => format!("{arch}-apple-darwin"),
            "windows" => format!("{arch}-pc-windows-msvc"),
            _ => format!("{arch}-unknown-linux-gnu"),
        }
    });
    let linux = triple.contains("linux");
    // Linux keeps the name: it is the package's and /usr/lib/<name> is where paths.rs finds the resources.
    // The trial app's name keeps it apart from the installed app; an e2e build's identifier has folders of its own
    // and keeps the name, so it installs where the Tauri e2e app is.
    let product_name = if identifier == TRIAL_IDENTIFIER && !linux { "easy-study next" } else { "easy-study" };
    let type_list = arg(&args, "--types").unwrap_or_else(|| "app".into());
    let with_appimage = type_list.split(',').any(|t| t == "appimage");
    let types = type_list
        .split(',')
        .filter(|t| *t != "appimage")
        .map(|t| match t {
            "app" => PackageType::MacOsBundle,
            "dmg" => PackageType::Dmg,
            "deb" => PackageType::Deb,
            "rpm" => PackageType::Rpm,
            "nsis" => PackageType::Nsis,
            other => panic!("unknown bundle type {other}"),
        })
        .collect::<Vec<_>>();
    let icon_files: &[&str] = if linux {
        &["32x32.png", "64x64.png", "128x128.png", "256x256.png", "icon.png"]
    } else {
        &["32x32.png", "64x64.png", "128x128.png", "128x128@2x.png", "icon.png", "icon.icns", "icon.ico"]
    };
    let icons = icon_files
        .iter()
        .map(|f| tauri_dir.join("icons").join(f).display().to_string())
        .collect();
    let bundle = BundleSettings {
        identifier: Some(identifier),
        publisher: Some("easy-study".into()),
        icon: Some(icons),
        copyright: Some("easy-study".into()),
        category: Some("Education".parse::<AppCategory>().unwrap()),
        short_description: Some("강의 PDF를 슬라이드별로 LLM 튜터와 함께 공부하는 앱 · Study lecture PDFs with an LLM tutor".into()),
        long_description: Some(
            "easy-study: study lecture PDFs slide by slide with an LLM tutor (Claude Code, Codex, Claude API, OpenAI API). The app runs its own easy-study server on this computer or connects to one on another computer.".into(),
        ),
        resources_map: Some(resources_map(&resources)),
        // The bundler adds "-<triple>" to each name itself (Tauri's externalBin).
        external_bin: linux.then(|| linux_bins(&resources, &triple).iter().map(|b| b.strip_suffix(&format!("-{triple}")).unwrap().to_string()).collect()),
        deb: DebianSettings {
            // The bundled Node.js needs libatomic; the window Vulkan (a GPU driver, else Mesa's lavapipe), xkbcommon
            // and Wayland or X11; the microphone and the player ALSA (PipeWire and PulseAudio provide it).
            depends: strings(&[
                "libatomic1",
                "libvulkan1",
                "libxkbcommon0",
                "libxkbcommon-x11-0",
                "libwayland-client0",
                "libx11-xcb1",
                "libxcb1",
                "libfontconfig1",
                "libfreetype6",
                // The window's fonts: DejaVu Sans Mono is the kit's code font on Linux (with no font it cannot open).
                "fonts-dejavu-core",
                "libasound2t64 | libasound2",
            ]),
            recommends: strings(&["mesa-vulkan-drivers", "fonts-noto-cjk", "fonts-noto-color-emoji", "xdg-utils"]),
            ..Default::default()
        },
        rpm: RpmSettings {
            depends: strings(&[
                "libatomic",
                "vulkan-loader",
                "libxkbcommon",
                "libxkbcommon-x11",
                "libwayland-client",
                "libX11-xcb",
                "libxcb",
                "fontconfig",
                "freetype",
                "dejavu-sans-mono-fonts",
                "alsa-lib",
            ]),
            recommends: strings(&["mesa-vulkan-drivers", "google-noto-sans-cjk-fonts", "xdg-utils"]),
            compression: Some(RpmCompression::None),
            ..Default::default()
        },
        windows: WindowsSettings {
            webview_install_mode: WebviewInstallMode::Skip,
            nsis: Some(NsisSettings {
                languages: strings(&["Korean", "English"]),
                display_language_selector: false,
                ..Default::default()
            }),
            ..Default::default()
        },
        macos: MacOsSettings {
            minimum_system_version: Some("13.5".into()),
            signing_identity: Some("-".into()),
            entitlements: Some(Entitlements::Path(tauri_dir.join("app.entitlements"))),
            info_plist: Some(PlistKind::Path(tauri_dir.join("Info.plist"))),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut builder = SettingsBuilder::new()
        .project_out_directory(&bin_dir)
        .tauri_dir(&tauri_dir)
        .package_settings(PackageSettings {
            product_name: product_name.into(),
            version,
            description: "Study lecture PDFs slide by slide with an LLM tutor".into(),
            homepage: None,
            authors: None,
            default_run: None,
        })
        .bundle_settings(bundle)
        .binaries(vec![BundleBinary::new("easy-study".into(), true)])
        .package_types(types);
    let bundler_types_empty = type_list.split(',').all(|t| t == "appimage");
    builder = builder.target(triple.clone());
    let settings = builder.build().expect("bundle settings");
    // The bundler runs some of its helpers (bundle_dmg.sh) relative to the output folder, as the Tauri CLI does.
    std::env::set_current_dir(&bin_dir).unwrap();
    if !bundler_types_empty {
        // hdiutil (the .dmg) sometimes finds its image busy on the CI's Macs ("Resource busy"): a moment later it works.
        let bundles = (1..=3)
            .find_map(|attempt| match bundle_project(&settings) {
                Ok(bundles) => Some(bundles),
                Err(e) if attempt < 3 && format!("{e:?}").contains("Resource busy") => {
                    eprintln!("bundle: hdiutil was busy (attempt {attempt}), again in 10 s");
                    std::thread::sleep(std::time::Duration::from_secs(10));
                    None
                }
                Err(e) => panic!("bundle: {e:?}"),
            })
            .expect("bundled");
        for bundle in bundles {
            for path in bundle.bundle_paths {
                println!("{:?}: {}", bundle.package_type, path.display());
            }
        }
    }
    if with_appimage {
        assert!(linux, "AppImages are for Linux targets");
        let runtime = PathBuf::from(arg(&args, "--appimage-runtime").expect("--appimage-runtime <file>"));
        let file = appimage(&bin_dir, &resources, &triple, &version_for_appimage, &runtime, &tauri_dir.join("icons"));
        println!("AppImage: {}", file.display());
    }
}
