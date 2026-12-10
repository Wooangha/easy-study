// Packaging for the native app with the Tauri CLI's own bundler (tauri-bundler as a library), so the bundles keep the
// layout, names and installer behaviour of the Tauri builds they update.
//   cargo run -p xtask -- package --bin-dir <dir with easy-study[.exe]> --version <v> [--identifier <id>]
//                                 [--target <triple>] [--types app,dmg]
// The bundles land in <bin-dir>/bundle/<kind>/.
use std::path::PathBuf;

use tauri_bundler::{
    AppCategory, BundleBinary, BundleSettings, Entitlements, MacOsSettings, PackageSettings, PackageType, PlistKind,
    SettingsBuilder, bundle_project,
};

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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("sign") {
        return sign(&args);
    }
    if args.first().map(String::as_str) != Some("package") {
        eprintln!("usage: xtask package --bin-dir <dir> --version <v> [--identifier <id>] [--target <triple>] [--types app,dmg]");
        std::process::exit(2);
    }
    let bin_dir = PathBuf::from(arg(&args, "--bin-dir").expect("--bin-dir")).canonicalize().expect("--bin-dir");
    let version = arg(&args, "--version").expect("--version");
    let identifier = arg(&args, "--identifier").unwrap_or_else(|| "dev.easystudy.desktop".into());
    let tauri_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri").canonicalize().unwrap();
    let types = arg(&args, "--types")
        .unwrap_or_else(|| "app".into())
        .split(',')
        .map(|t| match t {
            "app" => PackageType::MacOsBundle,
            "dmg" => PackageType::Dmg,
            "deb" => PackageType::Deb,
            "rpm" => PackageType::Rpm,
            "nsis" => PackageType::Nsis,
            other => panic!("unknown bundle type {other}"),
        })
        .collect::<Vec<_>>();
    let icons = ["32x32.png", "64x64.png", "128x128.png", "128x128@2x.png", "icon.png", "icon.icns", "icon.ico"]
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
            product_name: "easy-study".into(),
            version,
            description: "Study lecture PDFs slide by slide with an LLM tutor".into(),
            homepage: None,
            authors: None,
            default_run: None,
        })
        .bundle_settings(bundle)
        .binaries(vec![BundleBinary::new("easy-study".into(), true)])
        .package_types(types);
    if let Some(target) = arg(&args, "--target") {
        builder = builder.target(target);
    }
    let settings = builder.build().expect("bundle settings");
    // The bundler runs some of its helpers (bundle_dmg.sh) relative to the output folder, as the Tauri CLI does.
    std::env::set_current_dir(&bin_dir).unwrap();
    for bundle in bundle_project(&settings).expect("bundle") {
        for path in bundle.bundle_paths {
            println!("{:?}: {}", bundle.package_type, path.display());
        }
    }
}
