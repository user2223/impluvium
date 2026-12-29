// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Explicit dispositions of inherited routes without a separate Rust contract.
//! These entries register no handlers. Desktop routes await their own Connect contracts.

/// An inherited method, including the wildcard and the router's implicit HEAD method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InheritedMethod {
    /// GET.
    Get,
    /// POST.
    Post,
    /// DELETE.
    Delete,
    /// HEAD, served by the corresponding GET registration.
    Head,
    /// The inherited method-independent handler.
    Any,
}

impl InheritedMethod {
    /// Inventory spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
            Self::Any => "*",
        }
    }
}

/// Why a route receives no separate contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// An inherited stream that is left out or comes later in another form.
    WebSocket,
    /// A later desktop-client Connect contract.
    DesktopConnect,
    /// An inherited method or route deliberately removed.
    Removed,
    /// HEAD is already served by the router's corresponding GET registration.
    RouterHead,
}

/// One explicit inherited route disposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassifiedRoute {
    /// Inherited method.
    pub method: InheritedMethod,
    /// Path using Rust parameter braces.
    pub path: &'static str,
    /// Disposition.
    pub category: Category,
    /// Access and stream rules, or a short reason for deferral or removal.
    pub reason: &'static str,
}

/// Every inherited route without a separate registry key; never a wildcard path exclusion.
pub const ROUTES: &[ClassifiedRoute] = &[
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/auth/code/ws",
        category: Category::WebSocket,
        reason: "A valid temporary pairing code in Authorization opens one listener and receives the pairing token; invalid or duplicate codes send an error and close.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/task",
        category: Category::WebSocket,
        reason: "The web interface follows a task with GET /api/v1/admin/task/{id}.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/notifications/ws",
        category: Category::WebSocket,
        reason: "There are no notifications.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/system-data/ws",
        category: Category::WebSocket,
        reason: "Watching the machine is up to the tools of its operator.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/auth/signup/simple",
        category: Category::Removed,
        reason: "The code of an invitation is only in the body of POST /api/v1/auth/link.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/auth/signup/simple",
        category: Category::Removed,
        reason: "An invitation is used with POST /api/v1/auth/link/account.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/auth/handshake",
        category: Category::DesktopConnect,
        reason: "Desktop pairing and credential exchange awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/auth/initiate",
        category: Category::DesktopConnect,
        reason: "Desktop pairing and credential exchange awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/auth/session",
        category: Category::DesktopConnect,
        reason: "Desktop pairing and credential exchange awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/capability",
        category: Category::DesktopConnect,
        reason: "Desktop capability negotiation awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/client/collection/{id}/entry",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/collection/{id}/entry",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/client/collection/{id}",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/collection/{id}",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/client/collection/default/entry",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/collection/default/entry",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/collection/default",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/collection",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/collection",
        category: Category::DesktopConnect,
        reason: "Desktop account collections and library entries await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/depots",
        category: Category::DesktopConnect,
        reason: "Desktop game versions, manifests and depot discovery await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/game/{id}",
        category: Category::DesktopConnect,
        reason: "Desktop game versions, manifests and depot discovery await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/game/{id}/version/{versionid}",
        category: Category::DesktopConnect,
        reason: "Desktop game versions, manifests and depot discovery await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/game/{id}/versions",
        category: Category::DesktopConnect,
        reason: "Desktop game versions, manifests and depot discovery await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/game/manifest",
        category: Category::DesktopConnect,
        reason: "Desktop game versions, manifests and depot discovery await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/news/{id}",
        category: Category::DesktopConnect,
        reason: "Desktop news projections await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/news",
        category: Category::DesktopConnect,
        reason: "Desktop news projections await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/object/{id}",
        category: Category::DesktopConnect,
        reason: "Desktop object downloads await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/playtime/{gameid}",
        category: Category::DesktopConnect,
        reason: "Desktop playtime tracking awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/playtime/{gameid}",
        category: Category::DesktopConnect,
        reason: "Desktop playtime tracking awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/playtime",
        category: Category::DesktopConnect,
        reason: "Desktop playtime tracking awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/client/saves/{gameid}/{slotindex}",
        category: Category::DesktopConnect,
        reason: "Desktop cloud-save slots and transfer await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/saves/{gameid}/{slotindex}",
        category: Category::DesktopConnect,
        reason: "Desktop cloud-save slots and transfer await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/saves/{gameid}/{slotindex}/push",
        category: Category::DesktopConnect,
        reason: "Desktop cloud-save slots and transfer await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/saves/{gameid}",
        category: Category::DesktopConnect,
        reason: "Desktop cloud-save slots and transfer await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/saves/{gameid}",
        category: Category::DesktopConnect,
        reason: "Desktop cloud-save slots and transfer await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/saves",
        category: Category::DesktopConnect,
        reason: "Desktop cloud-save slots and transfer await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/saves/settings",
        category: Category::DesktopConnect,
        reason: "Desktop cloud-save slots and transfer await the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/user",
        category: Category::DesktopConnect,
        reason: "Desktop account, library or store-window credential issuance awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/user/library",
        category: Category::DesktopConnect,
        reason: "Desktop account, library or store-window credential issuance awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/user/webtoken",
        category: Category::DesktopConnect,
        reason: "Desktop account, library or store-window credential issuance awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/users/{id}",
        category: Category::Removed,
        reason: "The list of accounts has the same data.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/admin/users/{id}",
        category: Category::Removed,
        reason: "An account is disabled first and then deleted with POST /api/v1/admin/users/{id}/purge.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Any,
        path: "/api/v1/user/superlevel",
        category: Category::Removed,
        reason: "The inherited wildcard handler is narrowed to GET; other methods are removed from the account contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/settings/dummy-data",
        category: Category::Removed,
        reason: "Only the page for the store settings used it, which comes back with the store.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/admin/game/{id}/metadata",
        category: Category::Removed,
        reason: "PATCH /api/v1/admin/game/{id} changes every field of a game.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/admin/game/image",
        category: Category::Removed,
        reason: "PATCH /api/v1/admin/game/{id} takes a picture away, and the cleanup removes what nothing uses.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/object/{id}",
        category: Category::Removed,
        reason: "Nothing called it. Every kind of picture has its own route for the upload.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/object/{id}",
        category: Category::Removed,
        reason: "Nothing called it. The cleanup removes objects that nothing uses.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/notifications",
        category: Category::Removed,
        reason: "There are no notifications. They come back with the first event that needs them.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/notifications/{id}",
        category: Category::Removed,
        reason: "There are no notifications.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/notifications/{id}",
        category: Category::Removed,
        reason: "There are no notifications.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/notifications/{id}/read",
        category: Category::Removed,
        reason: "There are no notifications.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/notifications/clear",
        category: Category::Removed,
        reason: "There are no notifications.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/notifications/readall",
        category: Category::Removed,
        reason: "There are no notifications.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/news",
        category: Category::Removed,
        reason: "The administration reads articles like everybody else.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/news/{id}",
        category: Category::Removed,
        reason: "The administration reads articles like everybody else.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/import/game",
        category: Category::Removed,
        reason: "GET /api/v1/admin/library/sources/{id}/folders lists the folders of one source.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/admin/import/game",
        category: Category::Removed,
        reason: "POST /api/v1/admin/library/sources/{id}/games adds many games at once.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/library/libraries",
        category: Category::Removed,
        reason: "GET /api/v1/admin/library/sources/{id}/folders lists the folders of one source.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Delete,
        path: "/api/v1/admin/library/sources",
        category: Category::Removed,
        reason: "It deletes all games of the source. POST /api/v1/admin/library/sources/{id}/archive only hides them.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/services",
        category: Category::Removed,
        reason: "It shows two programs that the server replaces.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/user/{id}",
        category: Category::Removed,
        reason: "The page of an account shows only its name and a picture that nobody can upload.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Head,
        path: "/api/v1/object/{id}",
        category: Category::RouterHead,
        reason: "Axum serves HEAD through registered GET /api/v1/object/{id}, preserving conditional headers and suppressing the response body.",
    },
];
