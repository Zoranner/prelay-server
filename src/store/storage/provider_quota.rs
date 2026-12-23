use chrono::{DateTime, Utc};
use prelay_protocol::ShareQuotaRule;
use sea_orm::{
    ColumnTrait, EntityTrait, ExprTrait, FromQueryResult, QueryFilter, QuerySelect, Select,
};

use crate::store::entity::identity::{
    activities as identity_activities, provider_shares as identity_provider_shares,
};

use super::{
    provider_usage::{integer_sum, token_total_expr},
    Storage, StorageError,
};

impl Storage {
    /// 读取某个共享用户实际生效的额度规则与起算时间。
    ///
    /// 限额只约束被共享者；供应商所有者使用自己的供应商时按套餐或余额计量，
    /// 不套用为他人设置的共享额度。
    pub(crate) async fn shared_quota_rule(
        &self,
        provider_id: &str,
        grantee_identity_id: &str,
    ) -> Result<Option<(ShareQuotaRule, String)>, StorageError> {
        use crate::store::entity::identity::provider_configs as identity_provider_configs;

        let Some(provider) = identity_provider_configs::Entity::find_by_id(provider_id)
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };
        if provider.identity_id == grantee_identity_id {
            return Ok(None);
        }
        let Some(json) = provider.share_quota_json else {
            return Ok(None);
        };
        let rule = super::parse_share_quota(&json)?;
        let since = self
            .provider_share(provider_id, grantee_identity_id)
            .await?
            .map(|share| share.created_at)
            .unwrap_or(provider.created_at);
        Ok(Some((rule, since)))
    }

    pub(crate) async fn provider_share(
        &self,
        provider_id: &str,
        grantee_identity_id: &str,
    ) -> Result<Option<identity_provider_shares::Model>, StorageError> {
        Ok(identity_provider_shares::Entity::find()
            .filter(identity_provider_shares::Column::ProviderId.eq(provider_id))
            .filter(identity_provider_shares::Column::GranteeIdentityId.eq(grantee_identity_id))
            .one(&self.db)
            .await?)
    }

    pub(crate) async fn shared_quota_used_tokens(
        &self,
        provider_id: &str,
        grantee_identity_id: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<i64, StorageError> {
        used_tokens(&self.db, provider_id, grantee_identity_id, start, end).await
    }
}

