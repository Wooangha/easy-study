// The app's version is the repository's (package.json), as the Tauri app's was (tauri.conf.json "version"); CI may
// set ES_VERSION itself (an e2e build). The identifier comes from ES_IDENTIFIER: without it a build is the trial app
// dev.easystudy.desktop.next (own settings, library and logs), never the installed app's.
// The updater's endpoint and public key are the Tauri app's (desktop/src-tauri/tauri.conf.json plugins.updater), so
// the same releases update both; an e2e build sets ES_UPDATER_ENDPOINT and ES_UPDATER_PUBKEY (a throwaway key, a
// server on 127.0.0.1) at build time, as update-e2e.mjs did with a config overlay: the app has no runtime override.
fn main() {
    println!("cargo:rerun-if-env-changed=ES_VERSION");
    println!("cargo:rerun-if-env-changed=ES_IDENTIFIER");
    println!("cargo:rerun-if-env-changed=ES_UPDATER_ENDPOINT");
    println!("cargo:rerun-if-env-changed=ES_UPDATER_PUBKEY");
    let tauri = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/tauri.conf.json");
    println!("cargo:rerun-if-changed={}", tauri.display());
    let conf: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&tauri).expect("tauri.conf.json")).expect("tauri.conf.json is JSON");
    let updater = &conf["plugins"]["updater"];
    match (std::env::var("ES_UPDATER_ENDPOINT"), std::env::var("ES_UPDATER_PUBKEY")) {
        (Ok(endpoint), Ok(pubkey)) => {
            println!("cargo:rustc-env=ES_UPDATER_ENDPOINT={endpoint}");
            println!("cargo:rustc-env=ES_UPDATER_PUBKEY={pubkey}");
            println!("cargo:rustc-env=ES_UPDATER_CUSTOM=1");
        }
        (Err(_), Err(_)) => {
            let endpoint = updater["endpoints"][0].as_str().expect("plugins.updater.endpoints[0]");
            let pubkey = updater["pubkey"].as_str().expect("plugins.updater.pubkey");
            println!("cargo:rustc-env=ES_UPDATER_ENDPOINT={endpoint}");
            println!("cargo:rustc-env=ES_UPDATER_PUBKEY={pubkey}");
        }
        _ => panic!("ES_UPDATER_ENDPOINT and ES_UPDATER_PUBKEY go together"),
    }
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../package.json");
    println!("cargo:rerun-if-changed={}", package.display());
    if std::env::var_os("ES_VERSION").is_none() {
        let text = std::fs::read_to_string(&package).expect("package.json");
        let json: serde_json::Value = serde_json::from_str(&text).expect("package.json is JSON");
        let version = json["version"].as_str().expect("package.json version");
        println!("cargo:rustc-env=ES_VERSION={version}");
    }
}
