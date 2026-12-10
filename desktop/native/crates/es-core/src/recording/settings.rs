//! The recording settings of this device (web/src/lib/recording/settings.ts; DESIGN §22): which speech-recognition
//! model, which lecture language, and whether a live recording is transcribed while it runs. Used for new live
//! recordings and uploads. The app stores the value (`storageKeys.recordingSettings`); here is what it means.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::types::RecordingLanguage;

/// The settings as used (RecordingSettings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingSettings {
    /// The whisper model id; None = the server's recommended model.
    pub model: Option<String>,
    pub language: RecordingLanguage,
    pub live_transcribe: bool,
}

/// What this device stored (StoredRecordingSettings): `language: None` = never chosen, so it follows the UI language
/// when read. Serialized as the web client stores it: `{"model":null,"language":null,"liveTranscribe":true}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredRecordingSettings {
    pub model: Option<String>,
    pub language: Option<RecordingLanguage>,
    pub live_transcribe: bool,
}

impl Default for StoredRecordingSettings {
    fn default() -> Self {
        StoredRecordingSettings { model: None, language: None, live_transcribe: true }
    }
}

/// A change of the settings (setRecordingSettings' patch): only a language chosen here is stored (otherwise it keeps
/// following the UI).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsPatch {
    pub model: Option<Option<String>>,
    pub language: Option<RecordingLanguage>,
    pub live_transcribe: Option<bool>,
}

impl StoredRecordingSettings {
    /// The stored value with every field checked (parseStored): a model id of 1–100 UTF-16 units, one of the three
    /// languages, a boolean; anything else falls back to the default.
    pub fn parse(value: &Value) -> Self {
        let model = value.get("model").and_then(Value::as_str).filter(|m| {
            let n = m.encode_utf16().count();
            n > 0 && n <= 100
        });
        let language = match value.get("language").and_then(Value::as_str) {
            Some("ko") => Some(RecordingLanguage::Ko),
            Some("en") => Some(RecordingLanguage::En),
            Some("auto") => Some(RecordingLanguage::Auto),
            _ => None,
        };
        let live_transcribe = value.get("liveTranscribe").and_then(Value::as_bool).unwrap_or(true);
        StoredRecordingSettings { model: model.map(str::to_string), language, live_transcribe }
    }

    /// The settings in use with the UI language `ui_lang` ("ko" / "en": es_i18n Lang::id) (getRecordingSettings).
    pub fn resolve(&self, ui_lang: &str) -> RecordingSettings {
        RecordingSettings {
            model: self.model.clone(),
            language: self.language.unwrap_or_else(|| default_recording_language(ui_lang)),
            live_transcribe: self.live_transcribe,
        }
    }

    /// The stored settings after a change (setRecordingSettings).
    pub fn apply(&self, patch: &SettingsPatch) -> Self {
        StoredRecordingSettings {
            model: patch.model.clone().unwrap_or_else(|| self.model.clone()),
            language: patch.language.or(self.language),
            live_transcribe: patch.live_transcribe.unwrap_or(self.live_transcribe),
        }
    }

    /// As stored (JSON).
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// The lecture language when none was chosen on this device: a Korean UI records Korean lectures, an English UI
/// English ones (defaultRecordingLanguage; `ui_lang`: "ko" / "en", anything else English).
pub fn default_recording_language(ui_lang: &str) -> RecordingLanguage {
    if ui_lang == "ko" { RecordingLanguage::Ko } else { RecordingLanguage::En }
}

/// Stored settings with every field checked, a missing language the UI's (parseRecordingSettings).
pub fn parse_recording_settings(value: &Value, ui_lang: &str) -> RecordingSettings {
    StoredRecordingSettings::parse(value).resolve(ui_lang)
}

/// The one-time notice about the professor's / school's recording rules was confirmed on this device
/// (hasRecordingConsent: the stored value is `true`, anything else is not).
pub fn has_recording_consent(stored: &Value) -> bool {
    stored.as_bool() == Some(true)
}
