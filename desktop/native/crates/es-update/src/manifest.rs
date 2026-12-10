//! latest.json, tauri-plugin-updater's "static" format as release-assets.mjs writes it: `{ version, notes, pub_date,
//! platforms: { <key>: { url, signature } } }`. It is not signed: the version is checked against the signature later
//! (signature::check_signed_version), and the notes are shown as plain text only.

use std::collections::BTreeMap;

use semver::Version;
use serde::Deserialize;

use crate::{Error, Problem, plain_notes};

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: Version,
    pub notes: Option<String>,
    pub pub_date: Option<jiff::Timestamp>,
    pub platforms: BTreeMap<String, Platform>,
}

/// One platform's file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Platform {
    pub url: String,
    /// The .sig file's text (base64 of minisign's lines).
    pub signature: String,
}

#[derive(Deserialize)]
struct Raw {
    #[serde(alias = "name")]
    version: String,
    notes: Option<String>,
    pub_date: Option<String>,
    platforms: Option<BTreeMap<String, Platform>>,
}

/// A version as the plugin reads it (a leading "v" is allowed).
pub fn parse_version(text: &str) -> Option<Version> {
    Version::parse(text.trim_start_matches('v')).ok()
}

impl Manifest {
    /// Parses latest.json the way the plugin did: a bad version, date or URL anywhere fails the whole check.
    pub fn parse(bytes: &[u8]) -> Result<Manifest, Error> {
        let bad = |what: String| Error::new(Problem::Other, format!("latest.json: {what}"));
        let raw: Raw = serde_json::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
        let version = parse_version(&raw.version).ok_or_else(|| bad(format!("version {:?}", raw.version)))?;
        let pub_date = match raw.pub_date {
            Some(date) => Some(date.parse::<jiff::Timestamp>().map_err(|e| bad(format!("pub_date {date:?}: {e}")))?),
            None => None,
        };
        // The plugin's other ("dynamic") format, one url and signature for every platform, is never published.
        let platforms = raw.platforms.ok_or_else(|| bad("no platforms".into()))?;
        for (key, p) in &platforms {
            url::Url::parse(&p.url).map_err(|e| bad(format!("{key}: url {:?}: {e}", p.url)))?;
        }
        Ok(Manifest { version, notes: raw.notes, pub_date, platforms })
    }

    /// The first of `keys` latest.json has a file for.
    pub fn pick(&self, keys: &[String]) -> Option<(&str, &Platform)> {
        keys.iter().find_map(|k| self.platforms.get_key_value(k)).map(|(k, p)| (k.as_str(), p))
    }
}

/// A newer version this copy can update to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    /// latest.json's version (without a "v").
    pub version: String,
    /// This build's.
    pub current: String,
    /// Plain text (plain_notes).
    pub notes: Option<String>,
    /// RFC 3339, UTC.
    pub date: Option<String>,
    /// The platform key the file was found under (for the log).
    pub key: String,
    pub url: String,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    /// Nothing newer (or no release at all yet).
    Latest,
    Found(Update),
}

