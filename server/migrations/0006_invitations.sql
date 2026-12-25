-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Links that an administrator hands out. Without an account a link creates one,
-- with an account it sets a new password for it. A link that was used is gone.
ALTER TABLE invitations
    DROP CONSTRAINT invitations_ck_times,
    DROP COLUMN consumed_at,
    ADD COLUMN user_id uuid,
    ADD CONSTRAINT invitations_ck_times CHECK (expires_at > created_at),
    ADD CONSTRAINT invitations_ck_kind CHECK (
        user_id IS NULL OR (NOT admin AND username IS NULL AND email IS NULL)
    ),
    ADD CONSTRAINT invitations_uq_user UNIQUE (user_id),
    ADD CONSTRAINT invitations_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT;

-- The limits for signing in are kept in memory.
DROP TABLE auth_throttles;
