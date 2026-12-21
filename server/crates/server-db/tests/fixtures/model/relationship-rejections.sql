-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

DO $$
DECLARE
    game constant uuid := '30000000-0000-0000-0000-000000000001';
    emulator_game constant uuid := '30000000-0000-0000-0000-000000000002';
    game_version constant uuid := '40000000-0000-0000-0000-000000000001';
    emulator_version constant uuid := '40000000-0000-0000-0000-000000000002';
    setup_version constant uuid := '40000000-0000-0000-0000-000000000003';
    image constant uuid := '50000000-0000-0000-0000-000000000001';
    save_object constant uuid := '50000000-0000-0000-0000-000000000003';
    save_owner constant uuid := '10000000-0000-0000-0000-000000000001';
    other_user constant uuid := '10000000-0000-0000-0000-000000000002';
    slot constant uuid := '60000000-0000-0000-0000-000000000001';
    other_slot constant uuid := '60000000-0000-0000-0000-000000000002';
    digest constant bytea := sha256('save one'::bytea);
    screenshot constant uuid := '50000000-0000-0000-0000-000000000005';
    public_screenshot constant uuid := '50000000-0000-0000-0000-000000000006';
    failed_constraint text;
BEGIN
    BEGIN
        INSERT INTO game_images VALUES (game, image, 'icon', 3);
        RAISE EXCEPTION 'a role reserved for a different image field was accepted';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        INSERT INTO game_images VALUES (game, image, 'carousel', -1);
        RAISE EXCEPTION 'a negative image position was accepted';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        INSERT INTO game_images VALUES (game, image, 'carousel', 0);
        RAISE EXCEPTION 'a duplicate image position was accepted';
    EXCEPTION WHEN unique_violation THEN
    END;
    BEGIN
        INSERT INTO save_slots (id, game_id, user_id, slot_index)
        VALUES (gen_random_uuid(), game, save_owner, 0);
        RAISE EXCEPTION 'a duplicate logical save slot was accepted';
    EXCEPTION WHEN unique_violation THEN
    END;
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
        VALUES (other_slot, 0, save_owner, save_object, digest);
        RAISE EXCEPTION 'a revision was accepted in another user''s slot';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
        VALUES (other_slot, 0, other_user, save_object, digest);
        RAISE EXCEPTION 'another user''s save object was accepted';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
        VALUES (slot, 18446744073709551616, save_owner, save_object, digest);
        RAISE EXCEPTION 'a revision outside the u64 range was accepted';
    EXCEPTION WHEN check_violation THEN
    END;
    INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
    VALUES (slot, 18446744073709551615, save_owner, save_object, digest);
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
        VALUES (slot, 2.1, save_owner, save_object, digest);
        RAISE EXCEPTION 'a fractional revision was rounded';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
        VALUES (slot, 18446744073709551615, save_owner, save_object, digest);
        RAISE EXCEPTION 'a duplicate revision was accepted';
    EXCEPTION WHEN unique_violation THEN
    END;
    BEGIN
        UPDATE save_slot_revisions SET seq = 2 WHERE slot_id = slot AND seq = 0;
        RAISE EXCEPTION 'a stored revision was rewritten';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        UPDATE stored_objects SET sha256 = sha256('different bytes'::bytea) WHERE id = save_object;
        RAISE EXCEPTION 'a referenced object digest was rewritten';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO collections (id, user_id, name, kind) VALUES (gen_random_uuid(), save_owner, 'Duplicate', 'library');
        RAISE EXCEPTION 'a second library collection for the same user was accepted';
    EXCEPTION WHEN unique_violation THEN
    END;
    BEGIN
        INSERT INTO collections (id, user_id, name, kind) VALUES (gen_random_uuid(), save_owner, 'Invalid', 'default');
        RAISE EXCEPTION 'an unknown collection kind was accepted';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        INSERT INTO launch_options (version_id, game_id, platform, launch_key, position, name, executable)
        VALUES (game_version, emulator_game, 1, 'Run', 2, 'Invalid', 'emu');
        RAISE EXCEPTION 'a launch option used another game''s version';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO launch_options (version_id, game_id, version_kind, platform, launch_key, position, name, executable)
        VALUES (setup_version, game, 'setup_only', 1, 'Play', 0, 'Invalid', 'game');
        RAISE EXCEPTION 'a setup-only version accepted a launch option';
    EXCEPTION WHEN check_violation THEN
        GET STACKED DIAGNOSTICS failed_constraint = CONSTRAINT_NAME;
        IF failed_constraint IS DISTINCT FROM 'launch_options_ck_version_kind' THEN
            RAISE;
        END IF;
    END;
    INSERT INTO launch_keys VALUES (emulator_game, 1, 'Bare'), (game, 1, 'Alternate');
    BEGIN
        INSERT INTO launch_options (version_id, game_id, platform, launch_key, position, name, executable,
            emulator_game_id, emulator_launch_key, emulator_target_version_id)
        VALUES (game_version, game, 1, 'Alternate', 2, 'Invalid', 'game', emulator_game, 'Bare', emulator_version);
        RAISE EXCEPTION 'a bare launch key was accepted as an emulator target';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        UPDATE launch_options
        SET emulator_game_id = game, emulator_launch_key = 'Play',
            emulator_target_version_id = game_version, emulator_version_id = NULL
        WHERE version_id = game_version AND platform = 1;
        RAISE EXCEPTION 'a launch option used its own game as an emulator';
    EXCEPTION WHEN check_violation THEN
        GET STACKED DIAGNOSTICS failed_constraint = CONSTRAINT_NAME;
        IF failed_constraint IS DISTINCT FROM 'launch_options_ck_emulator_game' THEN
            RAISE;
        END IF;
    END;
    BEGIN
        INSERT INTO version_dependencies (version_id, required_version_id, position) VALUES (game_version, game_version, 1);
        RAISE EXCEPTION 'a self dependency was accepted';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        INSERT INTO version_source_files VALUES (game_version, 'other-file', 2, 'file', 1, 0, sha256('other-file'::bytea));
        RAISE EXCEPTION 'a manifest file with no physical layer was accepted';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO version_source_files VALUES (emulator_version, 'other-file', 0, 'file', 1, 0, sha256('other-file'::bytea));
        RAISE EXCEPTION 'a manifest file used another version''s physical layer';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO version_source_files VALUES (game_version, 'play.exe', 1, 'file', 1, 0, sha256('play.exe'::bytea));
        RAISE EXCEPTION 'a second binding for the same manifest entry was accepted';
    EXCEPTION WHEN unique_violation THEN
    END;

    INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility, owner_user_id)
    VALUES (public_screenshot, sha256('public image'::bytea), 12, 'image/png', 'screenshot', 'public', save_owner);
    BEGIN
        INSERT INTO screenshots (id, game_id, user_id, object_id, private)
        VALUES (gen_random_uuid(), game, other_user, screenshot, true);
        RAISE EXCEPTION 'a screenshot accepted an object with a different owner';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO screenshots (id, game_id, user_id, object_id, private)
        VALUES (gen_random_uuid(), game, save_owner, save_object, true);
        RAISE EXCEPTION 'a screenshot accepted an object with a different purpose';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        INSERT INTO screenshots (id, game_id, user_id, object_id, private, object_visibility)
        VALUES (gen_random_uuid(), game, save_owner, public_screenshot, true, 'public');
        RAISE EXCEPTION 'a private screenshot accepted public visibility';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        INSERT INTO screenshots (id, game_id, user_id, object_id, private)
        VALUES (gen_random_uuid(), game, save_owner, public_screenshot, true);
        RAISE EXCEPTION 'a private screenshot accepted a public object';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        UPDATE stored_objects SET visibility = 'public' WHERE id = screenshot;
        RAISE EXCEPTION 'a private screenshot object became public';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        UPDATE stored_objects SET owner_user_id = other_user WHERE id = screenshot;
        RAISE EXCEPTION 'a screenshot object changed owner';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    BEGIN
        UPDATE stored_objects SET purpose = 'game_image' WHERE id = screenshot;
        RAISE EXCEPTION 'a screenshot object changed purpose';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
END;
$$;
