-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- The bytes of a stored object never change after it was published. Another
-- picture is another object, so there are no generations to tell apart.
ALTER TABLE stored_objects DROP COLUMN generation;
