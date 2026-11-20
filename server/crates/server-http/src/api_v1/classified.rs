// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Explicit dispositions of inherited routes without a separate Rust contract.
//! These entries register no handlers. WebSocket reasons describe the inherited access and
//! stream rules for later implementations, not an HTTP policy or a new stream schema.
//! Desktop routes await their own Connect contracts; the browser side of device pairing
//! needs separate browser-session contracts, including a finished sign-in before claiming
//! or approving a client. The inherited session.authenticated guard also accepts MFA-pending
//! sessions and must not be repeated.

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

/// Why a route receives no separate HTTP contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// A later authenticated streaming implementation.
    WebSocket,
    /// A later desktop-client Connect contract.
    DesktopConnect,
    /// Browser pages claiming or approving a device pairing after a finished sign-in.
    BrowserPairing,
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

const BROWSER_PAIRING_REASON: &str = "Browser pairing used by server/pages/client/authorize/[id].vue and server/pages/client/code/index.vue needs a browser session with a finished sign-in; refuse MFA-pending sessions despite the inherited session.authenticated guard. GET /api/v1/client/auth claims the pending client for the caller.";

/// Every inherited route without a separate registry key; never a wildcard path exclusion.
pub const ROUTES: &[ClassifiedRoute] = &[
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/admin/system-data/ws",
        category: Category::WebSocket,
        reason: "Account credentials with user system-data:listen stream total/free RAM, CPU load and cores; not an admin-only ACL despite the path.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/notifications/ws",
        category: Category::WebSocket,
        reason: "Account credentials with notifications:listen stream their own ACL-matching notifications, catch-up oldest first; no automatic system subscription. The later WebSocket must be a static path registered before the by-id route; unknown ids return 400, never a fallback.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/task",
        category: Category::WebSocket,
        reason: "Authenticated credentials open the task stream; revalidate each message and check task ACLs before catch-up, progress, logs, actions and results.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/auth/code/ws",
        category: Category::WebSocket,
        reason: "A valid temporary pairing code in Authorization opens one listener and receives the pairing token; invalid or duplicate codes send an error and close.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/auth/callback",
        category: Category::BrowserPairing,
        reason: BROWSER_PAIRING_REASON,
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/auth/code",
        category: Category::BrowserPairing,
        reason: BROWSER_PAIRING_REASON,
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/auth/code",
        category: Category::BrowserPairing,
        reason: BROWSER_PAIRING_REASON,
    },
    ClassifiedRoute {
        method: InheritedMethod::Post,
        path: "/api/v1/client/auth/handshake",
        category: Category::DesktopConnect,
        reason: "Desktop pairing and credential exchange awaits the Connect contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Get,
        path: "/api/v1/client/auth",
        category: Category::BrowserPairing,
        reason: BROWSER_PAIRING_REASON,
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
        method: InheritedMethod::Any,
        path: "/api/v1/user/superlevel",
        category: Category::Removed,
        reason: "The inherited wildcard handler is narrowed to GET; other methods are removed from the account contract.",
    },
    ClassifiedRoute {
        method: InheritedMethod::Head,
        path: "/api/v1/object/{id}",
        category: Category::RouterHead,
        reason: "Axum serves HEAD through registered GET /api/v1/object/{id}, preserving conditional headers and suppressing the response body.",
    },
];
