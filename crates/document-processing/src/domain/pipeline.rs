use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::error::ExtractionError;
use super::{CandidateEvidence, CandidatePayload, ExtractionCandidate, ProcessingJob};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldExtractionProfile {
    #[default]
    DocumentGenericV1,
    ContractFieldsV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextArtifact {
    pub content_revision: i64,
    pub content_hash: String,
    pub byte_count: u64,
    pub line_count: u32,
    pub character_count: u64,
    pub text: String,
}

pub fn extract_text_artifact(
    content_type: &str,
    content_revision: i64,
    bytes: &[u8],
    max_content_bytes: usize,
) -> Result<TextArtifact, ExtractionError> {
    if content_revision <= 0 {
        return Err(ExtractionError::SourceRevisionMismatch);
    }
    if !matches!(
        content_type,
        "text/plain" | "text/markdown" | "application/json"
    ) {
        return Err(ExtractionError::UnsupportedContentType);
    }
    if bytes.len() > max_content_bytes {
        return Err(ExtractionError::ContentTooLarge);
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| ExtractionError::InvalidTextEncoding)?
        .to_string();
    let line_count = if text.is_empty() {
        0
    } else {
        u32::try_from(text.lines().count()).unwrap_or(u32::MAX)
    };
    let character_count = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
    let mut digest = Sha256::new();
    digest.update(bytes);
    Ok(TextArtifact {
        content_revision,
        content_hash: hex::encode(digest.finalize()),
        byte_count: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        line_count,
        character_count,
        text,
    })
}

#[derive(Debug, Clone)]
pub struct ExtractionRequest {
    pub tenant_id: Uuid,
    pub job_id: Uuid,
    pub profile: FieldExtractionProfile,
    pub content_revision: i64,
    pub content_type: String,
    pub text: String,
    pub line_count: u32,
    pub character_count: u64,
}

#[async_trait]
pub trait DocumentFieldExtractor: Send + Sync {
    async fn extract(
        &self,
        request: ExtractionRequest,
    ) -> Result<ExtractionCandidate, ExtractionError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DeterministicLocalExtractor;

#[async_trait]
impl DocumentFieldExtractor for DeterministicLocalExtractor {
    async fn extract(
        &self,
        request: ExtractionRequest,
    ) -> Result<ExtractionCandidate, ExtractionError> {
        if request.profile == FieldExtractionProfile::ContractFieldsV1 {
            let (payload, evidence) =
                super::contract_profile::deterministic_contract_fields(&request)?;
            return ExtractionCandidate::new(
                request.tenant_id,
                request.job_id,
                request.content_revision,
                payload,
                evidence,
                "deterministic-local".to_owned(),
                "none".to_owned(),
                super::contract_profile::CONTRACT_FIELDS_V1.to_owned(),
                request.line_count,
                chrono::Utc::now(),
            );
        }
        let title = request
            .text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string);
        let payload = CandidatePayload {
            schema_version: CandidatePayload::SCHEMA_VERSION.to_string(),
            title: title.clone(),
            document_type: request.content_type.clone(),
            language: None,
            summary: None,
            fields: serde_json::Map::from_iter([
                (
                    "line_count".to_string(),
                    serde_json::Value::from(request.line_count),
                ),
                (
                    "character_count".to_string(),
                    serde_json::Value::from(request.character_count),
                ),
            ])
            .into_iter()
            .collect(),
            warnings: Vec::new(),
        };
        let evidence = title.map(|_| CandidateEvidence {
            field: "title".to_string(),
            source: super::CandidateEvidenceSource {
                content_revision: request.content_revision,
                line_start: request
                    .text
                    .lines()
                    .position(|line| !line.trim().is_empty())
                    .map_or(1, |line| u32::try_from(line + 1).unwrap_or(u32::MAX)),
                line_end: request
                    .text
                    .lines()
                    .position(|line| !line.trim().is_empty())
                    .map_or(1, |line| u32::try_from(line + 1).unwrap_or(u32::MAX)),
            },
        });
        ExtractionCandidate::new(
            request.tenant_id,
            request.job_id,
            request.content_revision,
            payload,
            evidence.into_iter().collect(),
            "deterministic-local".to_string(),
            "none".to_string(),
            "v1".to_string(),
            request.line_count,
            chrono::Utc::now(),
        )
        .map_err(|_| ExtractionError::CandidateValidationFailed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextCheckpoint {
    pub content_hash: String,
    pub content_revision: i64,
    pub byte_count: u64,
    pub line_count: u32,
    pub character_count: u64,
    pub text_artifact_reference: String,
}

impl TextCheckpoint {
    pub fn contract_artifact_key<'a>(
        &'a self,
        job: &ProcessingJob,
    ) -> Result<&'a str, ExtractionError> {
        let expected = format!(
            "tenants/{}/processing-jobs/{}/artifacts/text/{}.txt",
            job.tenant_id(),
            job.id(),
            self.content_hash,
        );
        if self.content_hash.len() != 64
            || !self
                .content_hash
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || self.content_revision != job.document_content_revision()
            || self.text_artifact_reference != expected
        {
            return Err(ExtractionError::SourceRevisionMismatch);
        }
        Ok(&self.text_artifact_reference)
    }

    pub fn verified_contract_text(
        &self,
        job: &ProcessingJob,
        bytes: &[u8],
        max_content_bytes: usize,
    ) -> Result<TextArtifact, ExtractionError> {
        let media_type = job
            .contract_media_type()
            .ok_or(ExtractionError::SourceRevisionMismatch)?;
        let text = extract_text_artifact(
            media_type.as_str(),
            job.document_content_revision(),
            bytes,
            max_content_bytes,
        )?;
        if text.content_hash != self.content_hash
            || text.line_count != self.line_count
            || text.byte_count != self.byte_count
            || text.character_count != self.character_count
        {
            return Err(ExtractionError::SourceRevisionMismatch);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deterministic_extractor_is_truthful_and_evidence_bounded() {
        let result = DeterministicLocalExtractor
            .extract(ExtractionRequest {
                tenant_id: Uuid::now_v7(),
                job_id: Uuid::now_v7(),
                profile: FieldExtractionProfile::DocumentGenericV1,
                content_revision: 1,
                content_type: "text/plain".to_string(),
                text: "Title\nsecond".to_string(),
                line_count: 2,
                character_count: 12,
            })
            .await;
        assert!(result.is_ok());
        let Ok(candidate) = result else {
            unreachable!()
        };
        assert_eq!(candidate.payload.title.as_deref(), Some("Title"));
        assert!(candidate.payload.summary.is_none());
        assert_eq!(candidate.evidence[0].source.line_start, 1);
    }

    #[test]
    fn source_reader_supports_only_declared_text_types_and_strict_utf8() {
        let artifact = extract_text_artifact("text/markdown", 1, b"# Title\n", 100);
        assert!(artifact.is_ok());
        assert!(matches!(
            extract_text_artifact("application/pdf", 1, b"%PDF", 100),
            Err(ExtractionError::UnsupportedContentType)
        ));
        assert!(matches!(
            extract_text_artifact("text/plain", 1, &[0xff], 100),
            Err(ExtractionError::InvalidTextEncoding)
        ));
    }
}
