// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Synthetic catalog queries against PostgreSQL's configured default collation.
//!
//! Use a disposable UTF8 database created with libc en_US.utf8 (glibc 2.41)
//! on a server with ICU support. The fixtures live in a session-local table.
//!
//!     IMPLUVIUM_TEST_DATABASE_URL=postgres://USER:PASSWORD@HOST:5432/postgres \
//!       cargo test --locked -p server-db --test server_db_unicode -- --ignored

use sqlx::{Connection, PgConnection};

type CatalogRow = (i32, String);

const CATALOG: &str = include_str!("fixtures/unicode-catalog.tsv");
const SEARCH: &str = include_str!("fixtures/unicode-search.tsv");
const LIBC_ORDER: [i32; 14] = [3, 9, 4, 11, 2, 8, 15, 1, 13, 5, 14, 7, 10, 12];
const PAGE_SIZE: usize = 5;

// Both names sort after the golden rows. The hyphen has no primary weight in
// en_US.utf8, while ICU en-US compares it before the second 'a'.
const COUNTER_SAMPLE: [(i32, &str); 2] = [(16, "zzaa"), (17, "zza-b")];

const DEFAULT_SORT: &str =
    "SELECT id, name FROM unicode_catalog ORDER BY name, id LIMIT $1 OFFSET $2";
const C_SORT: &str = r#"SELECT id, name FROM unicode_catalog
    ORDER BY name COLLATE pg_catalog."C", id LIMIT $1 OFFSET $2"#;
const ICU_SORT: &str = r#"SELECT id, name FROM unicode_catalog
    ORDER BY name COLLATE pg_catalog."en-US-x-icu", id LIMIT $1 OFFSET $2"#;

fn catalog() -> Vec<CatalogRow> {
    CATALOG
        .lines()
        .map(|line| {
            let (id, name) = line.split_once('\t').expect("catalog fixture tab");
            (id.parse().expect("a numeric catalog id"), name.to_owned())
        })
        .collect()
}

