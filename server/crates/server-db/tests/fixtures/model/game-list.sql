-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Games for the list tests. Every filter has games on both sides, names repeat
-- across ids, and the id order differs from every other order.
INSERT INTO users (id, username, username_normalized, email, display_name, updated_at) VALUES
    ('10000000-0000-0000-0000-000000000001', 'Free', 'free', 'free@example.test', 'Free', now()),
    ('10000000-0000-0000-0000-000000000002', 'Open', 'open', 'open@example.test', 'Open', now()),
    ('10000000-0000-0000-0000-000000000003', 'One', 'one', 'one@example.test', 'One', now()),
    ('10000000-0000-0000-0000-000000000004', 'Two', 'two', 'two@example.test', 'Two', now());
INSERT INTO user_groups (id, name, created_at, updated_at) VALUES
    ('c0000000-0000-0000-0000-000000000001', 'No bans', now(), now()),
    ('c0000000-0000-0000-0000-000000000002', 'Children', now(), now()),
    ('c0000000-0000-0000-0000-000000000003', 'Guests', now(), now());
INSERT INTO user_group_memberships (group_id, user_id) VALUES
    ('c0000000-0000-0000-0000-000000000001', '10000000-0000-0000-0000-000000000002'),
    ('c0000000-0000-0000-0000-000000000002', '10000000-0000-0000-0000-000000000003'),
    ('c0000000-0000-0000-0000-000000000002', '10000000-0000-0000-0000-000000000004'),
    ('c0000000-0000-0000-0000-000000000003', '10000000-0000-0000-0000-000000000004');
INSERT INTO banned_age_ratings (id, group_id, organization, rating) VALUES
    (gen_random_uuid(), 'c0000000-0000-0000-0000-000000000002', 'PEGI', '18'),
    (gen_random_uuid(), 'c0000000-0000-0000-0000-000000000003', 'PEGI', '18'),
    (gen_random_uuid(), 'c0000000-0000-0000-0000-000000000003', 'USK', '16');

INSERT INTO library_sources (id, name, root_path, archived_at, updated_at) VALUES
    ('20000000-0000-0000-0000-000000000001', 'Current', '/current', NULL, now()),
    ('20000000-0000-0000-0000-000000000002', 'Former', '/former', now(), now());

INSERT INTO games (id, library_source_id, relative_path, kind, name, short_description, description,
    released_at, featured, archived_at, created_at, updated_at)
SELECT ('30000000-0000-0000-0000-0000000000' || row.id)::uuid,
    ('20000000-0000-0000-0000-00000000000' || row.source)::uuid, row.id, row.kind, row.name, '',
    row.description, row.released::timestamptz, row.featured, row.archived::timestamptz,
    timestamptz '2026-01-01Z' + row.added * interval '1 day', now()
FROM (VALUES
    ('01', 1, 'game',       'zeta',          'Text', '2020-05-01Z', true,  NULL,          5),
    ('02', 1, 'game',       'Alpha',         '',     '2019-01-01Z', false, NULL,          4),
    ('03', 1, 'game',       'Alpha',         'Text', NULL,          false, NULL,          4),
    ('04', 1, 'game',       'alpha 100%',    'Text', '2019-01-01Z', true,  NULL,          9),
    ('05', 1, 'game',       'under_score',   '',     '1969-12-31Z', false, NULL,          1),
    ('06', 1, 'game',       'back\slash',    'Text', '2021-01-01Z', false, NULL,          2),
    ('07', 1, 'game',       'Ärger über Öl', 'Text', '2018-01-01Z', false, NULL,          8),
    ('08', 1, 'emulator',   'Alpha Emu',     'Text', '2017-01-01Z', false, NULL,          3),
    ('09', 1, 'dependency', 'Runtime',       '',     NULL,          true,  NULL,          7),
    ('10', 1, 'game',       'Hidden alpha',  'Text', '2022-01-01Z', true,  '2026-02-01Z', 6),
    ('11', 2, 'game',       'Former alpha',  '',     '2016-01-01Z', true,  NULL,          0),
    ('12', 1, 'game',       'It''s "quoted"; --', 'Text', '2015-01-01Z', false, NULL,     10)
) AS row (id, source, kind, name, description, released, featured, archived, added);

INSERT INTO game_tags (id, name) VALUES
    ('90000000-0000-0000-0000-000000000001', 'Co-op'),
    ('90000000-0000-0000-0000-000000000002', 'Puzzle');
INSERT INTO game_tag_links (game_id, tag_id)
SELECT ('30000000-0000-0000-0000-0000000000' || row.game)::uuid,
    ('90000000-0000-0000-0000-00000000000' || row.tag)::uuid
