// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/library`: the games, the sources they come from, and what lies in their folders.
//!
//! Every route requires its scoped system right, so system tokens with that right are admitted as
//! well. The lists of games and sources never touch the disk. Each source is looked at with a request of
//! its own, so one that does not answer holds up nobody else.

use std::sync::Arc;

use server_api_types::contracts::admin_library::{
    AdminLibraryEntry, AdminLibraryQuery, AdminLibraryResponse, LibraryFolder,
    LibraryFolderOutcome, LibraryFolderUse, LibraryGamesAdd, LibraryGamesAdded, LibraryMissingGame,
    LibrarySort, LibrarySource, LibrarySourceCreate, LibrarySourceFolders, LibrarySourceList,
    LibrarySourcePatch, LibrarySourceSaved, LibrarySourceState,
};
use server_api_types::enums::SortOrder;
use server_api_types::{ErrorCode, FieldError};
use server_domain::ports::games::{GameQuery, Games};
use server_domain::ports::library::{GameSort, LibrarySourceFields, ListWindow, SortDirection};
use server_domain::ports::sources::{
    AddedGames, FolderOutcome, FolderProblem, ListedSource, Obstacle, SourceError, SourceState,
    Sources, WantedGame,
};
use server_domain::record_id::LibrarySourceId;

use super::admin_auth::{actor, time};
use super::{JSON_BODY_LIMIT, LARGE_JSON_BODY_LIMIT, admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, Id, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing,
    PathInput, QueryInput, bind,
};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetAdminLibrary {
        state: Arc<dyn Games>,
        params: Nothing,
        query: QueryInput<AdminLibraryQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminLibraryResponse>,
        method: Method::Get,
        path: "/api/v1/admin/library",
        policy: admin_system("library:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("query", ParamType::String), scalar("source", ParamType::String), scalar("skip", ParamType::String), scalar("limit", ParamType::String), scalar("sort", ParamType::String), scalar("order", ParamType::String)],
    }
}