fn literal_pattern(needle: &str) -> String {
    let mut pattern = String::from("%");
    for character in needle.chars() {
        if matches!(character, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

async fn assert_database_collation(connection: &mut PgConnection) {
    let (encoding, provider, collate, ctype, version) =
        sqlx::query_as::<_, (String, String, String, String, Option<String>)>(
            "SELECT pg_encoding_to_char(encoding)::text, datlocprovider::text, \
             datcollate::text, datctype::text, pg_database_collation_actual_version(oid) \
             FROM pg_database WHERE datname = current_database()",
        )
        .fetch_one(connection)
        .await
        .expect("the database reports its collation");

    assert_eq!(encoding, "UTF8");
    assert_eq!(provider, "c", "the default collation uses libc");
    for locale in [collate, ctype] {
        assert!(
            matches!(locale.as_str(), "en_US.utf8" | "en_US.UTF-8"),
            "unexpected libc locale {locale:?}"
        );
    }
    assert_eq!(version.as_deref(), Some("2.41"));
}

async fn page(
    connection: &mut PgConnection,
    query: &'static str,
    limit: Option<i64>,
    offset: usize,
) -> Vec<CatalogRow> {
    sqlx::query_as(query)
        .bind(limit)
        .bind(i64::try_from(offset).expect("a fixture offset fits in bigint"))
        .fetch_all(connection)
        .await
        .expect("the ordered catalog query succeeds")
}

async fn assert_pages(
    connection: &mut PgConnection,
    query: &'static str,
    label: &str,
    full: &[CatalogRow],
) {
    let limit = i64::try_from(PAGE_SIZE).expect("the page size fits in bigint");
    for offset in (0..full.len() + PAGE_SIZE).step_by(PAGE_SIZE) {
        let expected = &full[offset.min(full.len())..(offset + PAGE_SIZE).min(full.len())];
        let actual = page(connection, query, Some(limit), offset).await;
        assert_eq!(
            actual.as_slice(),
            expected,
            "{label} page at offset {offset}"
        );
    }
}

async fn assert_literal_search(connection: &mut PgConnection) {
    for line in SEARCH.lines() {
        let (needle, ids) = line.split_once('\t').expect("search fixture tab");
        let expected = if ids == "-" {
            Vec::new()
        } else {
            ids.split(',')
                .map(|id| id.parse::<i32>().expect("a numeric search result id"))
                .collect()
        };
        let actual = sqlx::query_scalar::<_, i32>(
            r"SELECT id FROM unicode_catalog WHERE name ILIKE $1 ESCAPE E'\\' ORDER BY id",
        )
        .bind(literal_pattern(needle))
        .fetch_all(&mut *connection)
        .await
        .expect("the literal substring query succeeds");
        assert_eq!(actual, expected, "literal search for {needle:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL with the reference libc collation (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn unicode_search_and_paging_follow_the_catalog_contract() {
    let url = std::env::var("IMPLUVIUM_TEST_DATABASE_URL").expect("a PostgreSQL test database URL");
    let mut connection = PgConnection::connect(&url)
        .await
        .expect("the test database accepts the connection");
    assert_database_collation(&mut connection).await;

    sqlx::query("CREATE TEMP TABLE unicode_catalog (id integer PRIMARY KEY, name text NOT NULL)")
        .execute(&mut connection)
        .await
        .expect("the Unicode catalog fixture table is session-local");
    let mut fixture = catalog();
    fixture.extend(COUNTER_SAMPLE.map(|(id, name)| (id, name.to_owned())));
    for (id, name) in &fixture {
        sqlx::query("INSERT INTO unicode_catalog (id, name) VALUES ($1, $2)")
            .bind(*id)
            .bind(name.as_str())
            .execute(&mut connection)
            .await
            .expect("the fixture row is inserted verbatim");
    }
    fixture.sort_unstable_by_key(|row| row.0);

    let mut snapshot = connection.begin().await.expect("begin catalog snapshot");
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *snapshot)
        .await
        .expect("catalog queries use one read-only snapshot");
    let libc = page(&mut snapshot, DEFAULT_SORT, None, 0).await;
    let c = page(&mut snapshot, C_SORT, None, 0).await;
    let icu = page(&mut snapshot, ICU_SORT, None, 0).await;
    let count = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM unicode_catalog")
        .fetch_one(&mut *snapshot)
        .await
        .expect("the count is read in the catalog snapshot");
    assert_eq!(usize::try_from(count), Ok(fixture.len()));

    for (label, query, full) in [
        ("libc", DEFAULT_SORT, &libc),
        ("C", C_SORT, &c),
        ("ICU", ICU_SORT, &icu),
    ] {
        let mut by_id = full.clone();
        by_id.sort_unstable_by_key(|row| row.0);
        assert_eq!(by_id, fixture, "{label} changed catalog data");
        assert_pages(&mut snapshot, query, label, full).await;
    }
    let libc_ids: Vec<_> = libc.iter().map(|row| row.0).collect();
    let (libc_golden, libc_pair) = libc_ids.split_at(LIBC_ORDER.len());
    assert_eq!(libc_golden, LIBC_ORDER.as_slice());
    assert_eq!(libc_pair, [16, 17], "libc order of the counter-sample");
    let icu_tail = &icu[LIBC_ORDER.len()..];
    let icu_pair: Vec<_> = icu_tail.iter().map(|row| row.0).collect();
    assert_eq!(icu_pair, [17, 16], "ICU order of the counter-sample");
    assert_ne!(c, libc, "C changes the reference ordering");
    assert_ne!(c, icu, "C and ICU order the same rows differently");
    assert_ne!(icu, libc, "ICU and libc order the same rows differently");
    assert_literal_search(&mut snapshot).await;
    snapshot.commit().await.expect("finish catalog snapshot");
}
