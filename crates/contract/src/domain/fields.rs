use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

use super::ContractError;

/// Accepted currencies for the Contract v1 amount.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Currency {
    Cny,
    Usd,
    Eur,
}

/// Exact decimal amount backed by integer minor units.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Money {
    minor_units: u64,
    currency: Currency,
}

impl Money {
    pub const MAX_MINOR_UNITS: u64 = 99_999_999_999_999;

    pub fn new(minor_units: u64, currency: Currency) -> Result<Self, ContractError> {
        if minor_units > Self::MAX_MINOR_UNITS {
            return Err(ContractError::InvalidAmount);
        }
        Ok(Self {
            minor_units,
            currency,
        })
    }

    /// Parses a plain decimal string without rounding or floating point.
    pub fn parse(value: &str, currency: Currency) -> Result<Self, ContractError> {
        let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
        if whole.is_empty()
            || whole.len() > 12
            || !whole.bytes().all(|byte| byte.is_ascii_digit())
            || (fraction.is_empty() && value.ends_with('.'))
            || fraction.len() > 2
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(ContractError::InvalidAmount);
        }

        let whole = whole
            .parse::<u64>()
            .map_err(|_| ContractError::InvalidAmount)?;
        let fraction = match fraction.as_bytes() {
            [] => 0,
            [tens] => u64::from(tens - b'0') * 10,
            [tens, ones] => u64::from(tens - b'0') * 10 + u64::from(ones - b'0'),
            _ => return Err(ContractError::InvalidAmount),
        };
        Self::new(whole * 100 + fraction, currency)
    }

    pub const fn minor_units(self) -> u64 {
        self.minor_units
    }

    pub const fn currency(self) -> Currency {
        self.currency
    }

    pub fn decimal(self) -> String {
        format!("{}.{:02}", self.minor_units / 100, self.minor_units % 100)
    }
}

/// The complete set of formal v1 fields. Constructed as a unit to check dates.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Fields {
    title: String,
    amount: Option<Money>,
    effective_on: Option<NaiveDate>,
    expires_on: Option<NaiveDate>,
}

impl Fields {
    pub fn new(
        title: impl AsRef<str>,
        amount: Option<Money>,
        effective_on: Option<NaiveDate>,
        expires_on: Option<NaiveDate>,
    ) -> Result<Self, ContractError> {
        let title = title.as_ref().trim();
        if title.is_empty() || title.chars().count() > 200 || title.chars().any(char::is_control) {
            return Err(ContractError::InvalidTitle);
        }

        if [effective_on, expires_on]
            .into_iter()
            .flatten()
            .any(|date| !(1..=9999).contains(&date.year()))
            || matches!((effective_on, expires_on), (Some(start), Some(end)) if start > end)
        {
            return Err(ContractError::InvalidPeriod);
        }

        Ok(Self {
            title: title.to_owned(),
            amount,
            effective_on,
            expires_on,
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub const fn amount(&self) -> Option<Money> {
        self.amount
    }

    pub const fn effective_on(&self) -> Option<NaiveDate> {
        self.effective_on
    }

    pub const fn expires_on(&self) -> Option<NaiveDate> {
        self.expires_on
    }

    pub(crate) fn updated_from(
        &self,
        values: impl IntoIterator<Item = CandidateValue>,
    ) -> Result<Self, ContractError> {
        let mut proposed = self.clone();
        for value in values {
            match value {
                CandidateValue::Title(value) => proposed.title = value,
                CandidateValue::Amount(value) => proposed.amount = Some(value),
                CandidateValue::EffectiveOn(value) => proposed.effective_on = Some(value),
                CandidateValue::ExpiresOn(value) => proposed.expires_on = Some(value),
            }
        }
        Self::new(
            proposed.title,
            proposed.amount,
            proposed.effective_on,
            proposed.expires_on,
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldName {
    Amount,
    EffectiveOn,
    ExpiresOn,
    Title,
}

/// Field values normalized and verified by the candidate owner port.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub enum CandidateValue {
    Title(String),
    Amount(Money),
    EffectiveOn(NaiveDate),
    ExpiresOn(NaiveDate),
}

impl CandidateValue {
    pub const fn name(&self) -> FieldName {
        match self {
            Self::Title(_) => FieldName::Title,
            Self::Amount(_) => FieldName::Amount,
            Self::EffectiveOn(_) => FieldName::EffectiveOn,
            Self::ExpiresOn(_) => FieldName::ExpiresOn,
        }
    }
}
