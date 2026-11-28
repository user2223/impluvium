// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! GET/HEAD remain public with per-object checks, including anonymous read grants. Later
//! handlers resolve a completed account with object:read or use only anonymous permissions.
//! POST/DELETE require object:update/object:delete at the policy gate and an account in the
//! handler. No inherited creation/grant call grants write/delete (all grants are read), so
//! this does not remove a legitimate anonymous mutation. Policy-denied callers now receive
//! 401/403 instead of { success: false }. Missing objects or denied stored mutation permissions
//! still return { success: false }. A service token has no account and is rejected by the
//! policy gate for mutations. Admin status adds no per-object bypass. Denied reads are 404.
//! Match permission subjects exactly, never by an account-prefix startsWith comparison.
//! Internal grants apply only to a resolved account; anonymous grants apply to everyone.
//! Any stored permission permits reading; write/delete need their permission or a higher one.
//!
//! Validate ObjectParams before any storage access; reject unsafe names instead of sanitizing
//! into a different id. Uploads are raw nonempty bytes, limited to 32 MiB and protected by CSRF
//! for cookie callers. The registry bounds the complete body even when an eventual handler
//! reads a stream directly. These are existing objects: POST must not create a missing object.
//! POST can replace their bytes while GET advertises immutable caching. This inherited
//! replacement/cache mismatch remains open for the storage implementation.
//!
//! GET is binary-or-empty: 200 carries the stored bytes and metadata Content-Type, 304 has no
//! body. Authorize before reading a hash, evaluating If-None-Match or opening storage. Emit
//! ETag (empty when no hash), and for GET the existing Cache-Control value
//! private, max-age=31536000, s-maxage=31536000, immutable, including on 304. The route is not
//! forced no-store: the API default fills only an absent Cache-Control. Later handlers must
//! explicitly set this value to retain object caching. Errors remain no-store.
//! Every object reply sets X-Content-Type-Options: nosniff; 304 omits Content-Type.
//! This does not prevent active HTML or SVG served with its actual media type from
//! executing on the application origin. Before serving user uploads, the object handler
//! must enforce a trusted passive-media allowlist and use Content-Disposition: attachment
//! for everything else (including HTML, SVG and unknown media). Adding that disposition
//! requires extending the declared download header contract; do not trust upload MIME
//! metadata as an allowlist decision or silently change existing inline downloads here.
//!
//! The registry GET also answers HEAD. The later handler must inspect the request method:
//! HEAD checks permission, sets Content-Type on 200 and ETag, evaluates If-None-Match and returns 200/304
//! without fetching a download body, even when the backing source is missing. Hash computation
//! may still read storage, as it does today. Match Nitro's HEAD
//! comparison (a present request value equal to the actual hash); GET requires nonempty values.
//! HEAD sends the same Cache-Control as GET, including on 304. Axum strips
//! response bytes for HEAD, but avoiding the separate download fetch belongs to the handler.
//! Use ObjectReply::Head with the stored representation length for an unconditional HEAD;
//! an empty Downloaded value would incorrectly advertise Content-Length: 0.
//! The HEAD variant requires the token from ConditionalHeaders::head. Conditional GET and
//! HEAD replies also supply the representation length in ObjectReply::NotModified, so Axum
//! preserves that length on 304 instead of inferring zero from the empty body.

use server_api_types::contracts::object::ObjectMutation;

use super::{UPLOAD_BODY_LIMIT, account_right, limits, public};
use crate::registry::typed::{
    BinaryBody, ConditionalHeaders, Id, JsonReply, NoCookies, NoHeaders, Nothing, ObjectReply,
    PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetObjectId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ConditionalHeaders,
        cookies: NoCookies,
        reply: ObjectReply,
        method: Method::Get,
        path: "/api/v1/object/{id}",
        policy: public(
            "object access is checked against stored permissions, including anonymous grants, by the handler",
        ),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostObjectId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: BinaryBody,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ObjectMutation>,
        method: Method::Post,
        path: "/api/v1/object/{id}",
        policy: account_right("object:update"),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteObjectId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ObjectMutation>,
        method: Method::Delete,
        path: "/api/v1/object/{id}",
        policy: account_right("object:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetObjectId>().expect("the route is valid"),
        placeholder::<PostObjectId>().expect("the route is valid"),
        placeholder::<DeleteObjectId>().expect("the route is valid"),
    ]
}
