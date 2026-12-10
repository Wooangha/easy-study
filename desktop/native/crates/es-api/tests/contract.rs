//! The client's side of the API contract (DESIGN §30): every answer the server wrote into tests/contract/fixtures
//! (tests/contract.test.ts) is read with the client's types and written back; the JSON must come out the same, so a
//! field the types lack, misname or mistype fails here. A new fixture fails until it is mapped below.

use std::path::{Path, PathBuf};

use es_api::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../tests/contract/fixtures")
}

fn round_trip<T: DeserializeOwned + Serialize>(name: &str, json: &serde_json::Value) {
    let typed: T = serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(&back, json, "{name}: the types do not write back what the server wrote");
}

#[test]
fn every_fixture_reads_and_writes_back_unchanged() {
    let mut names: Vec<String> = std::fs::read_dir(fixtures())
        .expect("tests/contract/fixtures (run tests/contract.test.ts with UPDATE_CONTRACT=1)")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    assert!(!names.is_empty());
    for name in names {
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(fixtures().join(&name)).unwrap()).unwrap();
        match name.trim_end_matches(".json") {
            "health" => round_trip::<HealthResponse>(&name, &json),
            "math" => round_trip::<MathResponse>(&name, &json),
            "error" => round_trip::<ErrorBody>(&name, &json),
            "docs-empty" => round_trip::<Vec<DocMeta>>(&name, &json),
            "annotations-slide" | "annotations-patch" => round_trip::<SlideAnnotations>(&name, &json),
            "annotations-conflict" => round_trip::<SlideAnnotationsConflict>(&name, &json),
            "annotations-summary" => round_trip::<AnnotationSummary>(&name, &json),
            "annotations-tags" => round_trip::<AnnotationTagsResponse>(&name, &json),
            "annotations-removed" => round_trip::<Vec<RemovedSlide>>(&name, &json),
            "annotation-event-slide" => round_trip::<AnnotationEvent>(&name, &json),
            "text-layout" => round_trip::<SlideTextLayout>(&name, &json),
            "text-layout-missing" => round_trip::<TextLayoutMissingResponse>(&name, &json),
            "session-created" | "session" => round_trip::<Session>(&name, &json),
            "sessions" => round_trip::<Vec<SessionSummary>>(&name, &json),
            "chat-prime" | "chat-question" | "chat-aborted" | "chat-failed" | "chat-error-event" => round_trip::<Vec<StreamEvent>>(&name, &json),
            "chat-deck-changed" => round_trip::<DeckChangedResponse>(&name, &json),
            "chat-busy" | "chat-refused" | "session-create-refused" | "session-update-busy" | "attachment-in-use" => round_trip::<ErrorBody>(&name, &json),
            "notes" => round_trip::<NotesResponse>(&name, &json),
            "attachment-image" | "attachment-region" => round_trip::<Attachment>(&name, &json),
            other => panic!("fixture {other}.json has no type here: map it in crates/es-api/tests/contract.rs"),
        }
    }
}
