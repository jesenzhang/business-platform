//! Evidence validation for the managed Contract v1 extraction profile.

use std::collections::{btree_map::Entry, BTreeMap};

use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};

use super::{
    CandidateEvidence, CandidateEvidenceSource, CandidatePayload, ExtractionError,
    ExtractionRequest,
};

pub const CONTRACT_FIELDS_V1: &str = "contract.fields.v1";
const MAX_MODEL_OUTPUT_BYTES: usize = 256 * 1024;

/// Source formats that the Contract profile can verify against exact lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContractMediaType {
    PlainText,
    Markdown,
    Json,
}

impl ContractMediaType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PlainText => "text/plain",
            Self::Markdown => "text/markdown",
            Self::Json => "application/json",
        }
    }
}

impl TryFrom<&str> for ContractMediaType {
    type Error = ExtractionError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "text/plain" => Ok(Self::PlainText),
            "text/markdown" => Ok(Self::Markdown),
            "application/json" => Ok(Self::Json),
            _ => Err(ExtractionError::UnsupportedContentType),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Field {
    Amount,
    EffectiveOn,
    ExpiresOn,
    Title,
}

impl Field {
    fn key(self) -> &'static str {
        match self {
            Self::Amount => "amount",
            Self::EffectiveOn => "effective_on",
            Self::ExpiresOn => "expires_on",
            Self::Title => "title",
        }
    }

