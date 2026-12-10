//! Minisign signatures as tauri-plugin-updater verified them (desktop/scripts/minisign.mjs has the format). Tauri wraps
//! both texts in one more layer of base64: the public key the app compiles in (tauri.conf.json `pubkey`) and
//! latest.json's `signature` are base64 of minisign's text. `tauri signer sign` (and xtask sign) writes the prehashed
//! "ED" form with the trusted comment `timestamp:<s>\tfile:<name>\tversion:<v>`; the global signature covers that
//! comment, so its `version:` binds the file to latest.json's version and its `file:` to this platform's asset. The
//! file is verified as a stream (the updater files are up to a few hundred MB); the legacy form ("Ed", the file itself
//! signed) cannot be streamed and is refused, as minisign.mjs refuses it before a release is published.

use std::io::Read;
use std::path::Path;

use base64::Engine;
use minisign_verify::{PublicKey, Signature};

use crate::manifest::parse_version;
use crate::{Error, Problem, io_error};

fn base64_text(text: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?;
    String::from_utf8(bytes).ok()
}

/// The tab-separated `key:value` field `key` of a trusted comment.
fn field<'a>(comment: &'a str, key: &str) -> Option<&'a str> {
    comment.split('\t').find_map(|f| f.strip_prefix(key))
}

/// `version:` of a trusted comment (the plugin's signed_version).
pub fn signed_version(comment: &str) -> Option<&str> {
    field(comment, "version:")
}

/// Two spellings of one version ("1.2.3", "v1.2.3"); anything that is not semver compares as text.
fn same_version(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// requireSignedVersion: the signed version must be the one latest.json announced (latest.json is not signed: this
/// is what stops it from pairing a new version number with an older release's file). Only for a comment whose
/// signature has been verified.
pub fn check_signed_version(comment: &str, announced: &str) -> Result<(), Error> {
    match signed_version(comment) {
        None => Err(Error::new(Problem::Signature, "the signature names no version")),
        Some(signed) if same_version(signed, announced) => Ok(()),
        Some(signed) => Err(Error::new(Problem::Signature, format!("signed for {signed}, announced as {announced}"))),
    }
}

/// `file:` and `version:` of a signature's trusted comment (`signature`: latest.json's, base64). Decoded by the
/// verifier's own code: the trusted comment is the third line only, while the first (untrusted) one may say anything,
/// "trusted comment: …" too. Says nothing about whether the signature is valid (verify does).
pub fn signed_file(signature: &str) -> Option<(String, String)> {
    let decoded = Signature::decode(&base64_text(signature)?).ok()?;
    let comment = decoded.trusted_comment();
    Some((field(comment, "file:")?.to_string(), field(comment, "version:")?.to_string()))
}

/// The signature was made for this platform's file of `version` (an x64 app on an arm Mac, an amd64 AppImage on arm
/// Linux would carry a valid signature too).
pub fn signed_for(signature: &str, suffix: &str, version: &str) -> bool {
    signed_file(signature).is_some_and(|(file, signed)| file.ends_with(suffix) && same_version(&signed, version))
}

/// Verifies `data` against latest.json's `signature` with the app's public key (`pubkey`: base64 of the minisign
/// public key text, as in tauri.conf.json), then the signed version (`version`: latest.json's) and the signed file
/// name (it must end with `file_suffix`, kind::expected_file_suffix).
pub fn verify(pubkey: &str, signature: &str, mut data: impl Read, version: &str, file_suffix: &str) -> Result<(), Error> {
    let bad = |what: &str, e: minisign_verify::Error| Error::new(Problem::Signature, format!("{what}: {e}"));
    let key_text = base64_text(pubkey).ok_or_else(|| Error::new(Problem::Signature, "the public key is not base64 text"))?;
    let key = PublicKey::decode(&key_text).map_err(|e| bad("public key", e))?;
    let sig_text = base64_text(signature).ok_or_else(|| Error::new(Problem::Signature, "the signature is not base64 text"))?;
    let sig = Signature::decode(&sig_text).map_err(|e| bad("signature", e))?;
    let mut stream = key.verify_stream(&sig).map_err(|e| bad("signature", e))?;
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = data.read(&mut buf).map_err(|e| io_error("reading the download", e))?;
        if n == 0 {
            break;
        }
        stream.update(&buf[..n]);
    }
    stream.finalize().map_err(|e| bad("the file does not match its signature", e))?;
    // Only now is the trusted comment usable: the global signature verified above covers it.
    check_signed_version(sig.trusted_comment(), version)?;
    if !signed_for(signature, file_suffix, version) {
        return Err(Error::new(Problem::WrongFile, format!("signed for {:?}, not a …{file_suffix} of {version}", signed_file(signature))));
    }
    Ok(())
}

