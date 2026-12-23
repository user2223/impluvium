-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- What a person has seen before a permanent deletion. The token itself is
-- never stored. The fingerprint covers the rows that the preview described.
CREATE TABLE purge_confirmations (
    token_hash  bytea       NOT NULL,
    actor_id    uuid        NOT NULL,
    target_kind text        NOT NULL,
    target_id   uuid        NOT NULL,
    fingerprint bytea       NOT NULL,
    expires_at  timestamptz NOT NULL,
    CONSTRAINT purge_confirmations_pk PRIMARY KEY (token_hash),
    CONSTRAINT purge_confirmations_uq_target UNIQUE (actor_id, target_kind, target_id),
    CONSTRAINT purge_confirmations_ck_hashes CHECK (octet_length(token_hash) = 32 AND octet_length(fingerprint) = 32),
    CONSTRAINT purge_confirmations_ck_target_kind CHECK (target_kind IN ('library_source', 'game', 'version', 'user')),
    CONSTRAINT purge_confirmations_fk_actor FOREIGN KEY (actor_id) REFERENCES users (id) ON DELETE RESTRICT
);

-- The objects of a deleted account outlive it until they are cleaned up. One
-- that only its owner could read then has no owner, and nobody can read it.
ALTER TABLE stored_objects DROP CONSTRAINT stored_objects_ck_owner_visibility;