    fn from_json_key(key: &str) -> Option<Self> {
        match key {
            "amount" => Some(Self::Amount),
            "effective_on" => Some(Self::EffectiveOn),
            "expires_on" => Some(Self::ExpiresOn),
            "title" => Some(Self::Title),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq)]
struct Observation {
    value: Value,
    start: u32,
    end: u32,
}

type Observations = BTreeMap<Field, Option<Observation>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Amount {
    value: String,
    currency: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SuggestionBatch<'a> {
    #[serde(borrow)]
    fields: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suggestion<'a> {
    field: String,
    #[serde(borrow)]
    value: &'a RawValue,
    line_start: u32,
    line_end: u32,
}

// Serde structs also accept positional sequences. Only named members can
// establish evidence; deserialize from the original JSON to retain duplicates.
fn json_object<'a, T: Deserialize<'a>>(text: &'a str) -> Option<T> {
    if !text.trim_start_matches(json_space).starts_with('{') {
        return None;
    }
    serde_json::from_str(text).ok()
}

/// Build the deterministic candidate from unambiguous source values only.
pub fn deterministic_contract_fields(
    request: &ExtractionRequest,
) -> Result<(CandidatePayload, Vec<CandidateEvidence>), ExtractionError> {
    let source = read_source(request)?;
    Ok(payload_and_evidence(request, source))
}

/// Admit a provider proposal only when its field, normalized value and entire
/// evidence span match the authoritative text artifact.
pub fn verify_contract_suggestions(
    request: &ExtractionRequest,
    model_output: &str,
) -> Result<(CandidatePayload, Vec<CandidateEvidence>), ExtractionError> {
    if model_output.len() > MAX_MODEL_OUTPUT_BYTES {
        return Err(ExtractionError::AiInvalidResponse);
    }
    let batch: SuggestionBatch<'_> =
        json_object(model_output).ok_or(ExtractionError::AiInvalidResponse)?;
    let source = read_source(request)?;
    let mut verified = Observations::new();
    for entry in batch.fields {
        let suggestion: Suggestion<'_> =
            json_object(entry.get()).ok_or(ExtractionError::AiInvalidResponse)?;
        let field =
            Field::from_json_key(&suggestion.field).ok_or(ExtractionError::AiInvalidResponse)?;
        let proposed = normalize_json(field, suggestion.value).map(|value| Observation {
            value,
            start: suggestion.line_start,
            end: suggestion.line_end,
        });
        let accepted = proposed.filter(|value| {
            value.start > 0
                && value.end >= value.start
                && value.end <= request.line_count
                && source.get(&field).and_then(Option::as_ref) == Some(value)
        });
        record(&mut verified, field, accepted);
    }
    Ok(payload_and_evidence(request, verified))
}

fn read_source(request: &ExtractionRequest) -> Result<Observations, ExtractionError> {
    match ContractMediaType::try_from(request.content_type.as_str())? {
        ContractMediaType::PlainText => Ok(text_fields(&request.text, false)),
        ContractMediaType::Markdown => Ok(text_fields(&request.text, true)),
        ContractMediaType::Json => Ok(json_fields(&request.text).unwrap_or_default()),
    }
}

fn record(observations: &mut Observations, field: Field, value: Option<Observation>) {
    match observations.entry(field) {
        Entry::Vacant(entry) => {
            entry.insert(value);
        }
        Entry::Occupied(mut entry) => {
            // A repeated field is ambiguous even if one occurrence is invalid.
            entry.insert(None);
        }
    }
}

fn payload_and_evidence(
    request: &ExtractionRequest,
    observations: Observations,
) -> (CandidatePayload, Vec<CandidateEvidence>) {
    let mut payload = CandidatePayload {
        schema_version: CandidatePayload::SCHEMA_VERSION.to_owned(),
        title: None,
        document_type: request.content_type.clone(),
        language: None,
        summary: None,
        fields: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let mut evidence = Vec::new();
    for (field, observation) in observations {
        let Some(observation) = observation else {
            continue;
        };
        if observation.end > request.line_count {
            continue;
        }
        let key = field.key();
        if field == Field::Title {
            payload.title = observation.value.as_str().map(ToOwned::to_owned);
        } else {
            payload.fields.insert(key.to_owned(), observation.value);
        }
        evidence.push(CandidateEvidence {
            field: key.to_owned(),
            source: CandidateEvidenceSource {
                content_revision: request.content_revision,
                line_start: observation.start,
                line_end: observation.end,
            },
        });
    }
    (payload, evidence)
}

fn text_fields(text: &str, markdown: bool) -> Observations {
    let mut observations = Observations::new();
    // A UTF-8 signature belongs to the file, not its first field. Keep the
    // original artifact and all line coordinates intact.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        let Some((field, raw)) = text_member(line, markdown) else {
            continue;
        };
        let Some(raw) = raw else {
            record(&mut observations, field, None);
            continue;
        };
        let start = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let (raw, end) = if raw.is_empty()
            && lines.peek().is_some_and(|(_, next)| {
                !next.trim().is_empty() && text_member(next, markdown).is_none()
            }) {
            let next = lines.next().map_or("", |(_, next)| next.trim());
            (next, start.saturating_add(1))
        } else {
            (raw, start)
        };
        let value = normalize_text(field, raw).map(|value| Observation { value, start, end });
        record(&mut observations, field, value);
    }
    observations
}

// A malformed label still competes with other occurrences and cannot be
// consumed as a continuation. Never derive a value from repaired text.
fn text_member(line: &str, markdown: bool) -> Option<(Field, Option<&str>)> {
    if let Some((field, raw)) = parse_text_member(line, markdown) {
        return Some((field, Some(raw)));
    }
    if !line.contains('\u{feff}') {
        return None;
    }
    parse_text_member(&line.replace('\u{feff}', ""), markdown).map(|(field, _)| (field, None))
}

fn parse_text_member(line: &str, markdown: bool) -> Option<(Field, &str)> {
    let line = line.trim();
    if markdown {
        if let Some(heading) = line.strip_prefix("# ") {
            return Some((Field::Title, heading.trim()));
        }
    }
    let line = if markdown {
        line.strip_prefix("- ").unwrap_or(line)
    } else {
        line
    };
    let (label, value) = line.split_once(':')?;
    let field = match label.trim().to_ascii_lowercase().as_str() {
        "title" => Field::Title,
        "amount" => Field::Amount,
        "effective on" | "effective_on" => Field::EffectiveOn,
        "expires on" | "expires_on" => Field::ExpiresOn,
        _ => return None,
    };
    Some((field, value.trim()))
}

