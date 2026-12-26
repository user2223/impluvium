-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- A folder belongs to one source, also while the source is archived. Entering
-- the folder again brings the source back.
ALTER TABLE library_sources
    ADD CONSTRAINT library_sources_uq_root_path UNIQUE (root_path);