crate::endpoint! {
    GetAdminLibrarySources {
        state: Arc<dyn Sources>,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<LibrarySourceList>,
        method: Method::Get,
        path: "/api/v1/admin/library/sources",
        policy: admin_system("library:sources:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminLibrarySources {
        state: Arc<dyn Sources>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<LibrarySourceCreate>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<LibrarySourceSaved>,
        method: Method::Post,
        path: "/api/v1/admin/library/sources",
        policy: admin_system("library:sources:new"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminLibrarySources {
        state: Arc<dyn Sources>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<LibrarySourcePatch>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<LibrarySourceSaved>,
        method: Method::Patch,
        path: "/api/v1/admin/library/sources",
        policy: admin_system("library:sources:update"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminLibrarySourcesIdArchive {
        state: Arc<dyn Sources>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/admin/library/sources/{id}/archive",
        policy: admin_system("library:sources:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminLibrarySourcesIdFolders {
        state: Arc<dyn Sources>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<LibrarySourceFolders>,
        method: Method::Get,
        path: "/api/v1/admin/library/sources/{id}/folders",
        policy: admin_system("library:sources:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminLibrarySourcesIdGames {
        state: Arc<dyn Sources>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<LibraryGamesAdd>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<LibraryGamesAdded>,
        method: Method::Post,
        path: "/api/v1/admin/library/sources/{id}/games",
        policy: admin_system("import:game:new"),
        limits: limits(LARGE_JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn number(count: u64) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn shown(source: ListedSource) -> LibrarySource {
    LibrarySource {
        id: source.id.to_string(),
        name: source.name,
        folder: source.root,
        games: number(source.games),
    }
}

fn source_id(id: &str) -> Result<LibrarySourceId, HttpError> {
    LibrarySourceId::parse(id).ok_or_else(|| HttpError::new(ErrorCode::NotFound))
}

fn refused(field: &str, code: &str) -> HttpError {
    let field = FieldError::new(field, code);
    HttpError::with_fields(ErrorCode::InvalidRequestBody, vec![field])
}

fn folder_code(problem: FolderProblem) -> &'static str {
    match problem {
        FolderProblem::Outside => "outside",
        FolderProblem::NotFound => "not_found",
        FolderProblem::NotReadable => "not_readable",
        FolderProblem::NoAnswer => "no_answer",
    }
}

fn saved(answer: Result<ListedSource, SourceError>) -> Result<LibrarySourceSaved, HttpError> {
    let in_use = |by, name| Ok(LibrarySourceSaved::InUse { by, name });
    match answer {
        Ok(source) => Ok(LibrarySourceSaved::Saved {
            source: shown(source),
        }),
        Err(SourceError::Blocked(Obstacle::Source(name))) => in_use(LibraryFolderUse::Source, name),
        Err(SourceError::Blocked(Obstacle::RemovedSource(name))) => {
            in_use(LibraryFolderUse::RemovedSource, name)
        }
        Err(SourceError::Blocked(Obstacle::Game(name))) => in_use(LibraryFolderUse::Game, name),
        Err(SourceError::Blocked(Obstacle::InnerSource(name))) => {
            in_use(LibraryFolderUse::InnerSource, name)
        }
        Err(SourceError::InvalidName) => Err(refused("name", "invalid")),
        Err(SourceError::Folder(problem)) => Err(refused("folder", folder_code(problem))),
        Err(SourceError::NotFound) => Err(HttpError::new(ErrorCode::NotFound)),
        Err(SourceError::Unavailable) => Err(HttpError::new(ErrorCode::NotReady)),
    }
}

async fn games(
    context: Context<GetAdminLibrary>,
    (): (),
    query: AdminLibraryQuery,
    (): (),
) -> Result<JsonReply<AdminLibraryResponse>, HttpError> {
    let invalid = || HttpError::new(ErrorCode::InvalidQuery);
    let (skip, take) = query.window().map_err(|_| invalid())?;
    let source = query
        .source
        .map(|id| LibrarySourceId::parse(&id).ok_or_else(invalid))
        .transpose()?;
    let page = context.state.list(GameQuery {
        name: query.query.filter(|text| !text.is_empty()),
        source,
        sort: match query.sort {
            None | Some(LibrarySort::Name) => GameSort::Name,
            Some(LibrarySort::Added) => GameSort::Added,
        },
        direction: match query.order {
            None | Some(SortOrder::Asc) => SortDirection::Ascending,
            Some(SortOrder::Desc) => SortDirection::Descending,
        },
        window: ListWindow::new(skip, take),
    });
    let page = page
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    let results = page.games.into_iter().map(|game| AdminLibraryEntry {
        id: game.id.to_string(),
        name: game.name,
        source_id: game.source.to_string(),
        source_name: game.source_name,
        folder: game.folder,
        added: time(game.added_at),
    });
    Ok(JsonReply(AdminLibraryResponse {
        results: results.collect(),
        count: number(page.total),
    }))
}

async fn list(
    context: Context<GetAdminLibrarySources>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<LibrarySourceList>, HttpError> {
    let sources = context.state.sources().await;
    let sources = sources.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    let place = context.state.place();
    Ok(JsonReply(LibrarySourceList {
        library_dir: place.directory,
        uid: place.uid,
        gid: place.gid,
        sources: sources.into_iter().map(shown).collect(),
    }))
}

async fn add(
    context: Context<PostAdminLibrarySources>,
    (): (),
    (): (),
    body: LibrarySourceCreate,
) -> Result<JsonReply<LibrarySourceSaved>, HttpError> {
    let fields = LibrarySourceFields {
        name: body.name,
        root_path: body.folder,
    };
    let by = actor(context.principal.principal(), context.headers);
    saved(context.state.add(fields, by).await).map(JsonReply)
}

async fn change(
    context: Context<PatchAdminLibrarySources>,
    (): (),
    (): (),
    body: LibrarySourcePatch,
) -> Result<JsonReply<LibrarySourceSaved>, HttpError> {
    let fields = LibrarySourceFields {
        name: body.name,
        root_path: body.folder,
    };
    let by = actor(context.principal.principal(), context.headers);
    let changed = context.state.change(source_id(&body.id)?, fields, by);
    saved(changed.await).map(JsonReply)
}

async fn remove(
    context: Context<PostAdminLibrarySourcesIdArchive>,
    id: String,
    (): (),
    (): (),
) -> Result<NoContent, HttpError> {
    let by = actor(context.principal.principal(), context.headers);
    let removed = context.state.remove(source_id(&id)?, by).await;
    removed.map(|()| NoContent).map_err(|error| {
        HttpError::new(match error {
            SourceError::NotFound => ErrorCode::NotFound,
            _ => ErrorCode::NotReady,
        })
    })
}

async fn look(
    context: Context<GetAdminLibrarySourcesIdFolders>,
    id: String,
    (): (),
    (): (),
) -> Result<JsonReply<LibrarySourceFolders>, HttpError> {
    let contents = context.state.contents(source_id(&id)?).await;
    let contents = contents
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?
        .ok_or_else(|| HttpError::new(ErrorCode::NotFound))?;
    let folders = contents.free.into_iter().map(|free| LibraryFolder {
        folder: free.folder,
        name: free.name,
        removed: free.archived,
    });
    let missing = contents.missing.into_iter().map(|game| LibraryMissingGame {
        id: game.game.to_string(),
        name: game.name,
        folder: game.folder,
    });
    Ok(JsonReply(LibrarySourceFolders {
        state: match contents.state {
            SourceState::Ready => LibrarySourceState::Ready,
            SourceState::Empty => LibrarySourceState::Empty,
            SourceState::Problem(FolderProblem::Outside) => LibrarySourceState::Outside,
            SourceState::Problem(FolderProblem::NotFound) => LibrarySourceState::NotFound,
            SourceState::Problem(FolderProblem::NotReadable) => LibrarySourceState::NotReadable,
            SourceState::Problem(FolderProblem::NoAnswer) => LibrarySourceState::NoAnswer,
        },
        folders: folders.collect(),
        missing: missing.collect(),
        skipped: number(contents.skipped),
        names: contents.names,
    }))
}

async fn add_games(
    context: Context<PostAdminLibrarySourcesIdGames>,
    id: String,
    (): (),
    body: LibraryGamesAdd,
) -> Result<JsonReply<LibraryGamesAdded>, HttpError> {
    let games = body.games.into_iter().map(|game| WantedGame {
        folder: game.folder,
        name: game.name,
    });
    let by = actor(context.principal.principal(), context.headers);
    let added = context
        .state
        .add_games(source_id(&id)?, body.folder, games.collect(), by);
    match added.await {
        Ok(AddedGames::SourceChanged) => Ok(JsonReply(LibraryGamesAdded::SourceChanged)),
        Ok(AddedGames::Added(outcomes)) => {
            let outcomes = outcomes.into_iter().map(|outcome| match outcome {
                FolderOutcome::Added => LibraryFolderOutcome::Added,
                FolderOutcome::Restored => LibraryFolderOutcome::Restored,
                FolderOutcome::AlreadyThere => LibraryFolderOutcome::AlreadyThere,
                FolderOutcome::NotFound => LibraryFolderOutcome::NotFound,
            });
            Ok(JsonReply(LibraryGamesAdded::Added {
                outcomes: outcomes.collect(),
            }))
        }
        Err(SourceError::InvalidName) => Err(refused("games", "invalid_name")),
        Err(SourceError::Folder(problem)) => Err(refused("folder", folder_code(problem))),
        Err(SourceError::NotFound) => Err(HttpError::new(ErrorCode::NotFound)),
        Err(SourceError::Blocked(_) | SourceError::Unavailable) => {
            Err(HttpError::new(ErrorCode::NotReady))
        }
    }
}

pub(super) fn routes(sources: &Arc<dyn Sources>, library: &Arc<dyn Games>) -> Vec<Route> {
    let state = || Arc::clone(sources);
    vec![
        bind::<GetAdminLibrary>(Arc::clone(library), games).expect("the route is valid"),
        bind::<GetAdminLibrarySources>(state(), list).expect("the route is valid"),
        bind::<PostAdminLibrarySources>(state(), add).expect("the route is valid"),
        bind::<PatchAdminLibrarySources>(state(), change).expect("the route is valid"),
        bind::<PostAdminLibrarySourcesIdArchive>(state(), remove).expect("the route is valid"),
        bind::<GetAdminLibrarySourcesIdFolders>(state(), look).expect("the route is valid"),
        bind::<PostAdminLibrarySourcesIdGames>(state(), add_games).expect("the route is valid"),
    ]
}
