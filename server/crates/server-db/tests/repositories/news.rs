// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News articles: their order, their tags and their picture.

use server_db::FileObjectStore;
use server_db::domain::ports::library::ListWindow;
use server_db::domain::ports::news::{Article, ArticleText, NewsStore};
use server_db::domain::record_id::ArticleId;

use super::instance::add;
use super::objects::DataDir;
use super::*;

fn text(title: &str, tags: &[&str], image: Option<ObjectId>) -> ArticleText {
    ArticleText {
        title: title.into(),
        description: "Summary".into(),
        content: "Some *text*".into(),
        tags: tags.iter().map(ToString::to_string).collect(),
        image,
    }
}

async fn publish(test: &TestDb, title: &str, tags: &[&str]) -> Article {
    let published = test.db.publish(&text(title, tags, None)).await;
    published.expect("an answer").expect("an article")
}

async fn titles(test: &TestDb, skip: u32, take: u32) -> Vec<String> {
    let articles = test.db.articles(ListWindow::new(skip, take)).await;
    let articles = articles.expect("the articles");
    articles.into_iter().map(|article| article.title).collect()
}

fn names(article: &Article) -> Vec<&str> {
    article.tags.iter().map(|tag| tag.name.as_str()).collect()
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn articles_come_newest_first_and_in_parts() {
    let test = TestDb::migrated().await;
    let mut twins = Vec::new();
    for (title, age) in [("old", 3), ("twin", 2), ("twin", 2), ("new", 1)] {
        let id = publish(&test, title, &[]).await.id;
        test.run(&format!(
            "UPDATE articles SET published_at = date_trunc('day', now()) - interval '{age} days'
            WHERE id = '{id}'"
        ))
        .await;
        if title == "twin" {
            twins.push(id.to_string());
        }
    }
    assert_eq!(titles(&test, 0, 10).await, ["new", "twin", "twin", "old"]);
    assert_eq!(titles(&test, 3, 10).await, ["old"]);
    assert_eq!(titles(&test, 4, 10).await, [""; 0]);
    // The same time does not let a part repeat or leave out an article.
    twins.sort();
    for (skip, twin) in (1..).zip(&twins) {
        let part = test.db.articles(ListWindow::new(skip, 1)).await;
        assert_eq!(part.expect("a part")[0].id.to_string(), *twin);
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_article_keeps_its_tags_when_another_one_goes() {
    let test = TestDb::migrated().await;
    let first = publish(&test, "first", &["games", "april"]).await;
    let second = publish(&test, "second", &["games", "may", "may"]).await;
    assert_eq!(names(&first), ["april", "games"]);
    assert_eq!(names(&second), ["games", "may"]);
    assert_eq!(first.tags[1].id, second.tags[0].id, "one tag for both");
    assert_eq!(first.author, None);
    assert_eq!(test.db.article(first.id).await, Ok(Some(first.clone())));

    assert_eq!(test.db.delete_article(first.id).await, Ok(true));
    assert_eq!(test.db.delete_article(first.id).await, Ok(false));
    assert_eq!(test.db.article(first.id).await, Ok(None));
    assert_eq!(test.db.article(second.id).await, Ok(Some(second)));
    let unknown = ArticleId::parse(UNKNOWN).expect("an id");
    assert_eq!(test.db.article(unknown).await, Ok(None));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_article_shows_only_a_picture_that_was_uploaded_for_one() {
    let test = TestDb::migrated().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let logo = add(&test, &store, ObjectPurpose::ServerLogo).await;
    for unusable in [logo, object(UNKNOWN)] {
        let refused = test
            .db
            .publish(&text("no", &["lost"], Some(unusable)))
            .await;
        assert_eq!(refused, Ok(None));
    }
    assert_eq!(titles(&test, 0, 10).await, [""; 0]);
    let tags = test.number("SELECT count(*) FROM news_tags").await;
    assert_eq!(tags, 0, "nothing of a refused article stays");

    let picture = add(&test, &store, ObjectPurpose::ArticleImage).await;
    let published = test.db.publish(&text("yes", &[], Some(picture))).await;
    let article = published.expect("an answer").expect("an article");
    assert_eq!(article.image, Some(picture));
}
