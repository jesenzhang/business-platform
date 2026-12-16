use super::*;
use chrono::NaiveDate;
use uuid::Uuid;

fn id<T: TryFrom<Uuid, Error = ContractError>>(value: u128) -> Result<T, ContractError> {
    T::try_from(Uuid::from_u128(value))
}

fn now() -> DateTime<Utc> {
    DateTime::UNIX_EPOCH
}

fn fields(title: &str) -> Result<Fields, ContractError> {
    Fields::new(title, None, None, None)
}

#[test]
fn typed_identifiers_reject_missing_identity() {
    assert_eq!(
        ContractId::new(Uuid::nil()),
        Err(ContractError::InvalidIdentity)
    );
    assert_eq!(
        TenantId::new(Uuid::nil()),
        Err(ContractError::InvalidIdentity)
    );
    assert_eq!(
        ReviewId::new(Uuid::nil()),
        Err(ContractError::InvalidIdentity)
    );
}

fn source() -> Result<DocumentRevisionRef, ContractError> {
    DocumentRevisionRef::new(id(7)?, id(8)?, 2, [7; 32])
}

fn patch(source: DocumentRevisionRef) -> Result<CandidatePatch, ContractError> {
    let candidate = CandidateRef::new(id(20)?, id(21)?, 1)?;
    let review = AcceptedReview::new(candidate, source, id(22)?, id(23)?);
    let evidence = EvidenceRef::new(FieldName::Title, source.revision_id(), 1, 1)?;
    CandidatePatch::new(
        CandidateProvenance::new(review, vec![evidence])?,
        vec![CandidateValue::Title("Accepted title".to_owned())],
    )
}

#[test]
fn normalized_fields_enforce_title_period_and_exact_decimal() -> Result<(), ContractError> {
    let start = NaiveDate::from_ymd_opt(2027, 1, 1);
    let end = NaiveDate::from_ymd_opt(2027, 1, 31);
    let price = Money::parse("1200.5", Currency::Cny)?;
    let fields = Fields::new("  Contract title  ", Some(price), start, end)?;
    assert_eq!(fields.title(), "Contract title");
    assert_eq!(price.decimal(), "1200.50");
    assert_eq!(price.minor_units(), 120_050);
    assert_eq!(
        Money::parse("999999999999.99", Currency::Usd)?.minor_units(),
        Money::MAX_MINOR_UNITS
    );
    for input in [
        "-2",
        "+2",
        "4e2",
        ".02",
        "2.",
        "4.003",
        "1000000000000.01",
        "１２",
    ] {
        assert_eq!(
            Money::parse(input, Currency::Eur),
            Err(ContractError::InvalidAmount)
        );
    }
    assert_eq!(
        Fields::new("x", None, end, start),
        Err(ContractError::InvalidPeriod)
    );
    assert_eq!(
        Fields::new("x\0", None, None, None),
        Err(ContractError::InvalidTitle)
    );
    assert_eq!(
        Fields::new("a".repeat(201), None, None, None),
        Err(ContractError::InvalidTitle)
    );
    Ok(())
}

#[test]
fn linked_revisions_and_candidate_updates_preserve_history() -> Result<(), ContractError> {
    let actor = id(5)?;
    let source = source()?;
    let mut contract = Contract::create(id(1)?, id(2)?, id(3)?, fields("Draft")?, actor, now())?;
    let first_version = contract.current().clone();
    assert_eq!(
        contract.sign(1, 1, source, actor, now()),
        Err(ContractError::ContentRevisionMismatch)
    );
    contract.link(1, source)?;
    assert_eq!(contract.aggregate_version(), 2);
    assert_eq!(contract.current(), &first_version);
    assert_eq!(
        contract.sign(2, 1, source, actor, now()),
        Err(ContractError::ContentRevisionMismatch)
    );
    let other = DocumentRevisionRef::new(source.document_id(), id(9)?, 3, [8; 32])?;
    assert_eq!(
        contract.apply_candidate(2, patch(other)?, actor, now()),
        Err(ContractError::ContentRevisionMismatch)
    );
    assert_eq!(
        contract.apply_candidate(1, patch(source)?, actor, now()),
        Err(ContractError::VersionConflict)
    );

    contract.apply_candidate(2, patch(source)?, actor, now())?;
    assert_eq!(contract.current().number(), 2);
    assert_eq!(contract.current().source(), Some(source));
    assert_eq!(contract.current().fields().title(), "Accepted title");
    assert_eq!(first_version.fields().title(), "Draft");
    assert_eq!(first_version.source(), None);
    assert_eq!(
        contract.apply_candidate(3, patch(source)?, actor, now()),
        Err(ContractError::NoChange)
    );
    Ok(())
}

