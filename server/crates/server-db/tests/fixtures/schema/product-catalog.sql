-- SPDX-FileCopyrightText: 2026 the impluvium contributors
-- SPDX-License-Identifier: AGPL-3.0-only

-- PostgreSQL 18 adds NOT NULL entries to pg_constraint. Column nullability
-- records the same property on all supported majors.
-- Regenerate the transcribed product-catalog.txt from a migrated database.
SELECT rtrim(entry) FROM (
    SELECT concat('extension ', e.extname, ' in ', n.nspname) AS entry
    FROM pg_extension e
    JOIN pg_namespace n ON n.oid = e.extnamespace
    WHERE e.extname <> 'plpgsql'

    UNION ALL
    SELECT concat('enum ', t.typname, ' (',
                  string_agg(v.enumlabel, ', ' ORDER BY v.enumsortorder), ')')
    FROM pg_type t
    JOIN pg_namespace n ON n.oid = t.typnamespace AND n.nspname = 'public'
    JOIN pg_enum v ON v.enumtypid = t.oid
    GROUP BY t.oid, t.typname

    UNION ALL
    SELECT concat('relation ', c.relkind::text, ' ', c.relname,
                  ' persistence=', c.relpersistence::text,
                  ' rls=', c.relrowsecurity::text,
                  ' options=', coalesce(c.reloptions::text, ''))
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = 'public'
    WHERE c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f')
      AND c.relname <> '_sqlx_migrations'
      AND NOT EXISTS (SELECT 1 FROM pg_depend d
                      WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid
                        AND d.deptype = 'e')

    UNION ALL
    SELECT concat('column ', c.relname, '.', a.attname,
                  ' rank=', row_number() OVER (PARTITION BY c.oid ORDER BY a.attnum),
                  ' type=', format_type(a.atttypid, a.atttypmod),
                  ' notnull=', a.attnotnull::text,
                  ' default=', coalesce(pg_get_expr(d.adbin, d.adrelid), ''),
                  ' identity=', a.attidentity::text,
                  ' generated=', a.attgenerated::text,
                  CASE WHEN coll.oid IS NOT NULL THEN
                      format(' collation=%I.%I', coll_ns.nspname, coll.collname)
                  END)
    FROM pg_attribute a
    JOIN pg_class c ON c.oid = a.attrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = 'public'
    LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
    LEFT JOIN pg_collation coll ON coll.oid = a.attcollation
    LEFT JOIN pg_namespace coll_ns ON coll_ns.oid = coll.collnamespace
    WHERE a.attnum > 0 AND NOT a.attisdropped
      AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
      AND c.relname <> '_sqlx_migrations'

    UNION ALL
    SELECT concat('constraint ', c.relname, '.', k.conname, ' type=', k.contype::text,
                  ' validated=', k.convalidated::text,
                  ' ', pg_get_constraintdef(k.oid))
    FROM pg_constraint k
    JOIN pg_class c ON c.oid = k.conrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = 'public'
    WHERE c.relname <> '_sqlx_migrations' AND k.contype <> 'n'

    UNION ALL
    SELECT concat('index ', t.relname, ' ', pg_get_indexdef(i.indexrelid))
    FROM pg_index i
    JOIN pg_class t ON t.oid = i.indrelid
    JOIN pg_namespace n ON n.oid = t.relnamespace AND n.nspname = 'public'
    WHERE t.relname <> '_sqlx_migrations'

    UNION ALL
    SELECT concat('sequence ', c.relname, ' type=', format_type(s.seqtypid, NULL),
                  ' start=', s.seqstart, ' increment=', s.seqincrement,
                  ' min=', s.seqmin, ' max=', s.seqmax, ' cycle=', s.seqcycle::text)
    FROM pg_sequence s
    JOIN pg_class c ON c.oid = s.seqrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = 'public'

    UNION ALL
    SELECT concat('trigger ', pg_get_triggerdef(g.oid), ' enabled=', g.tgenabled::text)
    FROM pg_trigger g
    JOIN pg_class c ON c.oid = g.tgrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = 'public'
    WHERE NOT g.tgisinternal

    UNION ALL
    SELECT concat('function ', rtrim(pg_get_functiondef(p.oid), chr(10)))
    FROM pg_proc p
    JOIN pg_namespace n ON n.oid = p.pronamespace AND n.nspname = 'public'
    WHERE p.prokind IN ('f', 'p')
      AND NOT EXISTS (SELECT 1 FROM pg_depend d
                      WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid
                        AND d.deptype = 'e')
) snapshot
ORDER BY rtrim(entry) COLLATE "C"
