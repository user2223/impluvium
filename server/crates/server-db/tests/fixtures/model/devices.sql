-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

INSERT INTO users (id, username, username_normalized, email, display_name, updated_at) VALUES
    ('10000000-0000-0000-0000-000000000001', 'Ada', 'ada', 'ada@example.test', 'Ada', now()),
    ('10000000-0000-0000-0000-000000000002', 'Bela', 'bela', 'bela@example.test', 'Bela', now());

INSERT INTO devices (id, user_id, public_key, name, platform, arch, client_version) VALUES
    ('d0000000-0000-0000-0000-000000000001', '10000000-0000-0000-0000-000000000001',
        sha256('first public key'::bytea), 'First device', 'linux', 'x86_64', '1'),
    ('d0000000-0000-0000-0000-000000000002', '10000000-0000-0000-0000-000000000001',
        sha256('second public key'::bytea), 'Second device', 'linux', 'x86_64', '1');

INSERT INTO device_challenges (challenge_hash, device_id, issued_at, expires_at) VALUES
    (sha256('open'::bytea), 'd0000000-0000-0000-0000-000000000001', now(), now() + interval '60 seconds'),
    (sha256('expired'::bytea), 'd0000000-0000-0000-0000-000000000001', now() - interval '60 seconds', now());

INSERT INTO pairing_requests (pairing_hash, user_code_hash, public_key, name, platform, arch, client_version, expires_at)
VALUES (sha256('request'::bytea), sha256('code'::bytea), sha256('first public key'::bytea),
    'First device', 'linux', 'x86_64', '1', now() + interval '10 minutes');

DO $$
DECLARE
    attempted_state text;
    field text;
BEGIN
    IF consume_device_challenge('d0000000-0000-0000-0000-000000000002', sha256('open'::bytea))
        OR consume_device_challenge('d0000000-0000-0000-0000-000000000001', sha256('expired'::bytea))
    THEN
        RAISE EXCEPTION 'a foreign or expired challenge was consumed';
    END IF;
    FOREACH attempted_state IN ARRAY ARRAY['approved', 'completed'] LOOP
        BEGIN
            INSERT INTO pairing_requests (pairing_hash, user_code_hash, public_key, name, platform, arch,
                client_version, expires_at, state, user_id, credential_version, mfa_version, revocation_version,
                device_id, completed_at)
            SELECT sha256(attempted_state::bytea), sha256((attempted_state || ' code')::bytea), public_key, name,
                platform, arch, client_version, expires_at, attempted_state,
                '10000000-0000-0000-0000-000000000001', 0, 0, 0,
                CASE WHEN attempted_state = 'completed' THEN 'd0000000-0000-0000-0000-000000000001'::uuid END,
                CASE WHEN attempted_state = 'completed' THEN now() END
            FROM pairing_requests;
            RAISE EXCEPTION 'a new pairing request entered state %', attempted_state;
        EXCEPTION WHEN check_violation THEN
        END;
    END LOOP;
    BEGIN
        UPDATE pairing_requests SET state = 'completed', completed_at = now(),
            user_id = '10000000-0000-0000-0000-000000000001', credential_version = 0, mfa_version = 0,
            revocation_version = 0, device_id = 'd0000000-0000-0000-0000-000000000001';
        RAISE EXCEPTION 'a pending pairing skipped approval';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        UPDATE pairing_requests SET public_key = sha256('replacement key'::bytea);
        RAISE EXCEPTION 'a pairing request changed public key';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        UPDATE pairing_requests SET state = 'expired';
        RAISE EXCEPTION 'a derived expiry state was accepted as a stored state';
    EXCEPTION WHEN check_violation THEN
    END;
    BEGIN
        UPDATE pairing_requests SET state = 'approved';
        RAISE EXCEPTION 'an approval without bound revisions was accepted';
    EXCEPTION WHEN check_violation THEN
    END;

    UPDATE pairing_requests SET state = 'approved', user_id = '10000000-0000-0000-0000-000000000001',
        credential_version = 0, mfa_version = 0, revocation_version = 0;
    FOREACH field IN ARRAY ARRAY['name', 'platform', 'arch', 'client_version'] LOOP
        BEGIN
            EXECUTE format('UPDATE pairing_requests SET %I = %L', field, 'changed');
            RAISE EXCEPTION 'approved pairing profile field % changed', field;
        EXCEPTION WHEN check_violation THEN
        END;
    END LOOP;
    BEGIN
        UPDATE pairing_requests SET user_id = '10000000-0000-0000-0000-000000000002';
        RAISE EXCEPTION 'an approved pairing changed user';
    EXCEPTION WHEN check_violation THEN
    END;
    FOREACH field IN ARRAY ARRAY['credential_version', 'mfa_version', 'revocation_version'] LOOP
        BEGIN
            EXECUTE format('UPDATE pairing_requests SET %I = 1', field);
            RAISE EXCEPTION 'approved pairing revision field % changed', field;
        EXCEPTION WHEN check_violation THEN
        END;
    END LOOP;
    BEGIN
        UPDATE pairing_requests SET state = 'completed', completed_at = now(),
            device_id = 'd0000000-0000-0000-0000-000000000002';
        RAISE EXCEPTION 'pairing registered a different public key';
    EXCEPTION WHEN foreign_key_violation THEN
    END;
    UPDATE pairing_requests SET state = 'completed', completed_at = expires_at,
        device_id = 'd0000000-0000-0000-0000-000000000001';
    IF EXISTS (SELECT 1 FROM pairing_requests WHERE completed_at IS NULL OR completed_at <= created_at) THEN
        RAISE EXCEPTION 'pairing did not record the time of completion';
    END IF;

    BEGIN
        UPDATE pairing_requests SET state = 'approved', completed_at = NULL, device_id = NULL;
        RAISE EXCEPTION 'a completed pairing was reopened';
    EXCEPTION WHEN check_violation THEN
    END;
END;
$$;
