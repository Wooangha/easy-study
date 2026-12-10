// The app's version is the repository's (package.json), as the Tauri app's was (tauri.conf.json "version"); CI may
// set ES_VERSION itself (an e2e build). The identifier comes from ES_IDENTIFIER: without it a build is the trial app
// dev.easystudy.desktop.next (own settings, library and logs), never the installed app's.
fn main() {
    println!("cargo:rerun-if-env-changed=ES_VERSION");
    println!("cargo:rerun-if-env-changed=ES_IDENTIFIER");
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../package.json");
    println!("cargo:rerun-if-changed={}", package.display());
    if std::env::var_os("ES_VERSION").is_none() {
        let text = std::fs::read_to_string(&package).expect("package.json");
        let json: serde_json::Value = serde_json::from_str(&text).expect("package.json is JSON");
        let version = json["version"].as_str().expect("package.json version");
        println!("cargo:rustc-env=ES_VERSION={version}");
    }
}
