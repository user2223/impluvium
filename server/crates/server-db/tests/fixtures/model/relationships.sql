-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

INSERT INTO users (id, username, username_normalized, email, display_name, updated_at) VALUES
    ('10000000-0000-0000-0000-000000000001', 'Ada', 'ada', 'ada@example.test', 'Ada', now()),
    ('10000000-0000-0000-0000-000000000002', 'Bela', 'bela', 'bela@example.test', 'Bela', now());

INSERT INTO library_sources (id, name, root_path, updated_at)
VALUES ('20000000-0000-0000-0000-000000000001', 'Library', '/library', now());

INSERT INTO games (id, library_source_id, relative_path, kind, name, short_description, description, updated_at) VALUES
    ('30000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'game', 'game', 'Game', '', '', now()),
    ('30000000-0000-0000-0000-000000000002', '20000000-0000-0000-0000-000000000001', 'emu', 'emulator', 'Emulator', '', '', now());

INSERT INTO versions (id, game_id, name, sort_key, kind, updated_at) VALUES
    ('40000000-0000-0000-0000-000000000001', '30000000-0000-0000-0000-000000000001', 'Original', '1', 'game', now()),
    ('40000000-0000-0000-0000-000000000002', '30000000-0000-0000-0000-000000000002', 'Emulator', '1', 'game', now()),
    ('40000000-0000-0000-0000-000000000003', '30000000-0000-0000-0000-000000000001', 'Setup', '2', 'setup_only', now());

INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility, owner_user_id) VALUES
    ('50000000-0000-0000-0000-000000000001', sha256('image one'::bytea), 9, 'image/png', 'game_image', 'public', NULL),
    ('50000000-0000-0000-0000-000000000002', sha256('image two'::bytea), 9, 'image/png', 'game_image', 'public', NULL),
    ('50000000-0000-0000-0000-000000000003', sha256('save one'::bytea), 8, 'application/octet-stream',
        'save_revision', 'owner', '10000000-0000-0000-0000-000000000001'),
    ('50000000-0000-0000-0000-000000000004', sha256('save two'::bytea), 8, 'application/octet-stream',
        'save_revision', 'owner', '10000000-0000-0000-0000-000000000001'),
    ('50000000-0000-0000-0000-000000000005', sha256('screenshot'::bytea), 10, 'image/png',
        'screenshot', 'owner', '10000000-0000-0000-0000-000000000001');

INSERT INTO game_images (game_id, object_id, role, position) VALUES
    ('30000000-0000-0000-0000-000000000001', '50000000-0000-0000-0000-000000000001', 'carousel', 2),
    ('30000000-0000-0000-0000-000000000001', '50000000-0000-0000-0000-000000000002', 'carousel', 1),
    ('30000000-0000-0000-0000-000000000001', '50000000-0000-0000-0000-000000000001', 'carousel', 0),
    ('30000000-0000-0000-0000-000000000001', '50000000-0000-0000-0000-000000000002', 'library', 0);

INSERT INTO save_slots (id, game_id, user_id, slot_index, playtime_hours, legacy_client_id) VALUES
    ('60000000-0000-0000-0000-000000000001', '30000000-0000-0000-0000-000000000001',
        '10000000-0000-0000-0000-000000000001', 0, 0.5, 'legacy-device'),
    ('60000000-0000-0000-0000-000000000002', '30000000-0000-0000-0000-000000000001',
        '10000000-0000-0000-0000-000000000002', 0, 0, NULL);

INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum) VALUES
    ('60000000-0000-0000-0000-000000000001', 1, '10000000-0000-0000-0000-000000000001',
        '50000000-0000-0000-0000-000000000004', sha256('save two'::bytea)),
    ('60000000-0000-0000-0000-000000000001', 0, '10000000-0000-0000-0000-000000000001',
        '50000000-0000-0000-0000-000000000003', sha256('save one'::bytea));

INSERT INTO playtime (game_id, user_id, seconds, created_at, updated_at)
VALUES ('30000000-0000-0000-0000-000000000001', '10000000-0000-0000-0000-000000000001',
        1800, '2026-01-01T10:00:00Z', '2026-01-02T10:00:00Z');

INSERT INTO screenshots (id, game_id, user_id, object_id, private, created_at)
VALUES ('70000000-0000-0000-0000-000000000001', '30000000-0000-0000-0000-000000000001',
        '10000000-0000-0000-0000-000000000001', '50000000-0000-0000-0000-000000000005', true, '2026-01-01T10:00:00Z');

INSERT INTO collections (id, user_id, name, kind) VALUES
    ('80000000-0000-0000-0000-000000000001', '10000000-0000-0000-0000-000000000001', 'First', NULL),
    ('80000000-0000-0000-0000-000000000002', '10000000-0000-0000-0000-000000000001', 'Second', NULL),
    ('80000000-0000-0000-0000-000000000003', '10000000-0000-0000-0000-000000000001', 'Library', 'library'),
    ('80000000-0000-0000-0000-000000000004', '10000000-0000-0000-0000-000000000002', 'Library', 'library');

