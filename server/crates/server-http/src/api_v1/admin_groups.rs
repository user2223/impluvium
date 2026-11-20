// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Group administration inherits user:read for reads and user:delete for every mutation,
//! including creation and updates. No setup alternative. Later handlers validate nonempty
//! path ids, name length 2..=50, uniqueness, and existence (404). PATCH requires name;
//! omitted description resets it to empty. Lists sort by name and load only relation counts;
//! detail loads selected members and banned ratings. Membership replacement sets the complete
//! set, then reads scalars/members again: if the group disappears, answer 204, otherwise 200
//! JSON. Do not invent a ratings relation or a null JSON branch. Rating replacement validates
//! organization-specific vocabulary and runs delete/create in one transaction, returning the
//! bare stored array. Delete answers { success: true }, not 204. Keep member data no-store.
//! Complete membership lists accept up to 1 MiB of JSON. Contracts deliberately refuse explicit
//! nulls; Nitro strips top-level nulls and the UI never sends them.

use server_api_types::contracts::admin_groups::{
    AdminBannedRatings, AdminGroup, AdminGroupDetail, AdminGroupMembers, AdminGroupMembersPatch,
    AdminGroupRatingsPatch, AdminGroupWrite, AdminGroups,
};
use server_api_types::contracts::admin_users::UserDeleted;

use super::{JSON_BODY_LIMIT, LARGE_JSON_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{
    Id, JsonBody, JsonOrEmpty, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminGroups {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGroups>,
        method: Method::Get,
        path: "/api/v1/admin/groups",
        policy: admin_system("user:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminGroups {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminGroupWrite>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGroup>,
        method: Method::Post,
        path: "/api/v1/admin/groups",
        policy: admin_system("user:delete", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminGroupsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGroupDetail>,
        method: Method::Get,
        path: "/api/v1/admin/groups/{id}",
        policy: admin_system("user:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminGroupsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminGroupWrite>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGroup>,
        method: Method::Patch,
        path: "/api/v1/admin/groups/{id}",
        policy: admin_system("user:delete", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminGroupsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<UserDeleted>,
        method: Method::Delete,
        path: "/api/v1/admin/groups/{id}",
        policy: admin_system("user:delete", false),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminGroupsIdMembers {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminGroupMembersPatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonOrEmpty<AdminGroupMembers>,
        method: Method::Patch,
        path: "/api/v1/admin/groups/{id}/members",
        policy: admin_system("user:delete", false),
        limits: limits(LARGE_JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminGroupsIdRatings {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminGroupRatingsPatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminBannedRatings>,
        method: Method::Patch,
        path: "/api/v1/admin/groups/{id}/ratings",
        policy: admin_system("user:delete", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdminGroups>().expect("the route is valid"),
        placeholder::<PostAdminGroups>().expect("the route is valid"),
        placeholder::<GetAdminGroupsId>().expect("the route is valid"),
        placeholder::<PatchAdminGroupsId>().expect("the route is valid"),
        placeholder::<DeleteAdminGroupsId>().expect("the route is valid"),
        placeholder::<PatchAdminGroupsIdMembers>().expect("the route is valid"),
        placeholder::<PatchAdminGroupsIdRatings>().expect("the route is valid"),
    ]
}
