// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Route registry: the single source for the router and the route inventory.
//!
//! Each area of the API contributes a module that registers its routes; the
//! composition in [`application`] gathers them. The router and the inventory
//! are both derived from the resulting [`Registry`], so they cannot diverge.

mod path;
mod route;
mod socket;
pub mod typed;

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use server_domain::policy::Policy;
use server_domain::ports::accounts::{Accounts, NoAccounts};
use server_domain::ports::instance::{Instance, NoInstance};
use server_domain::ports::invitations::{Invitations, NoInvitations};
use server_domain::ports::jobs::{JobControl, NoJobs};
use server_domain::ports::objects::{NoObjects, ObjectStore};

pub use path::{PathError, PathTemplate};
pub use route::{
    Answer, AnswerKind, BodyKind, Contract, Csrf, HeaderSpec, Limits, Method, ParamSpec, ParamType,
    QueryCodec, ResponseKind, Route, SessionCookieSpec,
};
pub use socket::{SocketFrames, SocketInfo, SocketRoute};

use crate::api_v1;
use crate::api_v1::events::Events;
use crate::auth_paths;
use crate::connect::{self, ConnectRouteInfo, ConnectRoutes};
use crate::emoji::{self, EmojiFiles};
use crate::health::{self, NoDependencies, ReadinessPort};
use crate::router::{FallbackInfo, fallbacks};

/// Why a route could not be built or registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// The path template is malformed.
    InvalidPath(PathError),
    /// The same method and path were registered twice.
    DuplicateRoute {
        /// The method of both registrations.
        method: Method,
        /// The path of the second registration.
        path: String,
    },
    /// The path of an upgrade is already registered.
    SocketPathConflict(String),
    /// This path is reserved for the protected Connect transport.
    ConnectPathConflict(String),
    /// A second protected transport was registered.
    DuplicateConnect,
    /// Two templates match the same requests but name their parameters differently.
    ConflictingPath {
        /// The template registered first.
        existing: String,
        /// The template rejected.
        new: String,
    },
    /// The declared path parameters differ from those of the template.
    PathParamMismatch(String),
    /// A query parameter is declared twice.
    DuplicateQueryParam(String),
    /// A query field's wire codec cannot represent its declared type.
    InvalidQueryCodec(String),
    /// No success status, or one outside 200 to 399.
    InvalidSuccessStatuses(String),
    /// A safe method declares a request body.
    BodyOnSafeMethod(String),
    /// A zero timeout, or a zero body limit for a route with a body.
    InvalidLimits(String),
    /// A DTO root has no TypeScript declaration.
    InvalidShape(String),
    /// The CSRF mode does not fit the method, or an exemption has no reason.
    CsrfMismatch(String),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(error) => write!(formatter, "invalid path: {error}"),
            Self::DuplicateRoute { method, path } => {
                write!(formatter, "duplicate route: {} {path}", method.as_str())
            }
            Self::SocketPathConflict(path) => write!(formatter, "duplicate upgrade path: {path}"),
            Self::ConnectPathConflict(path) => write!(formatter, "reserved Connect path: {path}"),
            Self::DuplicateConnect => formatter.write_str("duplicate protected Connect transport"),
            Self::ConflictingPath { existing, new } => {
                write!(formatter, "path {new} conflicts with {existing}")
            }
            Self::PathParamMismatch(path) => write!(
                formatter,
                "path parameters of {path} are not declared exactly"
            ),
            Self::DuplicateQueryParam(path) => {
                write!(formatter, "duplicate query parameter on {path}")
            }
            Self::InvalidQueryCodec(path) => write!(formatter, "invalid query codec on {path}"),
            Self::InvalidSuccessStatuses(path) => {
                write!(formatter, "invalid success statuses on {path}")
            }
            Self::BodyOnSafeMethod(path) => {
                write!(formatter, "request body on a safe method at {path}")
            }
            Self::InvalidLimits(path) => write!(formatter, "invalid limits on {path}"),
            Self::InvalidShape(error) => write!(formatter, "invalid route shape: {error}"),
            Self::CsrfMismatch(path) => {
                write!(formatter, "CSRF mode does not fit the method at {path}")
            }
        }
    }
}

impl Error for RegistryError {}

/// One entry of the route inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteInfo {
    /// Upper-case method name.
    pub method: &'static str,
    /// Path template as registered.
    pub path: String,
    /// Access policy.
    pub policy: Policy,
    /// Contract and limits.
    pub contract: Contract,
}

/// The routes of the server.
#[derive(Default)]
pub struct Registry {
    routes: Vec<Route>,
    sockets: Vec<SocketRoute>,
    connect: Option<ConnectRoutes>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a route. Rejects a second registration of the same method and
    /// path, and paths that name a shared parameter position
    /// differently.
    pub fn register(&mut self, route: Route) -> Result<(), RegistryError> {
        reserve_connect_path(&route.path)?;
        if self
            .sockets
            .iter()
            .any(|socket| socket.info.path == route.path)
        {
            return Err(RegistryError::SocketPathConflict(
                route.path.as_str().to_owned(),
            ));
        }
        for existing in &self.routes {
            if existing.path.conflicts_with(&route.path) {
                return Err(RegistryError::ConflictingPath {
                    existing: existing.path.as_str().to_owned(),
                    new: route.path.as_str().to_owned(),
                });
            }
            if existing.path != route.path {
                continue;
            }
            if existing.method == route.method {
                return Err(RegistryError::DuplicateRoute {
                    method: route.method,
                    path: route.path.as_str().to_owned(),
                });
            }
        }
        self.routes.push(route);
        Ok(())
    }

