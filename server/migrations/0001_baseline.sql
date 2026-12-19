-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Development baseline for a new server instance.
--
-- Conventions: every column is NOT NULL unless a null carries meaning; points in
-- time are timestamptz; every constraint is named <table>_<kind>[_<detail>] with
-- kind pk (primary key), uq (unique), ck (check), fk (foreign key).
-- Cryptographic keys are stored as raw bytes:
-- a key id is 8 bytes, a public key is 32 bytes (Ed25519).

-- The identity of this instance and the layout version of its data. One row.
CREATE TABLE instance_identity (
    singleton      boolean     NOT NULL DEFAULT true,
    instance_id    uuid        NOT NULL DEFAULT gen_random_uuid(),
    layout_version integer     NOT NULL,
    created_at     timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT instance_identity_pk PRIMARY KEY (singleton),
    CONSTRAINT instance_identity_ck_singleton CHECK (singleton),
    CONSTRAINT instance_identity_ck_layout_version CHECK (layout_version >= 1)
);

-- The public content key this instance is bound to. A binding is retired, never
-- deleted; at most one binding is active (retired_at is null) at any time.
CREATE TABLE content_key_binding (
    binding_id bigint      GENERATED ALWAYS AS IDENTITY,
    key_id     bytea       NOT NULL,
    public_key bytea       NOT NULL,
    algorithm  text        NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    retired_at timestamptz,
    CONSTRAINT content_key_binding_pk PRIMARY KEY (binding_id),
    CONSTRAINT content_key_binding_uq_public_key UNIQUE (public_key),
    CONSTRAINT content_key_binding_ck_key_id CHECK (octet_length(key_id) = 8),
    CONSTRAINT content_key_binding_ck_public_key CHECK (octet_length(public_key) = 32),
    CONSTRAINT content_key_binding_ck_algorithm CHECK (algorithm IN ('ed25519')),
    CONSTRAINT content_key_binding_ck_retired CHECK (retired_at IS NULL OR retired_at >= created_at)
);

CREATE UNIQUE INDEX content_key_binding_uq_active
    ON content_key_binding ((true))
    WHERE retired_at IS NULL;

-- Generations of the ticket signing key and the time each one takes over. The
-- current generation is the highest one whose switch time has passed.
CREATE TABLE ticket_key_generation (
    generation  bigint      NOT NULL,
    key_id      bytea       NOT NULL,
    switch_at   timestamptz NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT ticket_key_generation_pk PRIMARY KEY (generation),
    CONSTRAINT ticket_key_generation_uq_switch_at UNIQUE (switch_at),
    CONSTRAINT ticket_key_generation_ck_generation CHECK (generation BETWEEN 1 AND 4294967295),
    CONSTRAINT ticket_key_generation_ck_key_id CHECK (octet_length(key_id) = 8)
);

-- Progress of the first initialisation, so an interrupted start is recognised
-- and never mistaken for a finished one. One row.
CREATE TABLE instance_initialisation (
    singleton    boolean     NOT NULL DEFAULT true,
    state        text        NOT NULL,
    started_at   timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz,
    CONSTRAINT instance_initialisation_pk PRIMARY KEY (singleton),
    CONSTRAINT instance_initialisation_ck_singleton CHECK (singleton),
    CONSTRAINT instance_initialisation_ck_state CHECK (state IN ('started', 'completed')),
    CONSTRAINT instance_initialisation_ck_completed CHECK ((state = 'completed') = (completed_at IS NOT NULL)),
    CONSTRAINT instance_initialisation_ck_order CHECK (completed_at IS NULL OR completed_at >= started_at)
);

CREATE TABLE users (
    id                  uuid        NOT NULL,
    username            text        NOT NULL,
    username_normalized text        NOT NULL,
    email               text        NOT NULL,
    display_name        text        NOT NULL,
    admin               boolean     NOT NULL DEFAULT false,
    disabled_at         timestamptz,
    avatar_object_id    uuid,
    revocation_version  numeric(20,0) NOT NULL DEFAULT 0,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL,
    CONSTRAINT users_pk PRIMARY KEY (id),
    CONSTRAINT users_uq_username_normalized UNIQUE (username_normalized),
    CONSTRAINT users_ck_revocation_version CHECK (revocation_version BETWEEN 0 AND 18446744073709551615)
);

