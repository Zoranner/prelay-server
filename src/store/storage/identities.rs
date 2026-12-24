use chrono::{DateTime, Duration, Utc};
use prelay_protocol::{CreateIdentityResponse, IdentityDirectoryEntry, RotateCredentialResponse};
use sea_orm::{
    sea_query::Expr, ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection,
    EntityTrait, IntoActiveModel, QueryFilter, QueryOrder, TransactionTrait,
};
use uuid::Uuid;

use crate::{
    domain::identity::credential::{
        credential_hashes_match, hash_credential, is_valid_device_credential,
    },
    store::entity::{
        activity_rollouts, identities,
        identity::{
            activities as identity_activities, endpoint_configs as identity_endpoint_configs,
            endpoint_model_routes as identity_endpoint_model_routes,
            endpoint_models as identity_endpoint_models,
            provider_configs as identity_provider_configs,
            response_sessions as identity_response_sessions,
        },
    },
};

use super::{Storage, StorageError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedIdentity {
    pub id: String,
    pub credential_hash: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeleteInactiveResult {
    pub deleted: u64,
    pub rollout_paths: Vec<String>,
}

impl Storage {
    pub async fn register_identity(
        &self,
        machine_id: &str,
        account_sid: &str,
        credential: &str,
    ) -> Result<CreateIdentityResponse, StorageError> {
        self.register_identity_with_display_name(machine_id, account_sid, credential, None)
            .await
    }

    pub async fn register_identity_with_display_name(
        &self,
        machine_id: &str,
        account_sid: &str,
        credential: &str,
        display_name: Option<&str>,
    ) -> Result<CreateIdentityResponse, StorageError> {
        register(&self.db, machine_id, account_sid, credential, display_name).await
    }

    pub async fn authenticate_identity(
        &self,
        credential: &str,
    ) -> Result<Option<AuthenticatedIdentity>, StorageError> {
        self.authenticate_identity_with_display_name(credential, None)
            .await
    }

    pub async fn authenticate_identity_with_display_name(
        &self,
        credential: &str,
        display_name: Option<&str>,
    ) -> Result<Option<AuthenticatedIdentity>, StorageError> {
        authenticate(&self.db, credential, display_name).await
    }

    pub async fn rotate_identity_credential(
        &self,
        identity_id: &str,
        authenticated_credential_hash: &str,
        new_credential: &str,
    ) -> Result<RotateCredentialResponse, StorageError> {
        rotate_credential(
            &self.db,
            identity_id,
            authenticated_credential_hash,
            new_credential,
        )
        .await
    }

    pub async fn identity_credential_hash(
        &self,
        identity_id: &str,
    ) -> Result<String, StorageError> {
        credential_hash(&self.db, identity_id).await
    }

    pub async fn identity_display_name(
        &self,
        identity_id: &str,
    ) -> Result<Option<String>, StorageError> {
        Ok(identities::Entity::find_by_id(identity_id)
            .one(&self.db)
            .await?
            .map(|identity| identity.display_name)
            .filter(|name| !name.trim().is_empty()))
    }

    pub async fn list_identity_directory(
        &self,
    ) -> Result<Vec<IdentityDirectoryEntry>, StorageError> {
        Ok(identities::Entity::find()
            .order_by_asc(identities::Column::DisplayName)
            .order_by_asc(identities::Column::Id)
            .all(&self.db)
            .await?
            .into_iter()
            .map(|identity| IdentityDirectoryEntry {
                identity_id: identity.id,
                display_name: identity.display_name,
            })
            .collect())
    }

    pub async fn delete_inactive_identities(
        &self,
        now: DateTime<Utc>,
        retention: Duration,
    ) -> Result<DeleteInactiveResult, StorageError> {
        delete_inactive(&self.db, now, retention, &[]).await
    }

    /// 删除不活跃身份，但跳过 `excluded` 中仍有待物化记录的身份。
    pub async fn delete_inactive_identities_excluding(
        &self,
        now: DateTime<Utc>,
        retention: Duration,
        excluded: &[String],
    ) -> Result<DeleteInactiveResult, StorageError> {
        delete_inactive(&self.db, now, retention, excluded).await
    }

    pub async fn inactive_identity_ids(
        &self,
        now: DateTime<Utc>,
        retention: Duration,
    ) -> Result<Vec<String>, StorageError> {
        let cutoff = (now - retention).to_rfc3339();
        Ok(identities::Entity::find()
            .filter(identities::Column::LastActiveAt.lte(cutoff))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|identity| identity.id)
            .collect())
    }
}

pub(crate) async fn register(
    db: &DatabaseConnection,
    machine_id: &str,
    account_sid: &str,
    credential: &str,
    display_name: Option<&str>,
) -> Result<CreateIdentityResponse, StorageError> {
    validate_device_credential(credential)?;
    let display_name = display_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
        .to_string();
    let identity_id = Uuid::new_v4().to_string();
    let credential_hash = hash_credential(credential);
    let now = Utc::now().to_rfc3339();
    let identity = identities::ActiveModel {
        id: Set(identity_id.clone()),
        machine_id: Set(machine_id.to_string()),
        account_sid: Set(account_sid.to_string()),
        credential_hash: Set(credential_hash.clone()),
        display_name: Set(display_name.clone()),
        created_at: Set(now.clone()),
        last_active_at: Set(now),
    };
    match identity.insert(db).await {
        Ok(_) => Ok(CreateIdentityResponse {
            identity_id,
            created: true,
        }),
        Err(error) => {
            let existing = identities::Entity::find()
                .filter(identities::Column::MachineId.eq(machine_id))
                .filter(identities::Column::AccountSid.eq(account_sid))
                .one(db)
                .await?;
            match existing {
                Some(existing)
                    if credential_hashes_match(&existing.credential_hash, &credential_hash) =>
                {
                    Ok(CreateIdentityResponse {
                        identity_id: existing.id,
                        created: false,
                    })
                }
                Some(existing) => {
                    let identity_id = existing.id.clone();
                    let mut active = existing.into_active_model();
                    active.credential_hash = Set(credential_hash);
                    active.last_active_at = Set(Utc::now().to_rfc3339());
                    if !display_name.is_empty() {
                        active.display_name = Set(display_name);
                    }
                    active.update(db).await?;
                    Ok(CreateIdentityResponse {
                        identity_id,
                        created: false,
                    })
                }
                None => Err(StorageError::Database(error)),
            }
        }
    }
}

pub(crate) async fn authenticate(
    db: &DatabaseConnection,
    credential: &str,
    display_name: Option<&str>,
) -> Result<Option<AuthenticatedIdentity>, StorageError> {
    let supplied_hash = hash_credential(credential);
    let rows = identities::Entity::find().all(db).await?;
    let identity = rows
        .into_iter()
        .find(|identity| credential_hashes_match(&identity.credential_hash, &supplied_hash));
    let Some(identity) = identity else {
        return Ok(None);
    };

    let authenticated = AuthenticatedIdentity {
        id: identity.id.clone(),
        credential_hash: identity.credential_hash.clone(),
    };
    let mut active = identity.into_active_model();
    active.last_active_at = Set(Utc::now().to_rfc3339());
    if let Some(display_name) = display_name.filter(|value| !value.trim().is_empty()) {
        active.display_name = Set(display_name.trim().to_string());
    }
    active.update(db).await?;
    Ok(Some(authenticated))
}

pub(crate) async fn rotate_credential(
    db: &DatabaseConnection,
    identity_id: &str,
    authenticated_credential_hash: &str,
    new_credential: &str,
) -> Result<RotateCredentialResponse, StorageError> {
    validate_device_credential(new_credential)?;
    let result = identities::Entity::update_many()
        .col_expr(
            identities::Column::CredentialHash,
            Expr::value(hash_credential(new_credential)),
        )
        .col_expr(
            identities::Column::LastActiveAt,
            Expr::value(Utc::now().to_rfc3339()),
        )
        .filter(identities::Column::Id.eq(identity_id))
        .filter(identities::Column::CredentialHash.eq(authenticated_credential_hash))
        .exec(db)
        .await?;
    if result.rows_affected == 0 {
        return Err(StorageError::InvalidCredential);
    }
    Ok(RotateCredentialResponse { rotated: true })
}

fn validate_device_credential(credential: &str) -> Result<(), StorageError> {
    if is_valid_device_credential(credential) {
        return Ok(());
    }
    Err(StorageError::ValidationFailed(
        "device credential must be a 32-byte URL-safe Base64 value".to_string(),
    ))
}

pub(crate) async fn credential_hash(
    db: &DatabaseConnection,
    identity_id: &str,
) -> Result<String, StorageError> {
    identities::Entity::find_by_id(identity_id)
        .one(db)
        .await?
        .map(|identity| identity.credential_hash)
        .ok_or(StorageError::IdentityNotFound)
}

pub(crate) async fn touch(db: &DatabaseConnection, identity_id: &str) -> Result<(), StorageError> {
    identities::Entity::update_many()
        .col_expr(
            identities::Column::LastActiveAt,
            Expr::value(Utc::now().to_rfc3339()),
        )
        .filter(identities::Column::Id.eq(identity_id))
        .exec(db)
        .await?;
    Ok(())
}

pub(crate) async fn delete_inactive(
    db: &DatabaseConnection,
    now: DateTime<Utc>,
    retention: Duration,
    excluded: &[String],
) -> Result<DeleteInactiveResult, StorageError> {
    let cutoff = (now - retention).to_rfc3339();
    let transaction = db.begin().await?;
    let mut query = identities::Entity::find().filter(identities::Column::LastActiveAt.lte(cutoff));
    if !excluded.is_empty() {
        query = query.filter(identities::Column::Id.is_not_in(excluded.to_vec()));
    }
    let identity_ids = query
        .all(&transaction)
        .await?
        .into_iter()
        .map(|identity| identity.id)
        .collect::<Vec<_>>();
    if identity_ids.is_empty() {
        transaction.commit().await?;
        return Ok(DeleteInactiveResult::default());
    }

    let endpoint_ids = identity_endpoint_configs::Entity::find()
        .filter(identity_endpoint_configs::Column::IdentityId.is_in(identity_ids.clone()))
        .all(&transaction)
        .await?
        .into_iter()
        .map(|endpoint| endpoint.id)
        .collect::<Vec<_>>();
    let activity_ids = identity_activities::Entity::find()
        .filter(identity_activities::Column::IdentityId.is_in(identity_ids.clone()))
        .all(&transaction)
        .await?
        .into_iter()
        .map(|activity| activity.id)
        .collect::<Vec<_>>();

    let rollout_paths = if activity_ids.is_empty() {
        Vec::new()
    } else {
        activity_rollouts::Entity::find()
            .filter(activity_rollouts::Column::ActivityId.is_in(activity_ids))
            .all(&transaction)
            .await?
            .into_iter()
            .map(|rollout| rollout.rollout_path)
            .collect()
    };
    identity_activities::Entity::delete_many()
        .filter(identity_activities::Column::IdentityId.is_in(identity_ids.clone()))
        .exec(&transaction)
        .await?;
    identity_response_sessions::Entity::delete_many()
        .filter(identity_response_sessions::Column::IdentityId.is_in(identity_ids.clone()))
        .exec(&transaction)
        .await?;
    if !endpoint_ids.is_empty() {
        identity_endpoint_model_routes::Entity::delete_many()
            .filter(identity_endpoint_model_routes::Column::EndpointId.is_in(endpoint_ids.clone()))
            .exec(&transaction)
            .await?;
        identity_endpoint_models::Entity::delete_many()
            .filter(identity_endpoint_models::Column::EndpointId.is_in(endpoint_ids))
            .exec(&transaction)
            .await?;
    }
    identity_endpoint_configs::Entity::delete_many()
        .filter(identity_endpoint_configs::Column::IdentityId.is_in(identity_ids.clone()))
        .exec(&transaction)
        .await?;
    identity_provider_configs::Entity::delete_many()
        .filter(identity_provider_configs::Column::IdentityId.is_in(identity_ids.clone()))
        .exec(&transaction)
        .await?;
    let deleted = identities::Entity::delete_many()
        .filter(identities::Column::Id.is_in(identity_ids))
        .exec(&transaction)
        .await?
        .rows_affected;
    transaction.commit().await?;
    Ok(DeleteInactiveResult {
        deleted,
        rollout_paths,
    })
}
