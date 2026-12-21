use document_processing::contract_profile::{
    deterministic_contract_fields, verify_contract_suggestions,
};
use document_processing::{
    CandidateEvidence, ExtractionError, ExtractionRequest, FieldExtractionProfile,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn request(content_type: &str, text: &str) -> ExtractionRequest {
    let text = text.replace("\r\n", "\n");
    ExtractionRequest {
        tenant_id: Uuid::now_v7(),
        job_id: Uuid::now_v7(),
        profile: FieldExtractionProfile::ContractFieldsV1,
        content_revision: 7,
        content_type: content_type.to_owned(),
        line_count: u32::try_from(text.lines().count()).unwrap_or(u32::MAX),
        character_count: u64::try_from(text.chars().count()).unwrap_or(u64::MAX),
        text,
    }
}

struct Fixture {
    mime: &'static str,
    text: &'static str,
    sha256: &'static str,
    title: &'static str,
    amount: Option<(&'static str, &'static str)>,
    bounds: &'static [(&'static str, u32, u32)],
}

const FIXTURES: [Fixture; 6] = [
    Fixture {
        mime: "text/plain",
        text: include_str!("../../../docs/plans/current/contract-v1-fixtures/txt-valid.txt"),
        sha256: "63dff8e54935690dbafc3c800b1b61a67eed9d8f9b363ca88120c9f92159e870",
        title: "Facility Inspection Agreement",
        amount: Some(("1200.50", "CNY")),
        bounds: &[
            ("amount", 2, 2),
            ("effective_on", 3, 3),
            ("expires_on", 4, 4),
            ("title", 1, 1),
        ],
    },
    Fixture {
        mime: "text/plain",
        text: include_str!("../../../docs/plans/current/contract-v1-fixtures/txt-missing.txt"),
        sha256: "665fc01dcd51e564bf7f543787da1dccd8ae6af4a2aa9cba8802db8eb643ae04",
        title: "Courier Services Agreement",
        amount: None,
        bounds: &[("effective_on", 2, 2), ("title", 1, 1)],
    },
    Fixture {
        mime: "text/markdown",
        text: include_str!("../../../docs/plans/current/contract-v1-fixtures/markdown-valid.md"),
        sha256: "5f65911e0ae3378a9aceeac59fd7b2cb79d1b9aa85edbc6397262199b9c29f8e",
        title: "Equipment Lease Agreement",
        amount: Some(("2400.00", "USD")),
        bounds: &[
            ("amount", 2, 2),
            ("effective_on", 3, 3),
            ("expires_on", 4, 4),
            ("title", 1, 1),
        ],
    },
    Fixture {
        mime: "text/markdown",
        text: include_str!(
            "../../../docs/plans/current/contract-v1-fixtures/markdown-conflicting.md"
        ),
        sha256: "6cb3a463743fb73ddb8a1da5e0ce247f3daad0895fb6cd90e357f83fe451bb44",
        title: "Facility Cleaning Agreement",
        amount: None,
        bounds: &[
            ("effective_on", 4, 4),
            ("expires_on", 5, 5),
            ("title", 1, 1),
        ],
    },
    Fixture {
        mime: "application/json",
        text: include_str!("../../../docs/plans/current/contract-v1-fixtures/json-valid.json"),
        sha256: "6f569e71f8c01b16f93fb44b002d1bb851520c4960acce4163941927abd5690f",
        title: "Maintenance Services Agreement",
        amount: Some(("700.25", "EUR")),
        bounds: &[
            ("amount", 3, 3),
            ("effective_on", 4, 4),
            ("expires_on", 5, 5),
            ("title", 2, 2),
        ],
    },
    Fixture {
        mime: "application/json",
        text: include_str!("../../../docs/plans/current/contract-v1-fixtures/json-missing.json"),
        sha256: "662239895edcc9f8ac995a850da9cae5f8b844d61c99f695d6cc8c27a10b67b1",
        title: "Site Inspection Agreement",
        amount: None,
        bounds: &[("effective_on", 4, 4), ("title", 2, 2)],
    },
];

fn bounds(evidence: &[CandidateEvidence]) -> Vec<(&str, u32, u32)> {
    evidence
        .iter()
        .map(|proof| {
            assert_eq!(proof.source.content_revision, 7);
            (
                proof.field.as_str(),
                proof.source.line_start,
                proof.source.line_end,
            )
        })
        .collect()
}