CREATE TABLE stored_objects (
    id            uuid          NOT NULL,
    generation    numeric(20,0) NOT NULL DEFAULT 1,
    sha256        bytea         NOT NULL,
    size          numeric(20,0) NOT NULL,
    mime          text          NOT NULL,
    purpose       text          NOT NULL,
    visibility    text          NOT NULL,
    owner_user_id uuid,
    created_at    timestamptz   NOT NULL DEFAULT now(),
    CONSTRAINT stored_objects_pk PRIMARY KEY (id),
    CONSTRAINT stored_objects_ck_generation CHECK (generation BETWEEN 1 AND 18446744073709551615),
    CONSTRAINT stored_objects_ck_sha256 CHECK (octet_length(sha256) = 32),
    CONSTRAINT stored_objects_ck_size CHECK (size BETWEEN 1 AND 18446744073709551615),
    CONSTRAINT stored_objects_ck_purpose CHECK (purpose IN (
        'avatar', 'company_image', 'game_image', 'article_image', 'server_logo', 'screenshot',
        'save_revision', 'manifest'
    )),
    CONSTRAINT stored_objects_ck_visibility CHECK (visibility IN ('public', 'users', 'owner')),
    CONSTRAINT stored_objects_ck_owner_visibility CHECK (visibility <> 'owner' OR owner_user_id IS NOT NULL),
    CONSTRAINT stored_objects_fk_owner FOREIGN KEY (owner_user_id) REFERENCES users (id) ON DELETE RESTRICT
);

