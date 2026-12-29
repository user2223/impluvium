// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News articles.

use std::collections::BTreeSet;
use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::library::ListWindow;
use server_domain::ports::news::{
    Article, ArticleField, ArticleText, News, NewsStore, PublishError,
};
use server_domain::ports::objects::ObjectError;
use server_domain::record_id::{ArticleId, ObjectId};

use crate::logging::Level;
use crate::pictures::Pictures;
use crate::start::Console;

/// Where the pictures of this server are. A text must not show them.
pub(crate) const OWN_PICTURES: &str = "/api/v1/object/";

pub(crate) struct NewsService {
    pub(crate) store: Arc<dyn NewsStore>,
    pub(crate) pictures: Pictures,
    pub(crate) console: Console,
}

/// Whether the text is one line that people can read.
pub(crate) fn is_line(text: &str, max_chars: usize) -> bool {
    !text.is_empty() && text.chars().count() <= max_chars && !text.contains(char::is_control)
}

/// The text as it is stored.
fn checked(text: ArticleText) -> Result<ArticleText, PublishError> {
    let tags: BTreeSet<String> = text.tags.iter().map(|tag| tag.trim().to_owned()).collect();
    let text = ArticleText {
        title: text.title.trim().to_owned(),
        description: text.description.trim().to_owned(),
        tags: tags.into_iter().collect(),
        ..text
    };
    for (field, valid) in [
        (ArticleField::Title, is_line(&text.title, 200)),
        (ArticleField::Description, is_line(&text.description, 1000)),
        (
            ArticleField::Content,
            !text.content.trim().is_empty() && !text.content.contains('\0'),
        ),
        (
            ArticleField::Tags,
            text.tags.len() <= 20 && text.tags.iter().all(|tag| is_line(tag, 40)),
        ),
    ] {
        if !valid {
            return Err(PublishError::Invalid(field));
        }
    }
    for (field, shown) in [
        (ArticleField::Description, &text.description),
        (ArticleField::Content, &text.content),
    ] {
        if shown.contains(OWN_PICTURES) {
            return Err(PublishError::OwnPicture(field));
        }
    }
    Ok(text)
}

impl NewsService {
    async fn add(&self, text: ArticleText, by: Actor) -> Result<Article, PublishError> {
        let text = checked(text)?;
        match self.store.publish(&text).await {
            Ok(Some(article)) => {
                let message = format!("article {} published", article.id);
                self.console.admin_event(&message, by, None);
                Ok(article)
            }
            Ok(None) => Err(PublishError::Invalid(ArticleField::Image)),
            Err(error) => {
                let message = format!("an article could not be published: {error}");
                self.console.log(Level::Warn, &message);
                Err(PublishError::Unavailable)
            }
        }
    }

    async fn remove(&self, id: ArticleId, by: Actor) -> Result<(), StoreError> {
        if self.store.delete_article(id).await? {
            let message = format!("article {id} deleted");
            self.console.admin_event(&message, by, None);
        }
        Ok(())
    }
}

impl News for NewsService {
    fn articles(&self, window: ListWindow) -> BoxFuture<'_, Result<Vec<Article>, StoreError>> {
        self.store.articles(window)
    }

    fn article(&self, id: ArticleId) -> BoxFuture<'_, Result<Option<Article>, StoreError>> {
        self.store.article(id)
    }

    fn publish(
        &self,
        text: ArticleText,
        by: Actor,
    ) -> BoxFuture<'_, Result<Article, PublishError>> {
        Box::pin(self.add(text, by))
    }

    fn delete(&self, id: ArticleId, by: Actor) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(self.remove(id, by))
    }

    fn upload_picture(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        let (purpose, visibility) = (ObjectPurpose::ArticleImage, ObjectVisibility::Users);
        Box::pin(self.pictures.keep(purpose, visibility, picture))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text() -> ArticleText {
        ArticleText {
            title: " New games ".into(),
            description: "Three of them".into(),
            content: "# Hello\n\n![](https://example.test/picture.png)".into(),
            tags: vec!["games".into(), " games".into(), "april".into()],
            image: None,
        }
    }

    #[test]
    fn an_article_is_stored_without_surplus_spaces_and_tags() {
        let stored = checked(text()).unwrap();
        assert_eq!(stored.title, "New games");
        assert_eq!(stored.tags, ["april", "games"]);
        assert_eq!(stored.content, text().content);
    }

    #[test]
    fn a_text_that_cannot_be_shown_is_refused_with_its_field() {
        use ArticleField::{Content, Description, Tags, Title};
        let with = |change: fn(&mut ArticleText)| {
            let mut text = text();
            change(&mut text);
            checked(text).unwrap_err()
        };
        assert_eq!(
            with(|text| text.title = " ".into()),
            PublishError::Invalid(Title)
        );
        assert_eq!(
            with(|text| text.title = "x".repeat(201)),
            PublishError::Invalid(Title)
        );
        assert_eq!(
            with(|text| text.description = "two\nlines".into()),
            PublishError::Invalid(Description)
        );
        assert_eq!(
            with(|text| text.content = "\n".into()),
            PublishError::Invalid(Content)
        );
        assert_eq!(
            with(|text| text.tags.push(String::new())),
            PublishError::Invalid(Tags)
        );
        assert_eq!(
            with(|text| text.tags = (0..21).map(|number| number.to_string()).collect()),
            PublishError::Invalid(Tags)
        );
    }

    #[test]
    fn a_picture_of_this_server_belongs_into_the_title_only() {
        let picture = "![](https://games.example.test/api/v1/object/1)";
        let refused = checked(ArticleText {
            content: format!("Look: {picture}"),
            ..text()
        });
        assert_eq!(
            refused,
            Err(PublishError::OwnPicture(ArticleField::Content))
        );
        let refused = checked(ArticleText {
            description: picture.into(),
            ..text()
        });
        assert_eq!(
            refused,
            Err(PublishError::OwnPicture(ArticleField::Description))
        );
    }
}