fn normalize_text(field: Field, raw: &str) -> Option<Value> {
    match field {
        Field::Title => normalize_title(raw),
        Field::Amount => {
            let (currency, value) = raw.split_once(char::is_whitespace)?;
            normalize_amount(value.trim(), currency)
        }
        Field::EffectiveOn | Field::ExpiresOn => normalize_date(raw),
    }
}

fn json_fields(text: &str) -> Option<Observations> {
    let start = text.trim_start_matches(json_space);
    let mut remaining = start.strip_prefix('{')?;
    let mut line = next_line(1, text, remaining);
    let mut observations = Observations::new();
    if remaining.trim_matches(json_space) == "}" {
        return Some(observations);
    }
    loop {
        let member = remaining.trim_start_matches(json_space);
        let member_start = next_line(line, remaining, member);
        let (key, after_key) = take_json::<String>(member)?;
        let value_start = after_key.trim_start_matches(json_space).strip_prefix(':')?;
        let (raw, after_value) = take_json::<&RawValue>(value_start)?;
        if let Some(field) = Field::from_json_key(&key) {
            let value = normalize_json(field, raw).map(|value| Observation {
                value,
                start: member_start,
                end: next_line(line, remaining, after_value),
            });
            record(&mut observations, field, value);
        }
        let delimiter = after_value.trim_start_matches(json_space);
        if let Some(trailing) = delimiter.strip_prefix('}') {
            return trailing
                .trim_matches(json_space)
                .is_empty()
                .then_some(observations);
        }
        let after_comma = delimiter.strip_prefix(',')?;
        line = next_line(line, remaining, after_comma);
        remaining = after_comma;
    }
}

fn take_json<'a, T: Deserialize<'a>>(text: &'a str) -> Option<(T, &'a str)> {
    let mut stream = serde_json::Deserializer::from_str(text).into_iter::<T>();
    let value = stream.next()?.ok()?;
    Some((value, &text[stream.byte_offset()..]))
}

fn json_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r')
}

fn next_line(from: u32, start: &str, rest: &str) -> u32 {
    start.as_bytes()[..start.len() - rest.len()]
        .split(|byte| *byte == b'\n')
        .skip(1)
        .fold(from, |line, _| line.saturating_add(1))
}

fn normalize_json(field: Field, raw: &RawValue) -> Option<Value> {
    match field {
        Field::Amount => {
            let amount: Amount = json_object(raw.get())?;
            normalize_amount(&amount.value, &amount.currency)
        }
        Field::Title => normalize_title(&serde_json::from_str::<String>(raw.get()).ok()?),
        Field::EffectiveOn | Field::ExpiresOn => {
            normalize_date(&serde_json::from_str::<String>(raw.get()).ok()?)
        }
    }
}

fn normalize_title(value: &str) -> Option<Value> {
    let value = value.trim();
    (!value.is_empty() && value.chars().count() <= 200 && !value.chars().any(char::is_control))
        .then(|| Value::from(value))
}

fn normalize_amount(value: &str, currency: &str) -> Option<Value> {
    if !matches!(currency, "CNY" | "USD" | "EUR") {
        return None;
    }
    let (whole, fractional) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || whole.len() > 12
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || fractional.len() > 2
        || !fractional.bytes().all(|byte| byte.is_ascii_digit())
        || value.ends_with('.')
    {
        return None;
    }
    let whole = whole.parse::<u64>().ok()?;
    Some(json!({"value": format!("{whole}.{fractional:0<2}"), "currency": currency}))
}

fn normalize_date(value: &str) -> Option<Value> {
    if value.len() != 10 || value.starts_with("0000") {
        return None;
    }
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    (date.format("%Y-%m-%d").to_string() == value).then(|| Value::from(value))
}
