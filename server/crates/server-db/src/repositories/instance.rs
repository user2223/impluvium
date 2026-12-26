// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The name and the logo of the server.

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::instance::{Appearance, InstanceSettings, InstanceStore};

use super::accounts::object;
use super::failure;
use crate::pool::Database;

impl InstanceStore for Database {
    fn settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        Box::pin(async move {
            let row = sqlx::query!(
                r#"SELECT server_name, logo_object_id::text AS "logo?",
                    show_game_panel_text_decoration
                FROM server_settings"#
            )
            .fetch_one(self.pool())
            .await
            .map_err(failure)?;
            Ok(InstanceSettings {
                name: row.server_name,
                logo: object(row.logo)?,
                show_game_panel_text_decoration: row.show_game_panel_text_decoration,
            })
        })
    }

    fn set_appearance<'a>(
        &'a self,
        appearance: &'a Appearance,
    ) -> BoxFuture<'a, Result<bool, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let changed = sqlx::query!(
                "UPDATE server_settings
                SET server_name = $1, logo_object_id = $2::text::uuid, updated_at = now()
                WHERE $2::text IS NULL OR EXISTS (
                    SELECT 1 FROM stored_objects
                    WHERE id = $2::text::uuid AND purpose = 'server_logo'
                )",
                appearance.name,
                appearance.logo.map(|logo| logo.to_string()),
            )
            .execute(&mut *transaction.transaction)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            Ok(changed.rows_affected() == 1)
        })
    }
}
