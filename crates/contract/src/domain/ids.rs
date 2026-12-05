use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::ContractError;

macro_rules! entity_id {
    ($name:ident) => {
        #[derive(
            Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize,
        )]
        #[serde(try_from = "Uuid")]
        pub struct $name(Uuid);

        impl $name {
            pub fn new(value: Uuid) -> Result<Self, ContractError> {
                if value.is_nil() {
                    return Err(ContractError::InvalidIdentity);
                }
                Ok(Self(value))
            }

            pub const fn get(self) -> Uuid {
                self.0
            }
        }

        impl TryFrom<Uuid> for $name {
            type Error = ContractError;

            fn try_from(value: Uuid) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }
    };
}

entity_id!(ContractId);
entity_id!(TenantId);
entity_id!(OrganizationUnitId);
entity_id!(PrincipalId);
entity_id!(DocumentId);
entity_id!(RevisionId);
entity_id!(ProcessingJobId);
entity_id!(CandidateId);
entity_id!(ReviewId);