    /// Adds a WebSocket upgrade at a path reserved for that transport.
    pub fn register_socket(&mut self, socket: SocketRoute) -> Result<(), RegistryError> {
        let path = &socket.info.path;
        reserve_connect_path(path)?;
        if self.routes.iter().any(|route| &route.path == path)
            || self
                .sockets
                .iter()
                .any(|existing| &existing.info.path == path)
        {
            return Err(RegistryError::SocketPathConflict(path.as_str().to_owned()));
        }
        self.sockets.push(socket);
        Ok(())
    }

    /// Number of registered routes.
    pub fn len(&self) -> usize {
        self.routes.len() + self.sockets.len() + self.connect_inventory().len()
    }

    /// Whether no route is registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The inventory of registered HTTP routes, ordered by path and method.
    pub fn inventory(&self) -> Vec<RouteInfo> {
        let mut entries: Vec<(Method, RouteInfo)> = self
            .routes
            .iter()
            .map(|route| {
                (
                    route.method,
                    RouteInfo {
                        method: route.method.as_str(),
                        path: route.path.as_str().to_owned(),
                        policy: route.policy.clone(),
                        contract: route.contract.clone(),
                    },
                )
            })
            .collect();
        entries.sort_by(|a, b| (&a.1.path, a.0).cmp(&(&b.1.path, b.0)));
        entries.into_iter().map(|(_, info)| info).collect()
    }

    /// The inventory of WebSocket upgrades, ordered by path.
    pub fn socket_inventory(&self) -> Vec<&SocketInfo> {
        let mut entries: Vec<_> = self.sockets.iter().map(|socket| &socket.info).collect();
        entries.sort_unstable_by_key(|&entry| entry.path.as_str());
        entries
    }

    /// Installs the single protected Connect entry.
    pub fn register_connect(&mut self, routes: ConnectRoutes) -> Result<(), RegistryError> {
        if self.connect.is_some() {
            return Err(RegistryError::DuplicateConnect);
        }
        self.connect = Some(routes);
        Ok(())
    }

    /// The mounted Connect methods and their wire limits, ordered by path.
    pub fn connect_inventory(&self) -> &[ConnectRouteInfo] {
        self.connect.as_ref().map_or(&[], ConnectRoutes::inventory)
    }

    /// The built-in answers for unknown paths and unsupported methods.
    pub fn fallbacks(&self) -> Vec<FallbackInfo> {
        fallbacks()
    }

    pub(crate) fn into_routes(self) -> (Vec<Route>, Vec<SocketRoute>, Option<ConnectRoutes>) {
        (self.routes, self.sockets, self.connect)
    }
}

fn reserve_connect_path(path: &PathTemplate) -> Result<(), RegistryError> {
    if path.can_match_prefix(connect::PREFIX) {
        return Err(RegistryError::ConnectPathConflict(path.as_str().to_owned()));
    }
    Ok(())
}

/// The registry of the running server. Area modules register their routes
/// here: the health probes, the routes under `/auth`, the contracts of the server, sign-in and
/// administration routes, public catalog and library contracts, objects, screenshots and emoji pictures.
/// This variant has no dependencies to wait for, so the readiness probe always
/// answers ready, and it holds no emoji pictures and nothing else.
pub fn application() -> Registry {
    application_with(
        Arc::new(NoDependencies),
        Arc::new(EmojiFiles::empty()),
        &Services::default(),
    )
}

/// What the handlers of the application work with.
pub struct Services {
    /// The accounts that people sign in to.
    pub accounts: Arc<dyn Accounts>,
    /// The links with which others create an account.
    pub invitations: Arc<dyn Invitations>,
    /// The background jobs.
    pub jobs: Arc<dyn JobControl>,
    /// Tells open pages what has changed.
    pub events: Arc<Events>,
    /// Name, logo and address of the server.
    pub instance: Arc<dyn Instance>,
    /// The files of pictures, saves and manifests.
    pub objects: Arc<dyn ObjectStore>,
}

/// Holds nothing. For tests and the list of routes.
impl Default for Services {
    fn default() -> Self {
        Self {
            accounts: Arc::new(NoAccounts),
            invitations: Arc::new(NoInvitations),
            jobs: Arc::new(NoJobs),
            events: Arc::default(),
            instance: Arc::new(NoInstance),
            objects: Arc::new(NoObjects),
        }
    }
}

/// The registry of the running server with the readiness port that the
/// readiness probe consults, the emoji pictures the emoji route serves and the
/// services behind the other handlers.
pub fn application_with(
    readiness: Arc<dyn ReadinessPort>,
    emoji: Arc<EmojiFiles>,
    services: &Services,
) -> Registry {
    application_with_connect(readiness, emoji, services, connect::pending_routes())
}

/// Builds the application with its protected Connect services and policy.
pub fn application_with_connect(
    readiness: Arc<dyn ReadinessPort>,
    emoji: Arc<EmojiFiles>,
    services: &Services,
    connect: ConnectRoutes,
) -> Registry {
    let mut registry = Registry::new();
    let routes = health::routes(readiness)
        .into_iter()
        .chain(auth_paths::routes())
        .chain(api_v1::routes(services))
        .chain(emoji::routes(emoji));
    for route in routes {
        registry
            .register(route)
            .expect("the built-in routes do not conflict");
    }
    for socket in api_v1::sockets::routes() {
        registry
            .register_socket(socket)
            .expect("the built-in upgrades do not conflict");
    }
    registry
        .register_connect(connect)
        .expect("one protected Connect transport");
    registry
}
