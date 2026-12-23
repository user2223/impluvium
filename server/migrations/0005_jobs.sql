-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- Work that the server does in the background. A job that is still marked as
-- running when its worker is idle was interrupted.
CREATE TABLE jobs (
    id         uuid        NOT NULL,
    kind       text        NOT NULL,
    key        text        NOT NULL,
    payload    jsonb       NOT NULL,
    state      text        NOT NULL DEFAULT 'waiting',
    attempts   integer     NOT NULL DEFAULT 0,
    progress   smallint    NOT NULL DEFAULT 0,
    error      jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    ended_at   timestamptz,
    CONSTRAINT jobs_pk PRIMARY KEY (id),
    CONSTRAINT jobs_ck_payload CHECK (jsonb_typeof(payload) = 'object'),
    CONSTRAINT jobs_ck_state CHECK (state IN ('waiting', 'running', 'succeeded', 'failed')),
    CONSTRAINT jobs_ck_progress CHECK (progress BETWEEN 0 AND 100),
    CONSTRAINT jobs_ck_error CHECK ((state = 'failed') = (error IS NOT NULL)),
    CONSTRAINT jobs_ck_times CHECK (
        (state = 'waiting') = (started_at IS NULL)
        AND (state IN ('succeeded', 'failed')) = (ended_at IS NOT NULL))
);

-- At most one job of a kind and key is open.
CREATE UNIQUE INDEX jobs_uq_open ON jobs (kind, key) WHERE state IN ('waiting', 'running');

CREATE TABLE job_log_lines (
    job_id    uuid        NOT NULL,
    line      integer     NOT NULL,
    logged_at timestamptz NOT NULL,
    level     text        NOT NULL,
    message   text        NOT NULL,
    CONSTRAINT job_log_lines_pk PRIMARY KEY (job_id, line),
    CONSTRAINT job_log_lines_ck_level CHECK (level IN ('info', 'warn', 'error')),
    CONSTRAINT job_log_lines_fk_job FOREIGN KEY (job_id) REFERENCES jobs (id) ON DELETE RESTRICT
);
