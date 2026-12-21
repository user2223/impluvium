-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- These cases exercise the database boundary after source verification. The
-- payload bytes and sidecars live outside PostgreSQL. Only an independently
-- verified object can supply the object row used here.
DO $$
DECLARE
    game constant uuid := '30000000-0000-0000-0000-000000000001';
    owner_id constant uuid := '10000000-0000-0000-0000-000000000001';
    other_user constant uuid := '10000000-0000-0000-0000-000000000002';
    slot constant uuid := '60000000-0000-0000-0000-000000000001';
    save_object constant uuid := '50000000-0000-0000-0000-000000000003';
    digest constant bytea := sha256('save one'::bytea);
    unverified_object uuid;
BEGIN
    -- MissingObjectFile and MissingObjectSidecar. Each is a distinct source ID
    -- for which verification cannot produce an object row.
    FOREACH unverified_object IN ARRAY ARRAY[
        '50000000-0000-0000-0000-000000000010'::uuid,
        '50000000-0000-0000-0000-000000000011'::uuid
    ] LOOP
        BEGIN
            INSERT INTO game_images VALUES (game, unverified_object, 'carousel', 3);
            RAISE EXCEPTION 'a reference to unverified source material was accepted';
        EXCEPTION WHEN foreign_key_violation THEN
        END;
    END LOOP;

    -- ConflictingObjectMetadata. A second sidecar cannot replace an owner's
    -- verified object record by inserting a contradictory claim.
    BEGIN
        INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility, owner_user_id)
        VALUES (save_object, digest, 8, 'application/octet-stream', 'save_revision', 'public', other_user);
        RAISE EXCEPTION 'a conflicting object identity was accepted';
    EXCEPTION WHEN unique_violation THEN
    END;

    -- InvalidId.
    BEGIN
        INSERT INTO game_images VALUES (game, 'invalid-id', 'carousel', 3);
        RAISE EXCEPTION 'an invalid object ID was accepted';
    EXCEPTION WHEN invalid_text_representation THEN
    END;

    -- MissingReference. The UUID is valid but names no game.
    BEGIN
        INSERT INTO collection_entries VALUES
            ('80000000-0000-0000-0000-000000000003', '30000000-0000-0000-0000-000000000010');
        RAISE EXCEPTION 'a collection entry with no game was accepted';
    EXCEPTION WHEN foreign_key_violation THEN
    END;

    -- HistoryLengthMismatch. Preserve the unmatched tail for review. Both
    -- directions must fail if an attempt is made to write an incomplete pair.
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum) VALUES
            (slot, 2, owner_id, save_object, digest),
            (slot, 3, owner_id, save_object, NULL);
        RAISE EXCEPTION 'a save object without a checksum was accepted';
    EXCEPTION WHEN not_null_violation THEN
    END;
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
        VALUES (slot, 2, owner_id, NULL, digest);
        RAISE EXCEPTION 'a checksum without a save object was accepted';
    EXCEPTION WHEN not_null_violation THEN
    END;

    -- ChecksumMismatch. The submitted digest is well-formed but belongs to
    -- other bytes, so it cannot bind to the verified object.
    BEGIN
        INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
        VALUES (slot, 2, owner_id, save_object, sha256('different bytes'::bytea));
        RAISE EXCEPTION 'a revision with the wrong checksum was accepted';
    EXCEPTION WHEN foreign_key_violation THEN
    END;

    -- UsernameNormalizationCollision. Accounts without credentials are valid.
    BEGIN
        INSERT INTO users (id, username, username_normalized, email, display_name, updated_at)
        VALUES (gen_random_uuid(), 'ADA', 'ada', 'ada2@example.test', 'Ada', now());
        RAISE EXCEPTION 'a duplicate normalized username was accepted';
    EXCEPTION WHEN unique_violation THEN
    END;

    IF (SELECT count(*) FROM save_slot_revisions WHERE slot_id = slot) <> 2
        OR (SELECT count(*) FROM game_images WHERE game_id = game) <> 4
        OR (SELECT count(*) FROM users) <> 2
    THEN
        RAISE EXCEPTION 'a rejected conflict changed the valid product rows';
    END IF;
END;
$$;