/// What latest.json means for this copy: its file (the first of `keys` it has; the plugin looked it up before it
/// compared versions, so a latest.json without this platform fails even when nothing is newer), then newer only.
pub fn evaluate(manifest: &Manifest, current: &str, keys: &[String]) -> Result<Checked, Error> {
    let this = parse_version(current).ok_or_else(|| Error::new(Problem::Other, format!("this build's version {current:?}")))?;
    let Some((key, platform)) = manifest.pick(keys) else {
        return Err(Error::new(Problem::NoFile, format!("latest.json {} has none of {}", manifest.version, keys.join(", "))));
    };
    if manifest.version <= this {
        return Ok(Checked::Latest);
    }
    Ok(Checked::Found(Update {
        version: manifest.version.to_string(),
        current: current.to_string(),
        notes: manifest.notes.as_deref().and_then(plain_notes),
        date: manifest.pub_date.map(|d| d.to_string()),
        key: key.to_string(),
        url: platform.url.clone(),
        signature: platform.signature.clone(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// latest.json as release-assets.mjs latestJson writes it (every key a release from 0.6.6 on has).
    fn latest_json(version: &str) -> String {
        let base = format!("https://github.com/Wooangha/easy-study-releases/releases/download/v{version}");
        let files = [
            ("darwin-aarch64", format!("easy-study_{version}_aarch64.app.tar.gz")),
            ("darwin-x86_64", format!("easy-study_{version}_x64.app.tar.gz")),
            ("windows-x86_64-nsis", format!("easy-study_{version}_x64-setup.exe")),
            ("windows-x86_64", format!("easy-study_{version}_x64-setup.exe")),
            ("linux-x86_64-appimage", format!("easy-study_{version}_amd64.AppImage")),
            ("linux-aarch64-appimage", format!("easy-study_{version}_aarch64.AppImage")),
            ("linux-x86_64-server", format!("easy-study-server-{version}-linux-x64.tar.gz")),
            ("linux-aarch64-server", format!("easy-study-server-{version}-linux-arm64.tar.gz")),
        ];
        let platforms: serde_json::Map<String, serde_json::Value> = files
            .iter()
            .map(|(key, name)| (key.to_string(), serde_json::json!({ "url": format!("{base}/{name}"), "signature": format!("sig-of-{name}") })))
            .collect();
        serde_json::json!({ "version": version, "notes": " 고친 점\n- 하나 ", "pub_date": "2026-10-05T09:00:00Z", "platforms": platforms })
            .to_string()
    }

    fn keys(list: &[&str]) -> Vec<String> {
        list.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn reads_latest_json() {
        let m = Manifest::parse(latest_json("0.7.0").as_bytes()).unwrap();
        assert_eq!(m.version, Version::new(0, 7, 0));
        assert_eq!(m.platforms.len(), 8);
        assert_eq!(m.pub_date.unwrap().to_string(), "2026-10-05T09:00:00Z");
        // The plugin's spellings: "v1.2.3", `name` for `version`, no notes or date; another offset is read as UTC.
        let m = Manifest::parse(br#"{"name":"v1.2.3","pub_date":"2026-10-05T18:00:00+09:00","platforms":{}}"#).unwrap();
        assert_eq!((m.version.to_string(), m.notes), ("1.2.3".to_string(), None));
        assert_eq!(m.pub_date.unwrap().to_string(), "2026-10-05T09:00:00Z");
        for bad in [
            r#"{"version":"0.7","platforms":{}}"#,
            r#"{"version":"0.7.0","pub_date":"yesterday","platforms":{}}"#,
            r#"{"version":"0.7.0","platforms":{"darwin-aarch64":{"url":"not a url","signature":"x"}}}"#,
            r#"{"version":"0.7.0","platforms":{"darwin-aarch64":{"url":"https://x/y"}}}"#,
            r#"{"version":"0.7.0","url":"https://x/y","signature":"x"}"#,
            r#"<html>"#,
        ] {
            assert_eq!(Manifest::parse(bad.as_bytes()).unwrap_err().problem, Problem::Other, "{bad}");
        }
    }

    #[test]
    fn this_platforms_newer_version() {
        let m = Manifest::parse(latest_json("0.7.0").as_bytes()).unwrap();
        let mac = keys(&["darwin-aarch64-app", "darwin-aarch64"]);
        let Checked::Found(u) = evaluate(&m, "0.6.20", &mac).unwrap() else { panic!("not found") };
        assert_eq!((u.version.as_str(), u.current.as_str(), u.key.as_str()), ("0.7.0", "0.6.20", "darwin-aarch64"));
        assert!(u.url.ends_with("/v0.7.0/easy-study_0.7.0_aarch64.app.tar.gz"));
        assert_eq!(u.signature, "sig-of-easy-study_0.7.0_aarch64.app.tar.gz");
        assert_eq!((u.notes.as_deref(), u.date.as_deref()), (Some("고친 점\n- 하나"), Some("2026-10-05T09:00:00Z")));
        let windows = evaluate(&m, "0.6.20", &keys(&["windows-x86_64-nsis", "windows-x86_64"])).unwrap();
        assert!(matches!(windows, Checked::Found(u) if u.key == "windows-x86_64-nsis" && u.url.ends_with("_x64-setup.exe")));
        let deb = evaluate(&m, "0.6.20", &keys(&["linux-x86_64-appimage"])).unwrap();
        assert!(matches!(deb, Checked::Found(u) if u.url.ends_with("_amd64.AppImage")));
        // Newer only (semver: a prerelease is older than its release).
        assert_eq!(evaluate(&m, "0.7.0", &mac).unwrap(), Checked::Latest);
        assert_eq!(evaluate(&m, "v0.7.1", &mac).unwrap(), Checked::Latest);
        assert!(matches!(evaluate(&m, "0.7.0-e2e.1", &mac).unwrap(), Checked::Found(_)));
        // The server tarballs' keys are never picked; a missing key fails even when nothing is newer (as the plugin).
        assert_eq!(evaluate(&m, "0.6.20", &keys(&["linux-x86_64"])).unwrap_err().problem, Problem::NoFile);
        assert_eq!(evaluate(&m, "0.7.0", &keys(&["linux-riscv64-appimage"])).unwrap_err().problem, Problem::NoFile);
        assert_eq!(evaluate(&m, "dev", &mac).unwrap_err().problem, Problem::Other);
    }
}
