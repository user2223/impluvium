-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Development baseline for a new server instance.
--
-- Conventions: every column is NOT NULL unless a null carries meaning; points in
-- time are timestamptz; every constraint is named <table>_<kind>[_<detail>] with
-- kind pk (primary key), uq (unique), ck (check), fk (foreign key).
-- Wide integers use unscaled numeric so the checks see the submitted value.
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
    revocation_version  numeric NOT NULL DEFAULT 0,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL,
    CONSTRAINT users_pk PRIMARY KEY (id),
    CONSTRAINT users_uq_username_normalized UNIQUE (username_normalized),
    CONSTRAINT users_ck_revocation_version CHECK (revocation_version BETWEEN 0 AND 18446744073709551615 AND revocation_version = trunc(revocation_version))
);

CREATE TABLE stored_objects (
    id            uuid          NOT NULL,
    generation    numeric NOT NULL DEFAULT 1,
    sha256        bytea         NOT NULL,
    size          numeric NOT NULL,
    mime          text          NOT NULL,
    purpose       text          NOT NULL,
    visibility    text          NOT NULL,
    owner_user_id uuid,
    created_at    timestamptz   NOT NULL DEFAULT now(),
    CONSTRAINT stored_objects_pk PRIMARY KEY (id),
    CONSTRAINT stored_objects_ck_generation CHECK (generation BETWEEN 1 AND 18446744073709551615 AND generation = trunc(generation)),
    CONSTRAINT stored_objects_ck_sha256 CHECK (octet_length(sha256) = 32),
    CONSTRAINT stored_objects_ck_size CHECK (size BETWEEN 1 AND 18446744073709551615 AND size = trunc(size)),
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
    save_slot_size_limit           numeric NOT NULL DEFAULT 10485760,
    save_slot_history_limit        integer       NOT NULL DEFAULT 3,
    show_game_panel_text_decoration boolean      NOT NULL DEFAULT true,
    logo_object_id                 uuid,
    updated_at                     timestamptz   NOT NULL,
    CONSTRAINT server_settings_pk PRIMARY KEY (singleton),
    CONSTRAINT server_settings_ck_singleton CHECK (singleton),
    CONSTRAINT server_settings_ck_save_slot_count_limit CHECK (save_slot_count_limit >= 0),
    CONSTRAINT server_settings_ck_save_slot_size_limit CHECK (save_slot_size_limit BETWEEN 0 AND 18446744073709551615 AND save_slot_size_limit = trunc(save_slot_size_limit)),
    CONSTRAINT server_settings_ck_save_slot_history_limit CHECK (save_slot_history_limit >= 0),
    CONSTRAINT server_settings_fk_logo FOREIGN KEY (logo_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT
);

CREATE INDEX server_settings_ix_logo ON server_settings (logo_object_id);
INSERT INTO server_settings (updated_at) VALUES (now());

CREATE FUNCTION prevent_server_settings_removal() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public, pg_temp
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
    entry_version     numeric NOT NULL DEFAULT 0,
    archived_at       timestamptz,
    created_at        timestamptz   NOT NULL DEFAULT now(),
    updated_at        timestamptz   NOT NULL,
    CONSTRAINT games_pk PRIMARY KEY (id),
    CONSTRAINT games_uq_source_path UNIQUE (library_source_id, relative_path),
    CONSTRAINT games_ck_relative_path CHECK (relative_path <> '' AND relative_path !~ '(^|/)[.]{1,2}(/|$)|^/|/$|//'),
    CONSTRAINT games_ck_kind CHECK (kind IN ('game', 'emulator', 'dependency')),
    CONSTRAINT games_ck_metadata CHECK ((metadata_source IS NULL) = (metadata_id IS NULL)),
    CONSTRAINT games_ck_entry_version CHECK (entry_version BETWEEN 0 AND 18446744073709551615 AND entry_version = trunc(entry_version)),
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
    descriptor_revision numeric,
    status              text        NOT NULL DEFAULT 'pending',
    manifest_size       numeric,
    file_count          numeric,
    total_size          numeric,
    chunk_count         numeric,
    archived_at         timestamptz,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL,
    CONSTRAINT versions_pk PRIMARY KEY (id),
    CONSTRAINT versions_uq_game_name UNIQUE (game_id, name),
    CONSTRAINT versions_ck_kind CHECK (kind IN ('game', 'setup_only')),
    CONSTRAINT versions_ck_status CHECK (status IN ('pending', 'ready', 'failed', 'drifted')),
    CONSTRAINT versions_ck_manifest_id CHECK (octet_length(manifest_id) = 32),
    CONSTRAINT versions_ck_manifest_format CHECK (manifest_format = 3),
    CONSTRAINT versions_ck_descriptor_revision CHECK (descriptor_revision BETWEEN 1 AND 18446744073709551615 AND descriptor_revision = trunc(descriptor_revision)),
    CONSTRAINT versions_ck_manifest_size CHECK (manifest_size BETWEEN 1 AND 536870912 AND manifest_size = trunc(manifest_size)),
    CONSTRAINT versions_ck_file_count CHECK (file_count BETWEEN 0 AND 18446744073709551615 AND file_count = trunc(file_count)),
    CONSTRAINT versions_ck_total_size CHECK (total_size BETWEEN 0 AND 18446744073709551615 AND total_size = trunc(total_size)),
    CONSTRAINT versions_ck_chunk_count CHECK (chunk_count BETWEEN 0 AND 18446744073709551615 AND chunk_count = trunc(chunk_count)),
    CONSTRAINT versions_ck_manifest_binding CHECK (
        num_nonnulls(manifest_object_id, manifest_id, manifest_format, descriptor_revision,
            manifest_size, file_count, total_size, chunk_count) IN (0, 8)
    ),
    CONSTRAINT versions_ck_published_manifest CHECK (status NOT IN ('ready', 'drifted') OR manifest_object_id IS NOT NULL),
    CONSTRAINT versions_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT versions_fk_manifest FOREIGN KEY (manifest_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT
);

CREATE INDEX versions_ix_manifest ON versions (manifest_object_id);

CREATE TABLE game_images (
    game_id   uuid    NOT NULL,
    object_id uuid    NOT NULL,
    role      text    NOT NULL,
    position  integer NOT NULL,
    CONSTRAINT game_images_pk PRIMARY KEY (game_id, role, position),
    CONSTRAINT game_images_ck_role CHECK (role IN ('carousel', 'library')),
    CONSTRAINT game_images_ck_position CHECK (position >= 0),
    CONSTRAINT game_images_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT game_images_fk_object FOREIGN KEY (object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT
);

CREATE INDEX game_images_ix_object ON game_images (object_id);

CREATE TABLE devices (
    id              uuid          NOT NULL,
    user_id         uuid          NOT NULL,
    public_key      bytea         NOT NULL,
    name            text          NOT NULL,
    platform        text          NOT NULL,
    arch            text          NOT NULL,
    client_version  text          NOT NULL,
    profile_version numeric NOT NULL DEFAULT 1,
    created_at      timestamptz   NOT NULL DEFAULT now(),
    last_seen_at    timestamptz,
    revoked_at      timestamptz,
    CONSTRAINT devices_pk PRIMARY KEY (id),
    CONSTRAINT devices_uq_user UNIQUE (id, user_id),
    CONSTRAINT devices_uq_identity UNIQUE (id, user_id, public_key),
    CONSTRAINT devices_uq_public_key UNIQUE (public_key),
    CONSTRAINT devices_ck_public_key CHECK (octet_length(public_key) = 32),
    CONSTRAINT devices_ck_profile_version CHECK (profile_version BETWEEN 1 AND 18446744073709551615 AND profile_version = trunc(profile_version)),
    CONSTRAINT devices_ck_profile CHECK (
        octet_length(name) BETWEEN 1 AND 128
        AND octet_length(platform) BETWEEN 1 AND 32
        AND octet_length(arch) BETWEEN 1 AND 32
        AND octet_length(client_version) BETWEEN 1 AND 64
    ),
    CONSTRAINT devices_ck_times CHECK (
        (last_seen_at IS NULL OR last_seen_at >= created_at)
        AND (revoked_at IS NULL OR revoked_at >= created_at)
    ),
    CONSTRAINT devices_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE INDEX devices_ix_user ON devices (user_id);

CREATE TABLE save_slots (
    id                  uuid             NOT NULL,
    game_id             uuid             NOT NULL,
    user_id             uuid             NOT NULL,
    slot_index          integer          NOT NULL,
    playtime_hours      double precision NOT NULL DEFAULT 0,
    last_used_device_id uuid,
    created_at          timestamptz      NOT NULL DEFAULT now(),
    legacy_client_id    text,
    CONSTRAINT save_slots_pk PRIMARY KEY (id),
    CONSTRAINT save_slots_uq_owner UNIQUE (id, user_id),
    CONSTRAINT save_slots_uq_game_user_index UNIQUE (game_id, user_id, slot_index),
    CONSTRAINT save_slots_ck_index CHECK (slot_index >= 0),
    CONSTRAINT save_slots_ck_playtime CHECK (playtime_hours >= 0 AND playtime_hours < 'Infinity'::double precision),
    CONSTRAINT save_slots_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT save_slots_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT,
    CONSTRAINT save_slots_fk_device FOREIGN KEY (last_used_device_id, user_id)
        REFERENCES devices (id, user_id) ON DELETE RESTRICT
);

CREATE INDEX save_slots_ix_user ON save_slots (user_id);
CREATE INDEX save_slots_ix_device ON save_slots (last_used_device_id, user_id);

-- Bind a revision to the slot owner and to the digest of that owner's object.
ALTER TABLE stored_objects ADD CONSTRAINT stored_objects_uq_owner_digest UNIQUE (id, owner_user_id, sha256);

CREATE TABLE save_slot_revisions (
    slot_id   uuid          NOT NULL,
    seq       numeric NOT NULL,
    user_id   uuid          NOT NULL,
    object_id uuid          NOT NULL,
    checksum  bytea         NOT NULL,
    CONSTRAINT save_slot_revisions_pk PRIMARY KEY (slot_id, seq),
    CONSTRAINT save_slot_revisions_ck_seq CHECK (seq BETWEEN 0 AND 18446744073709551615 AND seq = trunc(seq)),
    CONSTRAINT save_slot_revisions_ck_checksum CHECK (octet_length(checksum) = 32),
    CONSTRAINT save_slot_revisions_fk_slot FOREIGN KEY (slot_id, user_id)
        REFERENCES save_slots (id, user_id) ON DELETE RESTRICT,
    CONSTRAINT save_slot_revisions_fk_object FOREIGN KEY (object_id, user_id, checksum)
        REFERENCES stored_objects (id, owner_user_id, sha256) ON DELETE RESTRICT
);

CREATE INDEX save_slot_revisions_ix_slot ON save_slot_revisions (slot_id, user_id);
CREATE INDEX save_slot_revisions_ix_object ON save_slot_revisions (object_id, user_id, checksum);

CREATE FUNCTION prevent_save_slot_revision_update() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public, pg_temp
AS $$
BEGIN
    RAISE EXCEPTION 'a save slot revision cannot be updated' USING ERRCODE = 'check_violation';
END;
$$;

CREATE TRIGGER save_slot_revisions_immutable
    BEFORE UPDATE ON save_slot_revisions
    FOR EACH ROW EXECUTE FUNCTION prevent_save_slot_revision_update();

CREATE TABLE playtime (
    game_id    uuid          NOT NULL,
    user_id    uuid          NOT NULL,
    seconds    numeric NOT NULL,
    revision   numeric NOT NULL DEFAULT 0,
    created_at timestamptz   NOT NULL DEFAULT now(),
    updated_at timestamptz   NOT NULL,
    CONSTRAINT playtime_pk PRIMARY KEY (game_id, user_id),
    CONSTRAINT playtime_ck_seconds CHECK (seconds BETWEEN 0 AND 18446744073709551615 AND seconds = trunc(seconds)),
    CONSTRAINT playtime_ck_revision CHECK (revision BETWEEN 0 AND 18446744073709551615 AND revision = trunc(revision)),
    CONSTRAINT playtime_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT playtime_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE INDEX playtime_ix_user ON playtime (user_id);

ALTER TABLE stored_objects ADD CONSTRAINT stored_objects_uq_screenshot_binding
    UNIQUE (id, owner_user_id, purpose, visibility);

CREATE TABLE screenshots (
    id                uuid        NOT NULL,
    game_id           uuid        NOT NULL,
    user_id           uuid        NOT NULL,
    object_id         uuid        NOT NULL,
    private           boolean     NOT NULL,
    created_at        timestamptz NOT NULL DEFAULT now(),
    object_purpose    text        NOT NULL GENERATED ALWAYS AS ('screenshot'::text) STORED,
    object_visibility text        NOT NULL DEFAULT 'owner',
    CONSTRAINT screenshots_pk PRIMARY KEY (id),
    CONSTRAINT screenshots_ck_private CHECK (NOT private OR object_visibility = 'owner'),
    CONSTRAINT screenshots_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT screenshots_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT,
    CONSTRAINT screenshots_fk_object FOREIGN KEY (object_id, user_id, object_purpose, object_visibility)
        REFERENCES stored_objects (id, owner_user_id, purpose, visibility) ON DELETE RESTRICT
);

CREATE INDEX screenshots_ix_game_user ON screenshots (game_id, user_id);
CREATE INDEX screenshots_ix_user ON screenshots (user_id);
CREATE INDEX screenshots_ix_object ON screenshots (object_id, user_id, object_purpose, object_visibility);

CREATE TABLE collections (
    id      uuid NOT NULL,
    user_id uuid NOT NULL,
    name    text NOT NULL,
    kind    text,
    CONSTRAINT collections_pk PRIMARY KEY (id),
    CONSTRAINT collections_uq_user_kind UNIQUE (user_id, kind),
    CONSTRAINT collections_ck_kind CHECK (kind IN ('library')),
    CONSTRAINT collections_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE TABLE collection_entries (
    collection_id uuid NOT NULL,
    game_id       uuid NOT NULL,
    CONSTRAINT collection_entries_pk PRIMARY KEY (collection_id, game_id),
    CONSTRAINT collection_entries_fk_collection FOREIGN KEY (collection_id) REFERENCES collections (id) ON DELETE RESTRICT,
    CONSTRAINT collection_entries_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT
);

CREATE INDEX collection_entries_ix_game ON collection_entries (game_id);

CREATE TABLE game_tags (
    id   uuid NOT NULL,
    name text NOT NULL,
    CONSTRAINT game_tags_pk PRIMARY KEY (id),
    CONSTRAINT game_tags_uq_name UNIQUE (name)
);

CREATE TABLE game_tag_links (
    game_id uuid NOT NULL,
    tag_id  uuid NOT NULL,
    CONSTRAINT game_tag_links_pk PRIMARY KEY (game_id, tag_id),
    CONSTRAINT game_tag_links_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT game_tag_links_fk_tag FOREIGN KEY (tag_id) REFERENCES game_tags (id) ON DELETE RESTRICT
);

CREATE INDEX game_tag_links_ix_tag ON game_tag_links (tag_id);

CREATE TABLE companies (
    id                      uuid NOT NULL,
    metadata_source         text NOT NULL,
    metadata_id             text NOT NULL,
    metadata_original_query text NOT NULL,
    name                    text NOT NULL,
    short_description       text NOT NULL,
    description             text NOT NULL,
    logo_object_id          uuid,
    banner_object_id        uuid,
    website                 text NOT NULL,
    CONSTRAINT companies_pk PRIMARY KEY (id),
    CONSTRAINT companies_uq_metadata UNIQUE (metadata_source, metadata_id),
    CONSTRAINT companies_fk_logo FOREIGN KEY (logo_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT,
    CONSTRAINT companies_fk_banner FOREIGN KEY (banner_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT
);

CREATE INDEX companies_ix_logo ON companies (logo_object_id);
CREATE INDEX companies_ix_banner ON companies (banner_object_id);

CREATE TABLE game_companies (
    game_id    uuid NOT NULL,
    company_id uuid NOT NULL,
    role       text NOT NULL,
    CONSTRAINT game_companies_pk PRIMARY KEY (game_id, company_id, role),
    CONSTRAINT game_companies_ck_role CHECK (role IN ('developer', 'publisher')),
    CONSTRAINT game_companies_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT,
    CONSTRAINT game_companies_fk_company FOREIGN KEY (company_id) REFERENCES companies (id) ON DELETE RESTRICT
);

CREATE INDEX game_companies_ix_company ON game_companies (company_id);

CREATE TABLE game_age_ratings (
    id               uuid NOT NULL,
    game_id          uuid NOT NULL,
    organization     text NOT NULL,
    rating           text NOT NULL,
    rating_cover_url text,
    CONSTRAINT game_age_ratings_pk PRIMARY KEY (id),
    CONSTRAINT game_age_ratings_uq_organization UNIQUE (game_id, organization),
    CONSTRAINT game_age_ratings_ck_organization CHECK (organization IN ('ESRB', 'PEGI', 'CERO', 'USK', 'GRAC', 'ClassInd', 'ACB')),
    CONSTRAINT game_age_ratings_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT
);

CREATE TABLE game_ratings (
    id              uuid             NOT NULL,
    game_id         uuid             NOT NULL,
    metadata_source text             NOT NULL,
    metadata_id     text             NOT NULL,
    created_at      timestamptz      NOT NULL DEFAULT now(),
    review_count    integer          NOT NULL,
    review_rating   double precision NOT NULL,
    review_href     text,
    CONSTRAINT game_ratings_pk PRIMARY KEY (id),
    CONSTRAINT game_ratings_uq_metadata UNIQUE (metadata_source, metadata_id),
    CONSTRAINT game_ratings_ck_count CHECK (review_count >= 0),
    CONSTRAINT game_ratings_ck_rating CHECK (review_rating BETWEEN 0 AND 1),
    CONSTRAINT game_ratings_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT
);

CREATE INDEX game_ratings_ix_game ON game_ratings (game_id);

CREATE TABLE articles (
    id              uuid        NOT NULL,
    title           text        NOT NULL,
    description     text        NOT NULL,
    content         text        NOT NULL,
    image_object_id uuid,
    published_at    timestamptz NOT NULL DEFAULT now(),
    author_id       uuid,
    CONSTRAINT articles_pk PRIMARY KEY (id),
    CONSTRAINT articles_fk_image FOREIGN KEY (image_object_id) REFERENCES stored_objects (id) ON DELETE RESTRICT,
    CONSTRAINT articles_fk_author FOREIGN KEY (author_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE INDEX articles_ix_image ON articles (image_object_id);
CREATE INDEX articles_ix_author ON articles (author_id);

CREATE TABLE news_tags (
    id   uuid NOT NULL,
    name text NOT NULL,
    CONSTRAINT news_tags_pk PRIMARY KEY (id),
    CONSTRAINT news_tags_uq_name UNIQUE (name)
);

CREATE TABLE article_tag_links (
    article_id uuid NOT NULL,
    tag_id     uuid NOT NULL,
    CONSTRAINT article_tag_links_pk PRIMARY KEY (article_id, tag_id),
    CONSTRAINT article_tag_links_fk_article FOREIGN KEY (article_id) REFERENCES articles (id) ON DELETE RESTRICT,
    CONSTRAINT article_tag_links_fk_tag FOREIGN KEY (tag_id) REFERENCES news_tags (id) ON DELETE RESTRICT
);

CREATE INDEX article_tag_links_ix_tag ON article_tag_links (tag_id);

CREATE TABLE user_groups (
    id          uuid        NOT NULL,
    name        text        NOT NULL,
    description text        NOT NULL DEFAULT '',
    created_at  timestamptz NOT NULL,
    updated_at  timestamptz NOT NULL,
    CONSTRAINT user_groups_pk PRIMARY KEY (id),
    CONSTRAINT user_groups_uq_name UNIQUE (name)
);

CREATE TABLE user_group_memberships (
    group_id uuid NOT NULL,
    user_id  uuid NOT NULL,
    CONSTRAINT user_group_memberships_pk PRIMARY KEY (group_id, user_id),
    CONSTRAINT user_group_memberships_fk_group FOREIGN KEY (group_id) REFERENCES user_groups (id) ON DELETE RESTRICT,
    CONSTRAINT user_group_memberships_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE INDEX user_group_memberships_ix_user ON user_group_memberships (user_id);

CREATE TABLE banned_age_ratings (
    id           uuid NOT NULL,
    group_id     uuid NOT NULL,
    organization text NOT NULL,
    rating       text NOT NULL,
    CONSTRAINT banned_age_ratings_pk PRIMARY KEY (id),
    CONSTRAINT banned_age_ratings_uq_rating UNIQUE (group_id, organization, rating),
    CONSTRAINT banned_age_ratings_ck_organization CHECK (organization IN ('ESRB', 'PEGI', 'CERO', 'USK', 'GRAC', 'ClassInd', 'ACB')),
    CONSTRAINT banned_age_ratings_fk_group FOREIGN KEY (group_id) REFERENCES user_groups (id) ON DELETE RESTRICT
);

-- Launch identities persist across descriptor edits and releases.
CREATE TABLE launch_keys (
    game_id    uuid             NOT NULL,
    platform   integer          NOT NULL,
    launch_key text COLLATE "C" NOT NULL,
    CONSTRAINT launch_keys_pk PRIMARY KEY (game_id, platform, launch_key),
    CONSTRAINT launch_keys_ck_platform CHECK (platform <> 0),
    CONSTRAINT launch_keys_ck_key CHECK (octet_length(launch_key) BETWEEN 1 AND 128),
    CONSTRAINT launch_keys_fk_game FOREIGN KEY (game_id) REFERENCES games (id) ON DELETE RESTRICT
);

ALTER TABLE versions
    ADD COLUMN descriptor_required_features text[] NOT NULL DEFAULT '{}',
    ADD CONSTRAINT versions_ck_descriptor_features CHECK (cardinality(descriptor_required_features) <= 64),
    ADD CONSTRAINT versions_uq_game_kind UNIQUE (id, game_id, kind);

-- Update retained launch keys and setup step IDs in place in the transaction
-- that advances versions.descriptor_revision. Before reordering, use SET
-- CONSTRAINTS launch_options_uq_position, setup_steps_uq_position DEFERRED.
CREATE TABLE launch_options (
    version_id                  uuid             NOT NULL,
    game_id                     uuid             NOT NULL,
    version_kind                text             NOT NULL DEFAULT 'game',
    platform                    integer          NOT NULL,
    launch_key                  text COLLATE "C" NOT NULL,
    position                    integer          NOT NULL,
    name                        text             NOT NULL,
    executable                  text             NOT NULL,
    args                        text[]           NOT NULL DEFAULT '{}',
    working_dir                 text             NOT NULL DEFAULT '',
    env                         jsonb            NOT NULL DEFAULT '{}',
    hints                       jsonb            NOT NULL DEFAULT '{}',
    emulator_game_id            uuid,
    emulator_launch_key         text COLLATE "C",
    emulator_version_id         uuid,
    emulator_suggestions        text[]           NOT NULL DEFAULT '{}',
    legacy_command              text,
    legacy_launch_id            text,
    emulator_target_version_id  uuid,
    legacy_emulator_suggestions text[]           NOT NULL DEFAULT '{}',
    CONSTRAINT launch_options_pk PRIMARY KEY (version_id, platform, launch_key),
    CONSTRAINT launch_options_uq_position UNIQUE (version_id, position) DEFERRABLE INITIALLY IMMEDIATE,
    CONSTRAINT launch_options_ck_position CHECK (position BETWEEN 0 AND 127),
    CONSTRAINT launch_options_ck_version_kind CHECK (version_kind = 'game'),
    CONSTRAINT launch_options_ck_name CHECK (octet_length(name) BETWEEN 1 AND 128),
    CONSTRAINT launch_options_ck_command CHECK (executable <> '' AND cardinality(args) <= 256
        AND jsonb_typeof(env) = 'object' AND jsonb_typeof(hints) = 'object'),
    CONSTRAINT launch_options_ck_emulator CHECK (
        num_nonnulls(emulator_game_id, emulator_launch_key, emulator_target_version_id) IN (0, 3)
        AND (emulator_game_id IS NOT NULL OR cardinality(emulator_suggestions) = 0)
        AND (emulator_version_id IS NULL
            OR (emulator_target_version_id IS NOT NULL AND emulator_version_id = emulator_target_version_id))
        AND cardinality(emulator_suggestions) <= 32
    ),
    CONSTRAINT launch_options_ck_emulator_game CHECK (emulator_game_id <> game_id),
    CONSTRAINT launch_options_fk_version FOREIGN KEY (version_id, game_id, version_kind)
        REFERENCES versions (id, game_id, kind) ON DELETE RESTRICT,
    CONSTRAINT launch_options_fk_key FOREIGN KEY (game_id, platform, launch_key)
        REFERENCES launch_keys (game_id, platform, launch_key) ON DELETE RESTRICT,
    -- Resolve the descriptor's stable key to a concrete target. An imported
    -- option may also record the original emulator release.
    CONSTRAINT launch_options_fk_emulator FOREIGN KEY (emulator_target_version_id, emulator_game_id, platform, emulator_launch_key)
        REFERENCES launch_options (version_id, game_id, platform, launch_key) ON DELETE RESTRICT,
    CONSTRAINT launch_options_uq_version_key UNIQUE (version_id, game_id, platform, launch_key)
);

CREATE INDEX launch_options_ix_version ON launch_options (version_id, game_id, version_kind);
CREATE INDEX launch_options_ix_key ON launch_options (game_id, platform, launch_key);
CREATE INDEX launch_options_ix_emulator ON launch_options (emulator_target_version_id, emulator_game_id, platform, emulator_launch_key);

CREATE TABLE setup_steps (
    version_id      uuid             NOT NULL,
    step_id         text COLLATE "C" NOT NULL,
    position        integer          NOT NULL,
    platform        integer          NOT NULL,
    executable      text             NOT NULL,
    args            text[]           NOT NULL DEFAULT '{}',
    working_dir     text             NOT NULL DEFAULT '',
    env             jsonb            NOT NULL DEFAULT '{}',
    idempotent      boolean          NOT NULL DEFAULT false,
    legacy_command  text,
    legacy_setup_id text,
    CONSTRAINT setup_steps_pk PRIMARY KEY (version_id, step_id),
    CONSTRAINT setup_steps_uq_position UNIQUE (version_id, position) DEFERRABLE INITIALLY IMMEDIATE,
    CONSTRAINT setup_steps_ck_step_id CHECK (octet_length(step_id) BETWEEN 1 AND 128),
    CONSTRAINT setup_steps_ck_position CHECK (position BETWEEN 0 AND 127),
    CONSTRAINT setup_steps_ck_platform CHECK (platform <> 0),
    CONSTRAINT setup_steps_ck_command CHECK (executable <> '' AND cardinality(args) <= 256 AND jsonb_typeof(env) = 'object'),
    CONSTRAINT setup_steps_fk_version FOREIGN KEY (version_id) REFERENCES versions (id) ON DELETE RESTRICT
);

CREATE TABLE version_dependencies (
    version_id          uuid    NOT NULL,
    required_version_id uuid    NOT NULL,
    position            integer NOT NULL,
    CONSTRAINT version_dependencies_pk PRIMARY KEY (version_id, required_version_id),
    CONSTRAINT version_dependencies_uq_position UNIQUE (version_id, position),
    CONSTRAINT version_dependencies_ck_position CHECK (position BETWEEN 0 AND 7),
    CONSTRAINT version_dependencies_ck_self CHECK (version_id <> required_version_id),
    CONSTRAINT version_dependencies_fk_version FOREIGN KEY (version_id) REFERENCES versions (id) ON DELETE RESTRICT,
    CONSTRAINT version_dependencies_fk_required FOREIGN KEY (required_version_id) REFERENCES versions (id) ON DELETE RESTRICT
);

CREATE INDEX version_dependencies_ix_required ON version_dependencies (required_version_id);

-- Managed paths are relative to DATA. The publisher must resolve them inside a
-- registered managed root. Library paths are relative to the library source.
CREATE TABLE version_sources (
    version_id         uuid             NOT NULL,
    position           integer          NOT NULL,
    library_source_id  uuid,
    root_relative_path text COLLATE "C" NOT NULL,
    CONSTRAINT version_sources_pk PRIMARY KEY (version_id, position),
    CONSTRAINT version_sources_ck_position CHECK (position >= 0),
    CONSTRAINT version_sources_ck_root CHECK (
        (root_relative_path <> '' OR library_source_id IS NOT NULL)
        AND root_relative_path !~ '(^|/)[.]{1,2}(/|$)|^/|/$|//'
    ),
    CONSTRAINT version_sources_fk_version FOREIGN KEY (version_id) REFERENCES versions (id) ON DELETE RESTRICT,
    CONSTRAINT version_sources_fk_library FOREIGN KEY (library_source_id)
        REFERENCES library_sources (id) ON DELETE RESTRICT
);

CREATE INDEX version_sources_ix_library ON version_sources (library_source_id);

CREATE TABLE version_source_files (
    version_id         uuid             NOT NULL,
    manifest_path      text COLLATE "C" NOT NULL,
    source_position    integer          NOT NULL,
    source_path        text COLLATE "C" NOT NULL,
    size               numeric          NOT NULL,
    mtime_ns           numeric          NOT NULL,
    manifest_path_hash bytea            NOT NULL,
    -- Index the verified digest so long paths fit. The exact path remains in
    -- the row and a digest collision fails the same way as a duplicate path.
    CONSTRAINT version_source_files_pk PRIMARY KEY (version_id, manifest_path_hash),
    CONSTRAINT version_source_files_ck_manifest_path CHECK (
        octet_length(manifest_path) BETWEEN 1 AND 4096 AND manifest_path !~ '(^|/)[.]{1,2}(/|$)|^/|/$|//'
    ),
    CONSTRAINT version_source_files_ck_manifest_hash CHECK (manifest_path_hash = sha256(convert_to(manifest_path, 'UTF8'))),
    CONSTRAINT version_source_files_ck_source_path CHECK (source_path <> '' AND source_path !~ '(^|/)[.]{1,2}(/|$)|^/|/$|//'),
    CONSTRAINT version_source_files_ck_size CHECK (size BETWEEN 0 AND 18446744073709551615 AND size = trunc(size)),
    CONSTRAINT version_source_files_ck_mtime CHECK (
        mtime_ns BETWEEN '-170141183460469231731687303715884105728'::numeric
            AND '170141183460469231731687303715884105727'::numeric
        AND mtime_ns = trunc(mtime_ns)
    ),
    CONSTRAINT version_source_files_fk_source FOREIGN KEY (version_id, source_position)
        REFERENCES version_sources (version_id, position) ON DELETE RESTRICT
);

CREATE INDEX version_source_files_ix_source ON version_source_files (version_id, source_position);

-- A deletion marker retains the former game identity after a hard purge.
-- Its entry version is meaningful only in the recorded stream epoch.
CREATE TABLE library_tombstones (
    user_id       uuid          NOT NULL,
    game_id       uuid          NOT NULL,
    epoch         uuid          NOT NULL,
    entry_version numeric NOT NULL,
    CONSTRAINT library_tombstones_pk PRIMARY KEY (user_id, game_id),
    CONSTRAINT library_tombstones_ck_version CHECK (entry_version BETWEEN 1 AND 18446744073709551615 AND entry_version = trunc(entry_version)),
    CONSTRAINT library_tombstones_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

ALTER TABLE users
    ADD COLUMN credential_version numeric NOT NULL DEFAULT 0,
    ADD COLUMN mfa_version numeric NOT NULL DEFAULT 0,
    ADD CONSTRAINT users_ck_credential_version CHECK (credential_version BETWEEN 0 AND 18446744073709551615 AND credential_version = trunc(credential_version)),
    ADD CONSTRAINT users_ck_mfa_version CHECK (mfa_version BETWEEN 0 AND 18446744073709551615 AND mfa_version = trunc(mfa_version));

CREATE TABLE password_credentials (
    user_id        uuid          NOT NULL,
    hash_algorithm text          NOT NULL,
    password_hash  text          NOT NULL,
    revision       numeric NOT NULL DEFAULT 1,
    CONSTRAINT password_credentials_pk PRIMARY KEY (user_id),
    CONSTRAINT password_credentials_ck_algorithm CHECK (hash_algorithm IN ('argon2id', 'argon2i', 'argon2d', 'bcrypt')),
    CONSTRAINT password_credentials_ck_hash CHECK (password_hash <> ''),
    CONSTRAINT password_credentials_ck_revision CHECK (revision BETWEEN 1 AND 18446744073709551615 AND revision = trunc(revision)),
    CONSTRAINT password_credentials_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE TABLE totp_credentials (
    user_id              uuid          NOT NULL,
    encryption_version   integer       NOT NULL,
    encryption_algorithm text          NOT NULL,
    nonce                bytea         NOT NULL,
    ciphertext           bytea         NOT NULL,
    last_step            numeric,
    revision             numeric NOT NULL DEFAULT 1,
    CONSTRAINT totp_credentials_pk PRIMARY KEY (user_id),
    CONSTRAINT totp_credentials_ck_format CHECK (
        encryption_version = 1 AND encryption_algorithm = 'aes-256-gcm'
        AND octet_length(nonce) = 12 AND octet_length(ciphertext) > 16
    ),
    CONSTRAINT totp_credentials_ck_step CHECK (last_step BETWEEN 0 AND 18446744073709551615 AND last_step = trunc(last_step)),
    CONSTRAINT totp_credentials_ck_revision CHECK (revision BETWEEN 1 AND 18446744073709551615 AND revision = trunc(revision)),
    CONSTRAINT totp_credentials_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE TABLE totp_recovery_codes (
    user_id     uuid        NOT NULL,
    code_hash   bytea       NOT NULL,
    consumed_at timestamptz,
    CONSTRAINT totp_recovery_codes_pk PRIMARY KEY (user_id, code_hash),
    CONSTRAINT totp_recovery_codes_ck_hash CHECK (octet_length(code_hash) = 32),
    CONSTRAINT totp_recovery_codes_fk_factor FOREIGN KEY (user_id)
        REFERENCES totp_credentials (user_id) ON DELETE RESTRICT
);

CREATE TABLE passkey_credentials (
    credential_id bytea         NOT NULL,
    user_id       uuid          NOT NULL,
    name          text          NOT NULL,
    rp_id         text          NOT NULL,
    public_key    bytea         NOT NULL,
    sign_count    bigint        NOT NULL,
    revision      numeric NOT NULL DEFAULT 1,
    created_at    timestamptz   NOT NULL DEFAULT now(),
    CONSTRAINT passkey_credentials_pk PRIMARY KEY (credential_id),
    CONSTRAINT passkey_credentials_ck_id CHECK (octet_length(credential_id) BETWEEN 1 AND 1023),
    CONSTRAINT passkey_credentials_ck_key CHECK (octet_length(public_key) > 0),
    CONSTRAINT passkey_credentials_ck_count CHECK (sign_count BETWEEN 0 AND 4294967295),
    CONSTRAINT passkey_credentials_ck_revision CHECK (revision BETWEEN 1 AND 18446744073709551615 AND revision = trunc(revision)),
    CONSTRAINT passkey_credentials_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE INDEX passkey_credentials_ix_user ON passkey_credentials (user_id);

CREATE TABLE external_identities (
    issuer  text COLLATE "C" NOT NULL,
    subject text COLLATE "C" NOT NULL,
    user_id uuid             NOT NULL,
    CONSTRAINT external_identities_pk PRIMARY KEY (issuer, subject),
    CONSTRAINT external_identities_uq_user UNIQUE (issuer, subject, user_id),
    CONSTRAINT external_identities_ck_key CHECK (issuer <> '' AND subject <> ''),
    CONSTRAINT external_identities_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE INDEX external_identities_ix_user ON external_identities (user_id);

CREATE TABLE sessions (
    token_hash               bytea            NOT NULL,
    user_id                  uuid             NOT NULL,
    device_id                uuid,
    identity_issuer          text COLLATE "C",
    identity_subject         text COLLATE "C",
    kind                     text             NOT NULL,
    stage                    text             NOT NULL,
    origin                   text             NOT NULL,
    password_change_required boolean          NOT NULL DEFAULT false,
    recent_auth_at           timestamptz,
    credential_version       numeric    NOT NULL,
    mfa_version              numeric    NOT NULL,
    revocation_version       numeric    NOT NULL,
    created_at               timestamptz      NOT NULL DEFAULT now(),
    idle_expires_at          timestamptz      NOT NULL,
    expires_at               timestamptz      NOT NULL,
    revoked_at               timestamptz,
    CONSTRAINT sessions_pk PRIMARY KEY (token_hash),
    CONSTRAINT sessions_uq_user UNIQUE (token_hash, user_id),
    CONSTRAINT sessions_ck_hash CHECK (octet_length(token_hash) = 32),
    CONSTRAINT sessions_ck_kind CHECK (kind IN ('browser', 'store')),
    CONSTRAINT sessions_ck_stage CHECK (stage IN ('mfa_pending', 'authenticated')),
    CONSTRAINT sessions_ck_origin CHECK (origin <> ''),
    CONSTRAINT sessions_ck_identity CHECK ((identity_issuer IS NULL) = (identity_subject IS NULL)),
    CONSTRAINT sessions_ck_store CHECK (
        (kind = 'store') = (device_id IS NOT NULL)
        AND (kind <> 'store' OR (stage = 'authenticated' AND recent_auth_at IS NULL AND NOT password_change_required))
        AND (recent_auth_at IS NULL OR stage = 'authenticated')
    ),
    CONSTRAINT sessions_ck_versions CHECK (
        credential_version BETWEEN 0 AND 18446744073709551615 AND credential_version = trunc(credential_version)
        AND mfa_version BETWEEN 0 AND 18446744073709551615 AND mfa_version = trunc(mfa_version)
        AND revocation_version BETWEEN 0 AND 18446744073709551615 AND revocation_version = trunc(revocation_version)
    ),
    CONSTRAINT sessions_ck_times CHECK (
        created_at < idle_expires_at AND idle_expires_at <= expires_at
        AND (recent_auth_at IS NULL OR recent_auth_at >= created_at)
        AND (revoked_at IS NULL OR revoked_at >= created_at)
    ),
    CONSTRAINT sessions_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT,
    CONSTRAINT sessions_fk_device FOREIGN KEY (device_id, user_id) REFERENCES devices (id, user_id) ON DELETE RESTRICT,
    CONSTRAINT sessions_fk_identity FOREIGN KEY (identity_issuer, identity_subject, user_id)
        REFERENCES external_identities (issuer, subject, user_id) ON DELETE RESTRICT
);

CREATE INDEX sessions_ix_user ON sessions (user_id);
CREATE INDEX sessions_ix_device ON sessions (device_id, user_id);
CREATE INDEX sessions_ix_identity ON sessions (identity_issuer, identity_subject, user_id);

CREATE TABLE api_tokens (
    id             uuid        NOT NULL,
    token_hash     bytea       NOT NULL,
    display_prefix text        NOT NULL,
    kind           text        NOT NULL,
    user_id        uuid        NOT NULL,
    name           text        NOT NULL,
    permissions    text[]      NOT NULL DEFAULT '{}',
    created_at     timestamptz NOT NULL DEFAULT now(),
    expires_at     timestamptz NOT NULL,
    last_used_at   timestamptz,
    revoked_at     timestamptz,
    CONSTRAINT api_tokens_pk PRIMARY KEY (id),
    CONSTRAINT api_tokens_uq_hash UNIQUE (token_hash),
    CONSTRAINT api_tokens_ck_hash CHECK (octet_length(token_hash) = 32),
    CONSTRAINT api_tokens_ck_prefix CHECK (octet_length(display_prefix) = 8),
    CONSTRAINT api_tokens_ck_kind CHECK (kind IN ('pat', 'svc')),
    CONSTRAINT api_tokens_ck_times CHECK (
        expires_at > created_at AND expires_at <= created_at + interval '8784 hours'
        AND (last_used_at IS NULL OR last_used_at >= created_at)
        AND (revoked_at IS NULL OR revoked_at >= created_at)
    ),
    CONSTRAINT api_tokens_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT
);

CREATE INDEX api_tokens_ix_user ON api_tokens (user_id);

CREATE TABLE invitations (
    id          uuid        NOT NULL,
    code_hash   bytea       NOT NULL,
    admin       boolean     NOT NULL DEFAULT false,
    username    text,
    email       text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    consumed_at timestamptz,
    CONSTRAINT invitations_pk PRIMARY KEY (id),
    CONSTRAINT invitations_uq_hash UNIQUE (code_hash),
    CONSTRAINT invitations_ck_hash CHECK (octet_length(code_hash) = 32),
    CONSTRAINT invitations_ck_times CHECK (
        expires_at > created_at AND (consumed_at IS NULL OR consumed_at >= created_at AND consumed_at < expires_at)
    )
);

CREATE TABLE auth_throttles (
    key_hash     bytea       NOT NULL,
    failures     integer     NOT NULL DEFAULT 0,
    locked_until timestamptz,
    CONSTRAINT auth_throttles_pk PRIMARY KEY (key_hash),
    CONSTRAINT auth_throttles_ck_hash CHECK (octet_length(key_hash) = 32),
    CONSTRAINT auth_throttles_ck_failures CHECK (failures >= 0)
);

CREATE TABLE oidc_auth_flows (
    state_hash           bytea         NOT NULL,
    nonce_hash           bytea         NOT NULL,
    browser_hash         bytea         NOT NULL,
    issuer               text COLLATE "C" NOT NULL,
    purpose              text          NOT NULL,
    user_id              uuid,
    session_hash         bytea,
    credential_version   numeric,
    mfa_version          numeric,
    revocation_version   numeric,
    encryption_version   integer       NOT NULL,
    encryption_algorithm text          NOT NULL,
    verifier_nonce       bytea         NOT NULL,
    verifier_ciphertext  bytea         NOT NULL,
    created_at           timestamptz   NOT NULL DEFAULT now(),
    expires_at           timestamptz   NOT NULL,
    consumed_at          timestamptz,
    CONSTRAINT oidc_auth_flows_pk PRIMARY KEY (state_hash),
    CONSTRAINT oidc_auth_flows_ck_hashes CHECK (
        octet_length(state_hash) = 32 AND octet_length(nonce_hash) = 32 AND octet_length(browser_hash) = 32
    ),
    CONSTRAINT oidc_auth_flows_ck_purpose CHECK (purpose IN ('sign_in', 'link', 'reauth')),
    CONSTRAINT oidc_auth_flows_ck_issuer CHECK (issuer <> ''),
    CONSTRAINT oidc_auth_flows_ck_binding CHECK (
        num_nonnulls(user_id, session_hash, credential_version, mfa_version, revocation_version) IN (0, 5)
        AND ((purpose = 'sign_in') = (user_id IS NULL))
    ),
    CONSTRAINT oidc_auth_flows_ck_versions CHECK (
        credential_version BETWEEN 0 AND 18446744073709551615 AND credential_version = trunc(credential_version)
        AND mfa_version BETWEEN 0 AND 18446744073709551615 AND mfa_version = trunc(mfa_version)
        AND revocation_version BETWEEN 0 AND 18446744073709551615 AND revocation_version = trunc(revocation_version)
    ),
    CONSTRAINT oidc_auth_flows_ck_format CHECK (
        encryption_version = 1 AND encryption_algorithm = 'aes-256-gcm'
        AND octet_length(verifier_nonce) = 12 AND octet_length(verifier_ciphertext) > 16
    ),
    CONSTRAINT oidc_auth_flows_ck_times CHECK (
        expires_at = created_at + interval '10 minutes'
        AND (consumed_at IS NULL OR consumed_at >= created_at AND consumed_at < expires_at)
    ),
    CONSTRAINT oidc_auth_flows_fk_session FOREIGN KEY (session_hash, user_id)
        REFERENCES sessions (token_hash, user_id) ON DELETE RESTRICT
);

CREATE INDEX oidc_auth_flows_ix_session ON oidc_auth_flows (session_hash, user_id);

CREATE TABLE pairing_requests (
    pairing_hash       bytea         NOT NULL,
    user_code_hash     bytea         NOT NULL,
    public_key         bytea         NOT NULL,
    name               text          NOT NULL,
    platform           text          NOT NULL,
    arch               text          NOT NULL,
    client_version     text          NOT NULL,
    state              text          NOT NULL DEFAULT 'pending',
    user_id            uuid,
    credential_version numeric,
    mfa_version        numeric,
    revocation_version numeric,
    device_id          uuid,
    created_at         timestamptz   NOT NULL DEFAULT now(),
    expires_at         timestamptz   NOT NULL,
    completed_at       timestamptz,
    CONSTRAINT pairing_requests_pk PRIMARY KEY (pairing_hash),
    CONSTRAINT pairing_requests_uq_user_code UNIQUE (user_code_hash),
    CONSTRAINT pairing_requests_ck_hashes CHECK (octet_length(pairing_hash) = 32 AND octet_length(user_code_hash) = 32),
    CONSTRAINT pairing_requests_ck_key CHECK (octet_length(public_key) = 32),
    CONSTRAINT pairing_requests_ck_profile CHECK (
        octet_length(name) BETWEEN 1 AND 128 AND octet_length(platform) BETWEEN 1 AND 32
        AND octet_length(arch) BETWEEN 1 AND 32 AND octet_length(client_version) BETWEEN 1 AND 64
    ),
    CONSTRAINT pairing_requests_ck_state CHECK (state IN ('pending', 'approved', 'denied', 'completed')),
    CONSTRAINT pairing_requests_ck_approval CHECK (
        num_nonnulls(user_id, credential_version, mfa_version, revocation_version) IN (0, 4)
        AND ((state IN ('approved', 'completed')) = (user_id IS NOT NULL))
        AND ((state = 'completed') = (device_id IS NOT NULL))
        AND ((device_id IS NULL) = (completed_at IS NULL))
    ),
    CONSTRAINT pairing_requests_ck_versions CHECK (
        credential_version BETWEEN 0 AND 18446744073709551615 AND credential_version = trunc(credential_version)
        AND mfa_version BETWEEN 0 AND 18446744073709551615 AND mfa_version = trunc(mfa_version)
        AND revocation_version BETWEEN 0 AND 18446744073709551615 AND revocation_version = trunc(revocation_version)
    ),
    CONSTRAINT pairing_requests_ck_times CHECK (
        expires_at = created_at + interval '10 minutes'
        AND (completed_at IS NULL OR completed_at >= created_at AND completed_at < expires_at)
    ),
    CONSTRAINT pairing_requests_fk_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT,
    CONSTRAINT pairing_requests_fk_device FOREIGN KEY (device_id, user_id, public_key)
        REFERENCES devices (id, user_id, public_key) ON DELETE RESTRICT
);

CREATE INDEX pairing_requests_ix_user ON pairing_requests (user_id);
CREATE INDEX pairing_requests_ix_device ON pairing_requests (device_id, user_id, public_key);

-- Complete pairing under the same row lock as device registration. A finished
-- request is read-only so a retry can only retrieve the original result.
CREATE FUNCTION protect_pairing_request() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public, pg_temp
AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.state IS DISTINCT FROM 'pending' THEN
            RAISE EXCEPTION 'a new pairing request must be pending' USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    IF NEW.pairing_hash <> OLD.pairing_hash
        OR NEW.user_code_hash <> OLD.user_code_hash
        OR NEW.public_key <> OLD.public_key
        OR ROW(NEW.name, NEW.platform, NEW.arch, NEW.client_version)
            IS DISTINCT FROM ROW(OLD.name, OLD.platform, OLD.arch, OLD.client_version)
        OR NEW.created_at <> OLD.created_at
        OR NEW.expires_at <> OLD.expires_at
        OR OLD.state IN ('denied', 'completed')
        OR (NEW.state = 'completed' AND OLD.state <> 'approved')
        OR (OLD.state = 'approved' AND NEW.state NOT IN ('approved', 'completed', 'denied'))
        OR (OLD.state = 'approved' AND NEW.state IN ('approved', 'completed')
            AND ROW(NEW.user_id, NEW.credential_version, NEW.mfa_version, NEW.revocation_version)
                IS DISTINCT FROM ROW(OLD.user_id, OLD.credential_version, OLD.mfa_version, OLD.revocation_version))
    THEN
        RAISE EXCEPTION 'the pairing request cannot be changed in this way' USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.state = 'completed' THEN
        NEW.completed_at := clock_timestamp();
        IF NEW.completed_at >= OLD.expires_at THEN
            RAISE EXCEPTION 'the pairing request has expired' USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER pairing_requests_protect_binding
    BEFORE INSERT OR UPDATE ON pairing_requests
    FOR EACH ROW EXECUTE FUNCTION protect_pairing_request();

CREATE TABLE device_challenges (
    challenge_hash bytea       NOT NULL,
    device_id      uuid        NOT NULL,
    issued_at      timestamptz NOT NULL,
    expires_at     timestamptz NOT NULL,
    consumed_at    timestamptz,
    CONSTRAINT device_challenges_pk PRIMARY KEY (challenge_hash),
    CONSTRAINT device_challenges_ck_hash CHECK (octet_length(challenge_hash) = 32),
    CONSTRAINT device_challenges_ck_times CHECK (
        expires_at = issued_at + interval '60 seconds'
        AND (consumed_at IS NULL OR consumed_at >= issued_at AND consumed_at < expires_at)
    ),
    CONSTRAINT device_challenges_fk_device FOREIGN KEY (device_id) REFERENCES devices (id) ON DELETE RESTRICT
);

CREATE INDEX device_challenges_ix_device ON device_challenges (device_id);

-- Call after proof verification and the user and device checks, within the
-- transaction issuing the access token. Lock before reading the current time.
CREATE FUNCTION consume_device_challenge(expected_device uuid, expected_hash bytea) RETURNS boolean
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public, pg_temp
AS $$
DECLARE
    checked_at timestamptz;
BEGIN
    PERFORM 1 FROM device_challenges
        WHERE challenge_hash = expected_hash AND device_id = expected_device
        FOR UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    checked_at := clock_timestamp();
    UPDATE device_challenges SET consumed_at = checked_at
        WHERE challenge_hash = expected_hash AND device_id = expected_device
            AND consumed_at IS NULL AND issued_at <= checked_at AND expires_at > checked_at;
    RETURN FOUND;
END;
$$;

CREATE TABLE device_access_tokens (
    token_hash         bytea         NOT NULL,
    device_id          uuid          NOT NULL,
    user_id            uuid          NOT NULL,
    revocation_version numeric NOT NULL,
    capabilities       text[]        NOT NULL DEFAULT '{}',
    created_at         timestamptz   NOT NULL DEFAULT now(),
    expires_at         timestamptz   NOT NULL,
    CONSTRAINT device_access_tokens_pk PRIMARY KEY (token_hash),
    CONSTRAINT device_access_tokens_ck_hash CHECK (octet_length(token_hash) = 32),
    CONSTRAINT device_access_tokens_ck_version CHECK (revocation_version BETWEEN 0 AND 18446744073709551615 AND revocation_version = trunc(revocation_version)),
    CONSTRAINT device_access_tokens_ck_times CHECK (expires_at > created_at),
    CONSTRAINT device_access_tokens_fk_device FOREIGN KEY (device_id, user_id)
        REFERENCES devices (id, user_id) ON DELETE RESTRICT
);

CREATE INDEX device_access_tokens_ix_device ON device_access_tokens (device_id, user_id);