INSERT INTO collection_entries (collection_id, game_id)
VALUES ('80000000-0000-0000-0000-000000000003', '30000000-0000-0000-0000-000000000001');

INSERT INTO launch_keys (game_id, platform, launch_key) VALUES
    ('30000000-0000-0000-0000-000000000001', 1, 'Play'),
    ('30000000-0000-0000-0000-000000000001', 2, 'Play'),
    ('30000000-0000-0000-0000-000000000002', 1, 'Run');

INSERT INTO launch_options (version_id, game_id, platform, launch_key, position, name, executable, hints, legacy_emulator_suggestions)
VALUES ('40000000-0000-0000-0000-000000000002', '30000000-0000-0000-0000-000000000002', 1,
    'Run', 0, 'Run', 'emu', '{"umu.game_id":"example","umu.store":"example"}', ARRAY['zip', 'rom', 'zip']);

INSERT INTO launch_options (version_id, game_id, platform, launch_key, position, name, executable,
                            args, emulator_game_id, emulator_launch_key, emulator_version_id,
                            emulator_target_version_id, emulator_suggestions) VALUES
    ('40000000-0000-0000-0000-000000000001', '30000000-0000-0000-0000-000000000001', 2,
        'Play', 1, 'Windows', 'play.exe', '{}', NULL, NULL, NULL, NULL, '{}'),
    ('40000000-0000-0000-0000-000000000001', '30000000-0000-0000-0000-000000000001', 1,
        'Play', 0, 'Linux', 'play', ARRAY['first arg', '--second'], '30000000-0000-0000-0000-000000000002',
        'Run', '40000000-0000-0000-0000-000000000002', '40000000-0000-0000-0000-000000000002', ARRAY['Example suggestion']);

INSERT INTO setup_steps (version_id, step_id, position, platform, executable, idempotent)
VALUES ('40000000-0000-0000-0000-000000000003', 'Prepare', 0, 1, 'setup', true);

INSERT INTO version_dependencies (version_id, required_version_id, position)
VALUES ('40000000-0000-0000-0000-000000000001', '40000000-0000-0000-0000-000000000003', 0);

INSERT INTO version_sources (version_id, position, library_source_id, root_relative_path) VALUES
    ('40000000-0000-0000-0000-000000000001', 0, '20000000-0000-0000-0000-000000000001', 'game'),
    ('40000000-0000-0000-0000-000000000001', 1, NULL, 'managed/example');

INSERT INTO version_source_files (version_id, manifest_path, source_position, source_path, size, mtime_ns, manifest_path_hash) VALUES
    ('40000000-0000-0000-0000-000000000001', 'play.exe', 0, 'original.exe', 18446744073709551615, 123456789, sha256('play.exe'::bytea)),
    ('40000000-0000-0000-0000-000000000001', 'play', 1, 'play', 1, -987654321, sha256('play'::bytea));

INSERT INTO game_tags (id, name) VALUES ('90000000-0000-0000-0000-000000000001', 'Co-op');
INSERT INTO game_tag_links (game_id, tag_id)
VALUES ('30000000-0000-0000-0000-000000000001', '90000000-0000-0000-0000-000000000001');

INSERT INTO companies (id, metadata_source, metadata_id, metadata_original_query, name, short_description, description, website)
VALUES ('a0000000-0000-0000-0000-000000000001', 'Manual', 'example', 'Example', 'Example', '', '', '');
INSERT INTO game_companies (game_id, company_id, role) VALUES
    ('30000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000001', 'developer'),
    ('30000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000001', 'publisher');

INSERT INTO game_age_ratings (id, game_id, organization, rating)
VALUES ('b0000000-0000-0000-0000-000000000001', '30000000-0000-0000-0000-000000000001', 'PEGI', '18');

INSERT INTO game_ratings (id, game_id, metadata_source, metadata_id, review_count, review_rating)
VALUES ('b0000000-0000-0000-0000-000000000002', '30000000-0000-0000-0000-000000000001', 'Manual', 'example', 10, 0.8);

INSERT INTO user_groups (id, name, created_at, updated_at)
VALUES ('c0000000-0000-0000-0000-000000000001', 'Family', '2026-01-01T10:00:00Z', '2026-01-02T10:00:00Z');
INSERT INTO user_group_memberships (group_id, user_id)
VALUES ('c0000000-0000-0000-0000-000000000001', '10000000-0000-0000-0000-000000000002');
INSERT INTO banned_age_ratings (id, group_id, organization, rating) VALUES
    ('c0000000-0000-0000-0000-000000000002', 'c0000000-0000-0000-0000-000000000001', 'PEGI', '16'),
    ('c0000000-0000-0000-0000-000000000003', 'c0000000-0000-0000-0000-000000000001', 'PEGI', '18');
