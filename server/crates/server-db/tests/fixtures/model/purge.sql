-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Extends relationships.sql: a second library that shares an image and its
-- players with the first, and every kind of record an account can have.

INSERT INTO library_sources (id, name, root_path, updated_at)
VALUES ('20000000-0000-0000-0000-000000000002', 'Second', '/second', now());
INSERT INTO games (id, library_source_id, relative_path, name, short_description, description, icon_object_id, updated_at)
VALUES ('30000000-0000-0000-0000-000000000003', '20000000-0000-0000-0000-000000000002', 'other', 'Other', '', '',
    '50000000-0000-0000-0000-000000000001', now());
INSERT INTO versions (id, game_id, name, sort_key, updated_at)
VALUES ('40000000-0000-0000-0000-000000000004', '30000000-0000-0000-0000-000000000003', 'First', '1', now());
INSERT INTO version_sources (version_id, position, library_source_id, root_relative_path)
VALUES ('40000000-0000-0000-0000-000000000004', 0, '20000000-0000-0000-0000-000000000002', 'other');
INSERT INTO version_source_files (version_id, manifest_path, source_position, source_path, size, mtime_ns, manifest_path_hash)
VALUES ('40000000-0000-0000-0000-000000000004', 'play', 0, 'play', 1, 1, sha256('play'::bytea));
INSERT INTO game_images (game_id, object_id, role, position)
VALUES ('30000000-0000-0000-0000-000000000003', '50000000-0000-0000-0000-000000000002', 'carousel', 0);
INSERT INTO game_tag_links (game_id, tag_id)
VALUES ('30000000-0000-0000-0000-000000000003', '90000000-0000-0000-0000-000000000001');
INSERT INTO save_slots (id, game_id, user_id, slot_index)
SELECT gen_random_uuid(), '30000000-0000-0000-0000-000000000003', id, 0 FROM users;
INSERT INTO playtime (game_id, user_id, seconds, updated_at)
SELECT '30000000-0000-0000-0000-000000000003', id, 7, now() FROM users;
INSERT INTO collection_entries (collection_id, game_id)
SELECT id, '30000000-0000-0000-0000-000000000003' FROM collections WHERE kind = 'library';

INSERT INTO user_group_memberships (group_id, user_id)
SELECT 'c0000000-0000-0000-0000-000000000001', id FROM users WHERE username = 'Ada';
INSERT INTO library_tombstones (user_id, game_id, epoch, entry_version)
SELECT id, gen_random_uuid(), gen_random_uuid(), 1 FROM users;
INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility, owner_user_id)
SELECT gen_random_uuid(), sha256(username::bytea), 1, 'image/png', 'avatar', 'users', id FROM users;
UPDATE users SET avatar_object_id = (
    SELECT o.id FROM stored_objects o WHERE o.purpose = 'avatar' AND o.owner_user_id = users.id
);
-- Not a personal object: it stays visible when its owner is deleted.
INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility, owner_user_id)
SELECT gen_random_uuid(), sha256(username::bytea), 1, 'image/png', 'article_image', 'public', id FROM users;
INSERT INTO articles (id, title, description, content, image_object_id, author_id)
SELECT gen_random_uuid(), u.username, '', '', o.id, u.id
FROM users u JOIN stored_objects o ON o.owner_user_id = u.id AND o.purpose = 'article_image';

INSERT INTO password_credentials (user_id, hash_algorithm, password_hash) SELECT id, 'argon2id', 'hash' FROM users;
INSERT INTO totp_credentials (user_id, encryption_version, encryption_algorithm, nonce, ciphertext)
SELECT id, 1, 'aes-256-gcm', substr(sha256(username::bytea), 1, 12), sha256(username::bytea) FROM users;
INSERT INTO totp_recovery_codes (user_id, code_hash) SELECT id, sha256(username::bytea) FROM users;
INSERT INTO passkey_credentials (credential_id, user_id, name, rp_id, public_key, sign_count)
SELECT sha256(username::bytea), id, 'Key', 'example.test', sha256(username::bytea), 0 FROM users;
INSERT INTO external_identities (issuer, subject, user_id) SELECT 'https://id.example.test', username, id FROM users;

INSERT INTO devices (id, user_id, public_key, name, platform, arch, client_version)
SELECT gen_random_uuid(), id, sha256(username::bytea), 'Device', 'linux', 'x86_64', '1' FROM users;
UPDATE save_slots s SET last_used_device_id = d.id FROM devices d WHERE d.user_id = s.user_id;
INSERT INTO device_challenges (challenge_hash, device_id, issued_at, expires_at)
SELECT sha256(id::text::bytea), id, now(), now() + interval '60 seconds' FROM devices;
INSERT INTO device_access_tokens (token_hash, device_id, user_id, revocation_version, expires_at)
SELECT sha256(id::text::bytea), id, user_id, 0, now() + interval '1 hour' FROM devices;
INSERT INTO pairing_requests (pairing_hash, user_code_hash, public_key, name, platform, arch, client_version, expires_at)
SELECT sha256(public_key), sha256(sha256(public_key)), public_key, name, platform, arch, client_version,
    now() + interval '10 minutes'
FROM devices;
UPDATE pairing_requests p SET state = 'approved', user_id = d.user_id, credential_version = 0, mfa_version = 0,
    revocation_version = 0
FROM devices d WHERE d.public_key = p.public_key;
UPDATE pairing_requests p SET state = 'completed', device_id = d.id, completed_at = now()
FROM devices d WHERE d.public_key = p.public_key;

INSERT INTO sessions (token_hash, user_id, identity_issuer, identity_subject, kind, stage, origin, credential_version,
    mfa_version, revocation_version, idle_expires_at, expires_at)
SELECT sha256(id::text::bytea), id, 'https://id.example.test', username, 'browser', 'authenticated',
    'https://example.test', 0, 0, 0, now() + interval '1 hour', now() + interval '1 day'
FROM users;
INSERT INTO sessions (token_hash, user_id, device_id, kind, stage, origin, credential_version, mfa_version,
    revocation_version, idle_expires_at, expires_at)
SELECT sha256(id::text::bytea), user_id, id, 'store', 'authenticated', 'https://example.test', 0, 0, 0,
    now() + interval '1 hour', now() + interval '1 day'
FROM devices;
INSERT INTO oidc_auth_flows (state_hash, nonce_hash, browser_hash, issuer, purpose, user_id, session_hash,
    credential_version, mfa_version, revocation_version, encryption_version, encryption_algorithm,
    verifier_nonce, verifier_ciphertext, expires_at)
SELECT token_hash, token_hash, token_hash, 'https://id.example.test', 'reauth', user_id, token_hash, 0, 0, 0, 1,
    'aes-256-gcm', substr(token_hash, 1, 12), token_hash, now() + interval '10 minutes'
FROM sessions WHERE kind = 'browser';
INSERT INTO api_tokens (id, token_hash, display_prefix, kind, user_id, name, expires_at)
SELECT gen_random_uuid(), sha256(id::text::bytea), 'aaaaaaaa', 'pat', id, 'Token', now() + interval '1 day' FROM users;
