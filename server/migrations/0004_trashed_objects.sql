-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Objects that nothing used any more. The record is gone, and the file waits in
-- the trash for its final removal. This list is all that an interrupted cleanup
-- needs to continue.
CREATE TABLE trashed_objects (
    id         uuid        NOT NULL,
    sha256     bytea       NOT NULL,
    size       numeric     NOT NULL,
    trashed_at timestamptz NOT NULL,
    CONSTRAINT trashed_objects_pk PRIMARY KEY (id),
    CONSTRAINT trashed_objects_ck_sha256 CHECK (octet_length(sha256) = 32),
    CONSTRAINT trashed_objects_ck_size CHECK (size BETWEEN 1 AND 18446744073709551615 AND size = trunc(size))
);