#[test]
fn sign_freezes_the_exact_sealed_version_and_fields() -> Result<(), ContractError> {
    let actor = id(5)?;
    let source = source()?;
    let mut contract = Contract::create(id(1)?, id(2)?, id(3)?, fields("Draft")?, actor, now())?;
    contract.link(1, source)?;
    contract.update_draft(2, fields("Reviewed")?, actor, now())?;
    assert_eq!(
        contract.sign(3, 1, source, actor, now()),
        Err(ContractError::VersionConflict)
    );
    let frozen = contract.current().clone();
    contract.sign(3, 2, source, actor, now())?;
    assert_eq!(contract.status(), ContractStatus::Signed);
    assert_eq!(contract.current(), &frozen);
    assert_eq!(contract.aggregate_version(), 4);
    assert_eq!(
        contract.signature().map(|record| record.version_no),
        Some(2)
    );
    assert_eq!(
        contract.sign(4, 2, source, actor, now()),
        Err(ContractError::SignedVersionImmutable)
    );
    assert_eq!(
        contract.link(4, source),
        Err(ContractError::SignedVersionImmutable)
    );
    assert_eq!(
        contract.update_draft(4, fields("Changed")?, actor, now()),
        Err(ContractError::SignedVersionImmutable)
    );
    assert_eq!(
        contract.apply_candidate(4, patch(source)?, actor, now()),
        Err(ContractError::SignedVersionImmutable)
    );
    assert_eq!(contract.current(), &frozen);
    Ok(())
}

#[test]
fn rejects_misbound_evidence_and_corrupt_historical_source() -> Result<(), ContractError> {
    let source = source()?;
    let patch = patch(source)?;
    let accepted = patch.provenance().review();
    assert_eq!(
        CandidateProvenance::new(
            accepted,
            vec![EvidenceRef::new(FieldName::Title, id(9)?, 1, 1)?]
        ),
        Err(ContractError::EvidenceMissing),
    );
    assert_eq!(
        CandidatePatch::new(patch.provenance().clone(), Vec::new()),
        Err(ContractError::EvidenceMissing),
    );
    let state = VersionState {
        number: 2,
        fields: fields("Invalid")?,
        source: None,
        candidate: Some(patch.provenance().clone()),
        recorded_at: now(),
        recorded_by: id(1)?,
    };
    assert_eq!(
        ContractVersion::rehydrate(state),
        Err(ContractError::InvalidHistory)
    );
    Ok(())
}

#[test]
fn matching_values_bind_source_only_via_draft_save() -> Result<(), ContractError> {
    let actor = id(5)?;
    let source = source()?;
    let mut contract = Contract::create(
        id(1)?,
        id(2)?,
        id(3)?,
        fields("Accepted title")?,
        actor,
        now(),
    )?;
    contract.link(1, source)?;
    let linked = contract.clone();
    assert_eq!(
        contract.apply_candidate(2, patch(source)?, actor, now()),
        Err(ContractError::NoChange)
    );
    assert_eq!(contract, linked);
    assert_eq!(
        contract.sign(2, 1, source, actor, now()),
        Err(ContractError::ContentRevisionMismatch)
    );

    contract.update_draft(2, fields("Accepted title")?, actor, now())?;
    assert_eq!(contract.current().number(), 2);
    assert_eq!(contract.current().source(), Some(source));
    assert!(contract.current().candidate().is_none());
    assert_eq!(
        contract.update_draft(3, fields("Accepted title")?, actor, now()),
        Err(ContractError::NoChange)
    );
    contract.sign(3, 2, source, actor, now())?;
    Ok(())
}