#[test]
fn extracts_all_six_frozen_samples_with_exact_evidence() -> Result<(), ExtractionError> {
    for sample in FIXTURES {
        let request = request(sample.mime, sample.text);
        assert_eq!(hex::encode(Sha256::digest(&request.text)), sample.sha256);
        let (payload, evidence) = deterministic_contract_fields(&request)?;
        assert_eq!(payload.schema_version, "document.generic.v1");
        assert_eq!(payload.title.as_deref(), Some(sample.title));
        let amount = sample
            .amount
            .map(|(value, currency)| json!({"value": value, "currency": currency}));
        assert_eq!(payload.fields.get("amount"), amount.as_ref());
        assert_eq!(bounds(&evidence), sample.bounds);
    }
    Ok(())
}

#[test]
fn provider_admits_only_matching_values_and_entire_line_spans() -> Result<(), ExtractionError> {
    let request = request(
        "application/json",
        r#"{
  "title": "Fixture",
  "amount": {
    "value": "006.5",
    "currency": "USD"
  },
  "effective_on": "2027-06-30",
  "expires_on": "2027-12-31"
}"#,
    );
    let output = r#"{"fields":[
      {"field":"amount","value":{"value":"6.50","currency":"USD"},"line_start":3,"line_end":6},
      {"field":"title","value":"Fixture","line_start":1,"line_end":2},
      {"field":"effective_on","value":"2027-06-29","line_start":7,"line_end":7},
      {"field":"expires_on","value":"2027-12-31","line_start":8,"line_end":100}
    ]}"#;
    let (payload, evidence) = verify_contract_suggestions(&request, output)?;
    assert_eq!(payload.title, None);
    assert_eq!(payload.fields.len(), 1);
    assert_eq!(
        payload.fields["amount"],
        json!({"value": "6.50", "currency": "USD"})
    );
    assert_eq!(bounds(&evidence), [("amount", 3, 6)]);
    Ok(())
}

#[test]
fn duplicates_malformed_values_and_trailing_data_cannot_supply_evidence(
) -> Result<(), ExtractionError> {
    let text = r#"{
      "title": "Duplicate",
      "title": "Duplicate",
      "amount": {"value": "1.00", "value": "2.00", "currency": "USD"},
      "effective_on": "2027-2-1",
      "expires_on": "2027-02-30"
    }"#;
    let (payload, evidence) = deterministic_contract_fields(&request("application/json", text))?;
    assert!(payload.title.is_none());
    assert!(payload.fields.is_empty());
    assert!(evidence.is_empty());
    let malformed = r#"{"title":"no evidence"} ignored"#;
    assert!(
        deterministic_contract_fields(&request("application/json", malformed))?
            .1
            .is_empty()
    );
    let request = request("text/plain", "Title: Fixture\n");
    let repeated = r#"{"fields":[
      {"field":"title","value":"Fixture","line_start":1,"line_end":1},
      {"field":"title","value":"Fixture","line_start":1,"line_end":1}
    ]}"#;
    assert!(verify_contract_suggestions(&request, repeated)?
        .1
        .is_empty());
    Ok(())
}

#[test]
fn positional_amount_in_source_cannot_be_used_as_evidence() -> Result<(), ExtractionError> {
    let source = request(
        "application/json",
        r#"{"title":"Fixture","amount":["125.00","USD"]}"#,
    );
    let output = r#"{"fields":[
      {"field":"amount","value":{"value":"125","currency":"USD"},"line_start":1,"line_end":1},
      {"field":"title","value":"Fixture","line_start":1,"line_end":1}
    ]}"#;
    for (payload, evidence) in [
        deterministic_contract_fields(&source)?,
        verify_contract_suggestions(&source, output)?,
    ] {
        assert_eq!(payload.title.as_deref(), Some("Fixture"));
        assert!(!payload.fields.contains_key("amount"));
        assert_eq!(bounds(&evidence), [("title", 1, 1)]);
    }
    Ok(())
}

#[test]
fn positional_provider_amount_cannot_be_used_as_evidence() -> Result<(), ExtractionError> {
    let source = request("text/plain", "Title: Fixture\nAmount: USD 125.00");
    let output = r#"{"fields":[
      {"field":"amount","value":["125","USD"],"line_start":2,"line_end":2},
      {"field":"title","value":"Fixture","line_start":1,"line_end":1}
    ]}"#;
    let (payload, evidence) = verify_contract_suggestions(&source, output)?;
    assert_eq!(payload.title.as_deref(), Some("Fixture"));
    assert!(!payload.fields.contains_key("amount"));
    assert_eq!(bounds(&evidence), [("title", 1, 1)]);
    Ok(())
}

