// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryAnswer, RegistryOptions } from "./client";
import {
  multipartFiles,
  registryMultipart,
  type MultipartFields,
  type MultipartKey,
} from "./multipart.ts";

type UploadKey = Extract<
  MultipartKey,
  | "POST /api/v1/admin/game/image"
  | "POST /api/v1/admin/company/{id}/icon"
  | "POST /api/v1/admin/company/{id}/banner"
  | "POST /api/v1/admin/settings/logo"
>;

type TextFields<K extends UploadKey> = Omit<MultipartFields<K>, "files">;
type UploadParams<K extends UploadKey> = Pick<RegistryOptions<K>, "params">;

/** Targets bind path parameters and text fields to the selected upload route. */
export type UploadTarget = {
  [K in UploadKey]: {
    key: K;
    fields: keyof TextFields<K> extends never
      ? Record<string, never>
      : TextFields<K>;
  } & UploadParams<K>;
}[UploadKey];

/** Shared construction used by the modal; route descriptor changes must also typecheck here. */
export function uploadMultipart(
  target: UploadTarget,
  selected: Iterable<File>,
): FormData {
  const files = multipartFiles(selected);
  switch (target.key) {
    case "POST /api/v1/admin/game/image":
      return registryMultipart(target.key, { files, id: target.fields.id });
    case "POST /api/v1/admin/company/{id}/icon":
      return registryMultipart(target.key, { files });
    case "POST /api/v1/admin/company/{id}/banner":
      return registryMultipart(target.key, { files });
    case "POST /api/v1/admin/settings/logo":
      return registryMultipart(target.key, { files });
    default: {
      const invalid: never = target;
      throw new Error(`Unsupported upload target: ${String(invalid)}`);
    }
  }
}

export type GameUpload = Extract<
  RegistryAnswer<"POST /api/v1/admin/game/image">,
  { status: 200 }
>["body"];
export type CompanyUpload =
  RegistryAnswer<"POST /api/v1/admin/company/{id}/icon">["body"];
export type LogoUpload =
  RegistryAnswer<"POST /api/v1/admin/settings/logo">["body"];
