// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { registryMultipart } from "../../../server/shared/api/multipart";
import type { UploadTarget } from "../../../server/shared/api/upload";
import type { AuthProvider, MfaMethod } from "../../../server/shared/api/shapes";
import { authProviderValues, mfaMethodValues } from "../../../server/shared/api/shapes/runtime";

declare const file: File;
const files = [{ name: file.name, filename: file.name, content: file }];

// Positive calls are mutation witnesses, including the targets constructed by the three parents.
export const gameTarget = { key: "POST /api/v1/admin/game/image", fields: { id: "sample" } } satisfies UploadTarget;
export const iconTarget = { key: "POST /api/v1/admin/company/{id}/icon", params: { id: "sample" }, fields: {} } satisfies UploadTarget;
export const bannerTarget = { key: "POST /api/v1/admin/company/{id}/banner", params: { id: "sample" }, fields: {} } satisfies UploadTarget;
export const logoTarget = { key: "POST /api/v1/admin/settings/logo" } satisfies UploadTarget;
registryMultipart(gameTarget.key, { files, ...gameTarget.fields });
registryMultipart(iconTarget.key, { files });
registryMultipart(bannerTarget.key, { files });
registryMultipart("POST /api/v1/admin/game/{id}/metadata", { files, name: "Sample", description: "" });
registryMultipart("POST /api/v1/admin/news", { files, title: "Sample", description: "", content: "", tags: '["one"]' });

declare const undecidedKey: typeof gameTarget.key | typeof iconTarget.key;
// @ts-expect-error Icon fields alone are incomplete when the key could select a game upload.
registryMultipart(undecidedKey, { files });
declare const pairedArguments:
  | [typeof gameTarget.key, { files: typeof files; id: string }]
  | [typeof iconTarget.key, { files: typeof files }];
registryMultipart(...pairedArguments);

// @ts-expect-error A game upload requires its descriptor's id text part.
registryMultipart("POST /api/v1/admin/game/image", { files });
// @ts-expect-error A misspelled multipart field must fail before FormData construction.
registryMultipart("POST /api/v1/admin/game/image", { files, gameId: "sample" });
// @ts-expect-error Multipart metadata text is not a number.
registryMultipart("POST /api/v1/admin/game/{id}/metadata", { files, name: 1 });
// @ts-expect-error News tags are JSON-encoded text, not an array.
registryMultipart("POST /api/v1/admin/news", { files, title: "", description: "", content: "", tags: ["one"] });
// @ts-expect-error Multipart routes alone can construct multipart bodies.
registryMultipart("GET /api/v1", { files });
// @ts-expect-error A logo is the whole body, not a part of a form.
registryMultipart(logoTarget.key, { files });
// @ts-expect-error Targets require brace params for company routes.
const wrongCompanyTarget: UploadTarget = { key: "POST /api/v1/admin/company/{id}/icon", fields: {} };
// @ts-expect-error A target's text fields are route-specific.
const wrongLogoTarget: UploadTarget = { key: "POST /api/v1/admin/settings/logo", fields: { id: "sample" } };
// @ts-expect-error The route does not have a title part.
registryMultipart(iconTarget.key, { files, title: "Sample" });
const extraGameFields = { files, id: "sample", unexpected: "text" };
// @ts-expect-error Extra multipart fields remain invalid when supplied through a variable.
registryMultipart("POST /api/v1/admin/game/image", extraGameFields);

type Exhaustive<T extends true> = T;
export type AuthValuesAreExhaustive = Exhaustive<[AuthProvider] extends [(typeof authProviderValues)[number]] ? true : false>;
export type MfaValuesAreExhaustive = Exhaustive<[MfaMethod] extends [(typeof mfaMethodValues)[number]] ? true : false>;