ALTER TABLE users ADD CONSTRAINT users_fk_avatar
    FOREIGN KEY (avatar_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT;
CREATE INDEX users_ix_avatar ON users (avatar_object_id);
CREATE INDEX stored_objects_ix_owner ON stored_objects (owner_user_id);

CREATE TABLE server_settings (
    singleton                      boolean       NOT NULL DEFAULT true,
    server_name                    text          NOT NULL DEFAULT 'impluvium',
    metadata_providers             text[]        NOT NULL DEFAULT '{}',
    save_slot_count_limit          integer       NOT NULL DEFAULT 5,
    save_slot_size_limit           numeric(20,0) NOT NULL DEFAULT 10485760,
    save_slot_history_limit        integer       NOT NULL DEFAULT 3,
    show_game_panel_text_decoration boolean      NOT NULL DEFAULT true,
    logo_object_id                 uuid,
    updated_at                     timestamptz   NOT NULL,
    CONSTRAINT server_settings_pk PRIMARY KEY (singleton),
    CONSTRAINT server_settings_ck_singleton CHECK (singleton),
    CONSTRAINT server_settings_ck_save_slot_count_limit CHECK (save_slot_count_limit >= 0),
    CONSTRAINT server_settings_ck_save_slot_size_limit CHECK (save_slot_size_limit BETWEEN 0 AND 18446744073709551615),
    CONSTRAINT server_settings_ck_save_slot_history_limit CHECK (save_slot_history_limit >= 0),
    CONSTRAINT server_settings_fk_logo FOREIGN KEY (logo_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT
);

CREATE INDEX server_settings_ix_logo ON server_settings (logo_object_id);
INSERT INTO server_settings (updated_at) VALUES (now());

CREATE FUNCTION prevent_server_settings_removal() RETURNS trigger
    LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'the server settings row cannot be removed' USING ERRCODE = 'check_violation';
END;
$$;

CREATE TRIGGER server_settings_keep_singleton
    BEFORE DELETE OR TRUNCATE ON server_settings
    FOR EACH STATEMENT EXECUTE FUNCTION prevent_server_settings_removal();

-- The repository validates roots and resolves paths inside the registered root.
-- SQL checks path syntax. Filesystem confinement also requires checking symlinks.
CREATE TABLE library_sources (
    id          uuid        NOT NULL,
    name        text        NOT NULL,
    root_path   text        NOT NULL,
    archived_at timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL,
    CONSTRAINT library_sources_pk PRIMARY KEY (id),
    CONSTRAINT library_sources_ck_root_path CHECK (left(root_path, 1) = '/' AND root_path !~ '(^|/)[.]{1,2}(/|$)|//|[^/]/$')
);

CREATE TABLE games (
    id                uuid          NOT NULL,
    library_source_id uuid          NOT NULL,
    relative_path     text          NOT NULL,
    kind              text          NOT NULL DEFAULT 'game',
    name              text          NOT NULL,
    short_description text         NOT NULL,
    description       text          NOT NULL,
    released_at       timestamptz,
    metadata_source   text,
    metadata_id       text,
    featured          boolean       NOT NULL DEFAULT false,
    icon_object_id    uuid,
    banner_object_id  uuid,
    cover_object_id   uuid,
    entry_version     numeric(20,0) NOT NULL DEFAULT 0,
    archived_at       timestamptz,
    created_at        timestamptz   NOT NULL DEFAULT now(),
    updated_at        timestamptz   NOT NULL,
    CONSTRAINT games_pk PRIMARY KEY (id),
    CONSTRAINT games_uq_source_path UNIQUE (library_source_id, relative_path),
    CONSTRAINT games_ck_relative_path CHECK (relative_path <> '' AND relative_path !~ '(^|/)[.]{1,2}(/|$)|^/|/$|//'),
    CONSTRAINT games_ck_kind CHECK (kind IN ('game', 'emulator', 'dependency')),
    CONSTRAINT games_ck_metadata CHECK ((metadata_source IS NULL) = (metadata_id IS NULL)),
    CONSTRAINT games_ck_entry_version CHECK (entry_version BETWEEN 0 AND 18446744073709551615),
    CONSTRAINT games_fk_library_source FOREIGN KEY (library_source_id) REFERENCES library_sources (id) ON DELETE RESTRICT,
    CONSTRAINT games_fk_icon FOREIGN KEY (icon_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT,
    CONSTRAINT games_fk_banner FOREIGN KEY (banner_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT,
    CONSTRAINT games_fk_cover FOREIGN KEY (cover_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT
);

CREATE INDEX games_ix_icon ON games (icon_object_id);
CREATE INDEX games_ix_banner ON games (banner_object_id);
CREATE INDEX games_ix_cover ON games (cover_object_id);

CREATE TABLE versions (
    id                  uuid        NOT NULL,
    game_id             uuid        NOT NULL,
    name                text        NOT NULL,
    sort_key            text        NOT NULL,
    kind                text        NOT NULL DEFAULT 'game',
    manifest_object_id  uuid,
    manifest_id         bytea,
    manifest_format     integer,
    descriptor_revision numeric(20,0),
    status              text        NOT NULL DEFAULT 'pending',
    manifest_size       numeric(20,0),
    file_count          numeric(20,0),
    total_size          numeric(20,0),
    chunk_count         numeric(20,0),
    archived_at         timestamptz,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL,
    CONSTRAINT versions_pk PRIMARY KEY (id),
    CONSTRAINT versions_uq_game_name UNIQUE (game_id, name),
    CONSTRAINT versions_ck_kind CHECK (kind IN ('game', 'setup_only')),
    CONSTRAINT versions_ck_status CHECK (status IN ('pending', 'ready', 'failed', 'drifted')),
    CONSTRAINT versions_ck_manifest_id CHECK (octet_length(manifest_id) = 32),
    CONSTRAINT versions_ck_manifest_format CHECK (manifest_format = 3),
    CONSTRAINT versions_ck_descriptor_revision CHECK (descriptor_revision BETWEEN 1 AND 18446744073709551615),
    CONSTRAINT versions_ck_manifest_size CHECK (manifest_size BETWEEN 1 AND 536870912),
    CONSTRAINT versions_ck_file_count CHECK (file_count BETWEEN 0 AND 18446744073709551615),
    CONSTRAINT versions_ck_total_size CHECK (total_size BETWEEN 0 AND 18446744073709551615),
    CONSTRAINT versions_ck_chunk_count CHECK (chunk_count BETWEEN 0 AND 18446744073709551615),
    CONSTRAINT versions_ck_manifest_binding CHECK (
        num_nonnulls(manifest_object_id, manifest_id, manifest_format, descriptor_revision,
            manifest_size, file_count, total_size, chunk_count) IN (0, 8)
    ),
    CONSTRAINT versions_ck_published_manifest CHECK (status NOT IN ('ready', 'drifted') OR manifest_object_id IS NOT NULL),
    CONSTRAINT versions_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT versions_fk_manifest FOREIGN KEY (manifest_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT
);

CREATE INDEX versions_ix_manifest ON versions (manifest_object_id);