FROM (VALUES ('01', 1), ('01', 2), ('02', 1), ('04', 2), ('08', 1), ('10', 1), ('11', 2)) AS row (game, tag);

INSERT INTO companies (id, metadata_source, metadata_id, metadata_original_query, name, short_description, description, website) VALUES
    ('a0000000-0000-0000-0000-000000000001', 'Manual', '1', '', 'Studio', '', '', ''),
    ('a0000000-0000-0000-0000-000000000002', 'Manual', '2', '', 'House', '', '', '');
INSERT INTO game_companies (game_id, company_id, role)
SELECT ('30000000-0000-0000-0000-0000000000' || row.game)::uuid,
    ('a0000000-0000-0000-0000-00000000000' || row.company)::uuid, row.role
FROM (VALUES
    ('01', 1, 'developer'), ('01', 1, 'publisher'), ('02', 1, 'developer'), ('02', 2, 'publisher'),
    ('04', 1, 'publisher'), ('08', 2, 'developer'), ('10', 1, 'developer'), ('11', 1, 'publisher')
) AS row (game, company, role);

INSERT INTO game_age_ratings (id, game_id, organization, rating)
SELECT gen_random_uuid(), ('30000000-0000-0000-0000-0000000000' || row.game)::uuid, row.organization, row.rating
FROM (VALUES
    ('01', 'PEGI', '18'), ('01', 'USK', '12'), ('02', 'PEGI', '7'), ('04', 'USK', '16'),
    -- The same code from another organization is not banned.
    ('05', 'ESRB', '18'), ('08', 'PEGI', '3'), ('10', 'PEGI', '3'), ('11', 'USK', '16')
) AS row (game, organization, rating);

INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility) VALUES
    ('50000000-0000-0000-0000-000000000001', sha256('one'::bytea), 3, 'image/png', 'game_image', 'public'),
    ('50000000-0000-0000-0000-000000000002', sha256('two'::bytea), 3, 'image/png', 'game_image', 'public');
INSERT INTO game_images (game_id, object_id, role, position)
SELECT ('30000000-0000-0000-0000-0000000000' || row.game)::uuid,
    ('50000000-0000-0000-0000-00000000000' || row.object)::uuid, row.role, row.position
FROM (VALUES
    ('01', 2, 'carousel', 0), ('01', 1, 'carousel', 1), ('01', 1, 'library', 0),
    -- Images in the other list leave the carousel empty.
    ('02', 1, 'library', 0), ('07', 1, 'carousel', 0), ('10', 1, 'carousel', 0)
) AS row (game, object, role, position);

INSERT INTO versions (id, game_id, name, sort_key, kind, archived_at, updated_at)
SELECT ('40000000-0000-0000-0000-0000000000' || row.id)::uuid,
    ('30000000-0000-0000-0000-0000000000' || row.game)::uuid, row.id, row.id, row.kind,
    row.archived::timestamptz, now()
FROM (VALUES
    ('01', '01', 'game', NULL), ('02', '02', 'setup_only', NULL), ('03', '04', 'game', NULL),
    -- The only version is archived, so the game counts as one without versions.
    ('04', '05', 'game', '2026-02-01Z'),
    ('05', '08', 'game', NULL), ('06', '10', 'game', NULL), ('07', '11', 'game', NULL),
    ('08', '04', 'game', '2026-02-01Z')
) AS row (id, game, kind, archived);
INSERT INTO launch_keys (game_id, platform, launch_key)
SELECT ('30000000-0000-0000-0000-0000000000' || row.game)::uuid, row.platform, 'Play'
FROM (VALUES ('01', 1), ('01', 2), ('04', 2), ('04', 3), ('05', 1), ('08', 1), ('10', 1), ('11', 2)) AS row (game, platform);
INSERT INTO launch_options (version_id, game_id, platform, launch_key, position, name, executable)
SELECT ('40000000-0000-0000-0000-0000000000' || row.version)::uuid,
    ('30000000-0000-0000-0000-0000000000' || row.game)::uuid, row.platform, 'Play', row.position, 'Play', 'play'
FROM (VALUES
    ('01', '01', 1, 0), ('01', '01', 2, 1), ('03', '04', 2, 0), ('08', '04', 3, 0), ('04', '05', 1, 0),
    ('05', '08', 1, 0), ('06', '10', 1, 0), ('07', '11', 2, 0)
) AS row (version, game, platform, position);
INSERT INTO setup_steps (version_id, step_id, position, platform, executable)
VALUES ('40000000-0000-0000-0000-000000000002', 'Prepare', 0, 3, 'setup');