#[test]
fn provider_rejects_non_object_envelopes_and_non_string_field_names() {
    let source = request("text/plain", "Title: Fixture");
    for output in [
        r#"[[{"field":"title","value":"Fixture","line_start":1,"line_end":1}]]"#,
        r#"{"fields":[["title","Fixture",1,1]]}"#,
        r#"{"fields":[{"field":{"title":null},"value":"Fixture","line_start":1,"line_end":1}]}"#,
    ] {
        assert!(matches!(
            verify_contract_suggestions(&source, output),
            Err(ExtractionError::AiInvalidResponse)
        ));
    }
}

#[test]
fn leading_utf8_bom_must_not_hide_conflicting_amounts() -> Result<(), ExtractionError> {
    let proposal = r#"{"fields":[{"field":"amount","value":{"value":"90.00","currency":"CNY"},"line_start":3,"line_end":3}]}"#;
    for (mime, text) in [
        (
            "text/plain",
            "\u{feff}Amount: CNY 900\r\nTitle: Pilot\r\nAmount: CNY 90",
        ),
        (
            "text/markdown",
            "\u{feff}- Amount: CNY 900\r\n# Pilot\r\n- Amount: CNY 90",
        ),
    ] {
        let source = request(mime, text);
        let (payload, evidence) = deterministic_contract_fields(&source)?;
        assert_eq!(payload.title.as_deref(), Some("Pilot"));
        assert!(!payload.fields.contains_key("amount"), "{mime}");
        assert_eq!(bounds(&evidence), [("title", 2, 2)]);
        let (payload, evidence) = verify_contract_suggestions(&source, proposal)?;
        assert!(!payload.fields.contains_key("amount"));
        assert!(evidence.is_empty());
    }
    Ok(())
}

#[test]
fn leading_utf8_bom_preserves_source_coordinates_and_text() -> Result<(), ExtractionError> {
    let text = "\u{feff}Title:\r\nAlpha\u{feff}Beta\r\nAmount: CNY 90";
    let artifact =
        document_processing::extract_text_artifact("text/plain", 7, text.as_bytes(), 512)?;
    let mut source = request("text/plain", text);
    source.text = artifact.text;
    source.character_count = artifact.character_count;
    source.line_count = artifact.line_count;
    let proposal = r#"{"fields":[{"field":"title","value":"Alpha\ufeffBeta","line_start":1,"line_end":2},{"field":"amount","value":{"value":"90","currency":"CNY"},"line_start":3,"line_end":3}]}"#;
    let extracted = deterministic_contract_fields(&source)?;
    assert_eq!(extracted.0.title.as_deref(), Some("Alpha\u{feff}Beta"));
    assert_eq!(bounds(&extracted.1), [("amount", 3, 3), ("title", 1, 2)]);
    assert_eq!(verify_contract_suggestions(&source, proposal)?, extracted);
    assert_eq!(source.text, text);
    assert_eq!(
        artifact.content_hash,
        hex::encode(Sha256::digest(text.as_bytes()))
    );
    Ok(())
}

#[test]
fn misplaced_utf8_bom_in_a_label_is_not_a_way_to_choose_an_amount() -> Result<(), ExtractionError> {
    let proposal = r#"{"fields":[{"field":"amount","value":{"value":"90.00","currency":"CNY"},"line_start":3,"line_end":3}]}"#;
    for (mime, hidden) in [
        ("text/plain", "\u{feff}\u{feff}Amount: CNY 900"),
        ("text/plain", " \u{feff}Amount: CNY 900"),
        ("text/plain", "Am\u{feff}ount: CNY 900"),
        ("text/markdown", "- \u{feff}Amount: CNY 900"),
        ("text/markdown", " \u{feff}- Amount: CNY 900"),
    ] {
        let source = request(mime, &format!("{hidden}\nTitle: Pilot\nAmount: CNY 90"));
        let (payload, evidence) = deterministic_contract_fields(&source)?;
        assert!(!payload.fields.contains_key("amount"));
        assert_eq!(bounds(&evidence), [("title", 2, 2)]);
        assert!(verify_contract_suggestions(&source, proposal)?.1.is_empty());
        // Detection is not repair: never admit a malformed label by itself.
        let single = request(mime, hidden);
        assert!(deterministic_contract_fields(&single)?.1.is_empty());
    }
    Ok(())
}

#[test]
fn an_obscured_field_cannot_become_a_title_continuation() -> Result<(), ExtractionError> {
    let source = request(
        "text/plain",
        "Title:\n\u{feff}Amount: CNY 900\nAmount: CNY 90",
    );
    let (payload, evidence) = deterministic_contract_fields(&source)?;
    assert!(payload.title.is_none());
    assert!(evidence.is_empty());
    Ok(())
}