/// verify() over a file.
pub fn verify_file(pubkey: &str, signature: &str, file: &Path, version: &str, file_suffix: &str) -> Result<(), Error> {
    let data = std::fs::File::open(file).map_err(|e| io_error("opening the download", e))?;
    verify(pubkey, signature, std::io::BufReader::new(data), version, file_suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// A throwaway key, made in memory for the test (never a file, never the release key).
    struct TestKey(minisign::KeyPair);

    impl TestKey {
        fn new() -> TestKey {
            TestKey(minisign::KeyPair::generate_unencrypted_keypair().unwrap())
        }

        /// As tauri.conf.json holds it: base64 of the public key's text.
        fn pubkey(&self) -> String {
            b64(self.0.pk.to_box().unwrap().into_string().as_bytes())
        }

        /// As latest.json holds it: base64 of the .sig text (`comment`: the trusted comment).
        fn sign_with(&self, data: &[u8], comment: &str) -> String {
            let sig = minisign::sign(Some(&self.0.pk), &self.0.sk, data, Some(comment), Some("signature from tauri secret key")).unwrap();
            b64(sig.to_string().as_bytes())
        }

        /// As `tauri signer sign --app-version` signs `file` of `version`.
        fn sign(&self, data: &[u8], file: &str, version: &str) -> String {
            self.sign_with(data, &format!("timestamp:1790628524\tfile:{file}\tversion:{version}"))
        }
    }

    /// A .sig in minisign's layout, base64 as in latest.json (the bytes are no real signature: signed_file only
    /// reads). `first`: the whole first line.
    fn signature_with(first: &str, comment: &str) -> String {
        let sig = b64(&[b"ED".as_slice(), &[7; 8], &[1; 64]].concat());
        b64(format!("{first}\n{sig}\ntrusted comment: {comment}\n{}\n", b64(&[2; 64])).as_bytes())
    }

    fn signature(comment: &str) -> String {
        signature_with("untrusted comment: signature from tauri secret key", comment)
    }

    #[test]
    fn the_signed_file_must_be_this_platforms() {
        let sig = signature("timestamp:1790628524\tfile:easy-study_0.5.1_aarch64.app.tar.gz\tversion:0.5.1");
        assert_eq!(signed_file(&sig), Some(("easy-study_0.5.1_aarch64.app.tar.gz".into(), "0.5.1".into())));
        let arm_mac = "_aarch64.app.tar.gz";
        assert!(signed_for(&sig, arm_mac, "0.5.1") && signed_for(&sig, arm_mac, "v0.5.1"));
        assert!(!signed_for(&sig, arm_mac, "0.5.2"));
        assert!(!signed_for(&sig, "_x64.app.tar.gz", "0.5.1"));
        let amd64 = signature("timestamp:1\tfile:easy-study_0.5.1_amd64.AppImage\tversion:0.5.1");
        assert!(signed_for(&amd64, "_amd64.AppImage", "0.5.1") && !signed_for(&amd64, "_aarch64.AppImage", "0.5.1"));
        let setup = signature("timestamp:1\tfile:easy-study_0.5.1_x64-setup.exe\tversion:0.5.1");
        assert!(signed_for(&setup, "_x64-setup.exe", "0.5.1"));
        // No file or version in the comment, or not a signature at all.
        assert!(!signed_for(&signature("timestamp:1\tfile:easy-study_0.5.1_x64-setup.exe"), "_x64-setup.exe", "0.5.1"));
        assert_eq!(signed_file("not base64!"), None);
        // The first line is not covered by the signature (the verifier does not even check its prefix): a tampered
        // latest.json could put a "trusted comment" for another platform's file there. Only the third line counts.
        let x64 = "timestamp:1\tfile:easy-study_0.5.1_x64.app.tar.gz\tversion:0.5.1";
        let forged = signature_with("trusted comment: timestamp:1\tfile:easy-study_0.5.1_aarch64.app.tar.gz\tversion:0.5.1", x64);
        assert_eq!(signed_file(&forged), Some(("easy-study_0.5.1_x64.app.tar.gz".into(), "0.5.1".into())));
        assert!(!signed_for(&forged, arm_mac, "0.5.1") && signed_for(&forged, "_x64.app.tar.gz", "0.5.1"));
        // Not minisign's four lines: nothing is read.
        assert_eq!(signed_file(&b64(format!("trusted comment: {x64}\n").as_bytes())), None);
    }

    #[test]
    fn the_signed_version_is_latest_jsons() {
        // The plugin's own cases.
        let current = "timestamp:1700000000\tfile:app_1.2.3_x64.msi.zip\tversion:1.2.3";
        let legacy = "timestamp:1600000000\tfile:app_1.0.0_x64.msi.zip";
        assert_eq!(signed_version(current), Some("1.2.3"));
        assert_eq!(signed_version(legacy), None);
        // Not a field that merely ends in `version:`.
        assert_eq!(signed_version("timestamp:1\tfile:app-version:2.zip"), None);
        assert!(check_signed_version(current, "1.2.3").is_ok() && check_signed_version(current, "v1.2.3").is_ok());
        // The rollback requireSignedVersion stops: an old file announced as a new version.
        assert_eq!(check_signed_version(current, "9.9.9").unwrap_err().problem, Problem::Signature);
        assert!(check_signed_version(current, "1.2.4").is_err());
        // Always required (the app's config said requireSignedVersion).
        assert_eq!(check_signed_version(legacy, "1.0.0").unwrap_err().problem, Problem::Signature);
        // Not semver: compared as text.
        let dated = "timestamp:1700000000\tfile:app.zip\tversion:2024-01-01";
        assert!(check_signed_version(dated, "2024-01-01").is_ok() && check_signed_version(dated, "2024-01-02").is_err());
    }

    #[test]
    fn verifies_with_the_apps_key() {
        let key = TestKey::new();
        let data = b"the updater file".repeat(50_000);
        let name = "easy-study_0.7.0_aarch64.app.tar.gz";
        let sig = key.sign(&data, name, "0.7.0");
        let ok = |sig: &str, data: &[u8], version: &str, suffix: &str| verify(&key.pubkey(), sig, data, version, suffix);
        ok(&sig, &data, "0.7.0", "_aarch64.app.tar.gz").unwrap();
        ok(&sig, &data, "v0.7.0", "_aarch64.app.tar.gz").unwrap();
        // One byte changed.
        let mut tampered = data.clone();
        tampered[1000] ^= 1;
        assert_eq!(ok(&sig, &tampered, "0.7.0", "_aarch64.app.tar.gz").unwrap_err().problem, Problem::Signature);
        // Another key's signature, or a key that is not the app's.
        let other = TestKey::new();
        assert_eq!(ok(&other.sign(&data, name, "0.7.0"), &data, "0.7.0", "_aarch64.app.tar.gz").unwrap_err().problem, Problem::Signature);
        assert_eq!(verify(&other.pubkey(), &sig, &data[..], "0.7.0", "_aarch64.app.tar.gz").unwrap_err().problem, Problem::Signature);
        // Announced as another version, or signed without one.
        assert_eq!(ok(&sig, &data, "0.7.1", "_aarch64.app.tar.gz").unwrap_err().problem, Problem::Signature);
        let unversioned = key.sign_with(&data, &format!("timestamp:1\tfile:{name}"));
        assert_eq!(ok(&unversioned, &data, "0.7.0", "_aarch64.app.tar.gz").unwrap_err().problem, Problem::Signature);
        // A valid signature of another platform's file.
        assert_eq!(ok(&sig, &data, "0.7.0", "_x64.app.tar.gz").unwrap_err().problem, Problem::WrongFile);
        // Not base64, not minisign, a fake signature in the right layout.
        for bad in ["not base64!".to_string(), b64(b"hello"), signature(&format!("timestamp:1\tfile:{name}\tversion:0.7.0"))] {
            assert_eq!(ok(&bad, &data, "0.7.0", "_aarch64.app.tar.gz").unwrap_err().problem, Problem::Signature);
        }
        assert_eq!(verify("", &sig, &data[..], "0.7.0", "_aarch64.app.tar.gz").unwrap_err().problem, Problem::Signature);
    }

    #[test]
    fn the_release_keys_format_is_read() {
        // tauri.conf.json's pubkey (the release key's public half; public by design): the same decoding as the app's.
        let pubkey = concat!(
            "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDg0MjhCODFBMDNFNThENTMK",
            "UldSVGplVURHcmdvaEpxYjVGSXpWL3NaRG1TVG5TbHVrWWttVXNmb1NtWDBLOG1ic3BsZTJHWnMK"
        );
        let text = base64_text(pubkey).unwrap();
        assert!(text.starts_with("untrusted comment: minisign public key: 8428B81A03E58D53\n"));
        assert!(PublicKey::decode(&text).is_ok());
        // A signature by a throwaway key does not verify with it.
        let key = TestKey::new();
        let sig = key.sign(b"x", "easy-study_0.7.0_amd64.AppImage", "0.7.0");
        assert_eq!(verify(pubkey, &sig, &b"x"[..], "0.7.0", "_amd64.AppImage").unwrap_err().problem, Problem::Signature);
    }
}
