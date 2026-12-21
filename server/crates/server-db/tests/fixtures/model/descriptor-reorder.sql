-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Fill the remaining launch positions of the emulator from the relationship fixture.
INSERT INTO launch_keys (game_id, platform, launch_key)
SELECT game_id, 1, 'Extra ' || n FROM versions CROSS JOIN generate_series(1, 127) AS n
WHERE name = 'Emulator';

INSERT INTO launch_options (version_id, game_id, platform, launch_key, position, name, executable)
SELECT id, game_id, 1, 'Extra ' || n, n, 'Extra ' || n, 'emu'
FROM versions CROSS JOIN generate_series(1, 127) AS n WHERE name = 'Emulator';

INSERT INTO setup_steps (version_id, step_id, position, platform, executable)
SELECT id, 'Step ' || n, n, 1, 'setup'
FROM versions CROSS JOIN generate_series(0, 127) AS n WHERE name = 'Emulator';

-- Both of the launch options to be swapped have inbound references.
INSERT INTO launch_keys (game_id, platform, launch_key)
SELECT game_id, 1, 'Play alternate' FROM versions WHERE name = 'Original';

INSERT INTO launch_options (version_id, game_id, platform, launch_key, position, name, executable,
    emulator_game_id, emulator_launch_key, emulator_target_version_id)
SELECT original.id, original.game_id, 1, 'Play alternate', 2, 'Alternate', 'play',
    emulator.game_id, 'Extra 1', emulator.id
FROM versions original CROSS JOIN versions emulator
WHERE original.name = 'Original' AND emulator.name = 'Emulator';

WITH manifest AS (
    INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility)
    VALUES (gen_random_uuid(), sha256('manifest'::bytea), 8,
        'application/vnd.impluvium.manifest.v3+protobuf', 'manifest', 'users')
    RETURNING id, sha256, size
)
UPDATE versions SET manifest_object_id = manifest.id, manifest_id = manifest.sha256, manifest_format = 3,
    descriptor_revision = 1, status = 'ready', manifest_size = manifest.size, file_count = 1, total_size = 1, chunk_count = 1
FROM manifest WHERE versions.name = 'Emulator';