async fn used_tokens(
    db: &sea_orm::DatabaseConnection,
    provider_id: &str,
    grantee_identity_id: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<i64, StorageError> {
    let row = usage_query(provider_id, grantee_identity_id)
        .filter(identity_activities::Column::CreatedAt.gte(start.to_rfc3339()))
        .filter(identity_activities::Column::CreatedAt.lt(end.to_rfc3339()))
        .select_only()
        .column_as(integer_sum(token_total_expr().sum()), "total_tokens")
        .into_model::<UsageTotal>()
        .one(db)
        .await?;
    Ok(row.and_then(|row| row.total_tokens).unwrap_or_default())
}

fn usage_query(
    provider_id: &str,
    grantee_identity_id: &str,
) -> Select<identity_activities::Entity> {
    identity_activities::Entity::find()
        .filter(identity_activities::Column::ProviderId.eq(provider_id))
        .filter(identity_activities::Column::IdentityId.eq(grantee_identity_id))
}

#[derive(FromQueryResult)]
struct UsageTotal {
    total_tokens: Option<i64>,
}

#[cfg(test)]
mod tests {
    use prelay_protocol::V1ErrorCode;
    use sea_orm::{ActiveModelTrait, Set};

    use crate::{
        error::AppError,
        service::quota::QuotaReservations,
        store::entity::{
            identities,
            identity::{provider_configs, provider_shares},
        },
        test_support::test_storage,
    };

    const RULE: &str = r#"{"amount":1,"accumulate":"none"}"#;
    const PROVIDER_CREATED_AT: &str = "2026-12-01T00:00:00+00:00";
    const SHARE_CREATED_AT: &str = "2026-12-04T01:00:00+00:00";

    async fn seed_provider_with_share(storage: &super::Storage) -> (String, String, String) {
        let owner_id = "owner-identity";
        let grantee_id = "grantee-identity";
        for id in [owner_id, grantee_id] {
            identities::ActiveModel {
                id: Set(id.to_string()),
                machine_id: Set(format!("machine-{id}")),
                account_sid: Set(format!("S-1-5-21-{id}")),
                credential_hash: Set("hash".to_string()),
                display_name: Set(id.to_string()),
                created_at: Set(PROVIDER_CREATED_AT.to_string()),
                last_active_at: Set(PROVIDER_CREATED_AT.to_string()),
            }
            .insert(&storage.db)
            .await
            .expect("insert identity");
        }
        let provider_id = "shared-provider";
        provider_configs::ActiveModel {
            id: Set(provider_id.to_string()),
            identity_id: Set(owner_id.to_string()),
            name: Set("Shared Provider".to_string()),
            provider_type: Set("deepseek".to_string()),
            visibility: Set("selected".to_string()),
            base_url: Set("https://api.deepseek.com".to_string()),
            api_key_ciphertext: Set("ciphertext".to_string()),
            capabilities_json: Set(None),
            models_json: Set(None),
            share_quota_json: Set(Some(RULE.to_string())),
            share_output_tokens_per_second: Set(Some(240)),
            created_at: Set(PROVIDER_CREATED_AT.to_string()),
        }
        .insert(&storage.db)
        .await
        .expect("insert provider");
        provider_shares::ActiveModel {
            provider_id: Set(provider_id.to_string()),
            grantee_identity_id: Set(grantee_id.to_string()),
            created_at: Set(SHARE_CREATED_AT.to_string()),
            quota_json: Set(None),
        }
        .insert(&storage.db)
        .await
        .expect("insert share");
        (
            provider_id.to_string(),
            owner_id.to_string(),
            grantee_id.to_string(),
        )
    }

    #[tokio::test]
    async fn owner_is_not_bound_by_the_shared_quota_rule() {
        let storage = test_storage().await;
        let (provider_id, owner_id, grantee_id) = seed_provider_with_share(&storage).await;

        let owner_rule = storage
            .shared_quota_rule(&provider_id, &owner_id)
            .await
            .expect("owner rule");
        assert!(
            owner_rule.is_none(),
            "the owner must keep using their plan or balance"
        );

        let (rule, since) = storage
            .shared_quota_rule(&provider_id, &grantee_id)
            .await
            .expect("grantee rule")
            .expect("the grantee is bound by the shared quota");
        assert_eq!(rule.amount, 1);
        assert_eq!(since, SHARE_CREATED_AT);
    }

    #[tokio::test]
    async fn owner_is_not_bound_by_the_shared_output_speed() {
        let storage = test_storage().await;
        let (provider_id, owner_id, grantee_id) = seed_provider_with_share(&storage).await;

        assert_eq!(
            storage
                .shared_output_tokens_per_second(&provider_id, &owner_id)
                .await
                .expect("owner speed"),
            None
        );
        assert_eq!(
            storage
                .shared_output_tokens_per_second(&provider_id, &grantee_id)
                .await
                .expect("grantee speed"),
            Some(240)
        );
    }

    #[tokio::test]
    async fn owner_reservation_skips_the_shared_quota_window() {
        let storage = test_storage().await;
        let (provider_id, owner_id, grantee_id) = seed_provider_with_share(&storage).await;
        let reservations = QuotaReservations::default();

        reservations
            .reserve(&storage, &provider_id, &owner_id, 256)
            .await
            .expect("the owner is not limited by the shared quota");

        let error = match reservations
            .reserve(&storage, &provider_id, &grantee_id, 256)
            .await
        {
            Ok(_) => panic!("the grantee is limited by the shared quota"),
            Err(error) => error,
        };
        let AppError::OpenAi { code, .. } = error else {
            panic!("unexpected error: {error:?}");
        };
        assert_eq!(code, V1ErrorCode::SharedQuotaExhausted.as_str());
    }
}
