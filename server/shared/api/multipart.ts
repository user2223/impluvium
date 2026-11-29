// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryKey } from "./client";
import { registryRoutes, type RegistryRouteMap } from "./generated/routes.ts";
import type { AdminUploadFile } from "./shapes/AdminUploadFile";

export type MultipartKey = {
  [K in RegistryKey]: RegistryRouteMap[K]["body"]["codec"] extends "multipart"
    ? K
    : never;
}[RegistryKey];

/** Fields come from the route descriptor, before FormData erases their names and types. */
export type MultipartFields<K extends MultipartKey> =
  RegistryRouteMap[K]["body"]["descriptor"];

type MultipartArguments = {
  [K in MultipartKey]: [key: K, fields: MultipartFields<K>];
}[MultipartKey];

type ExtraFields<K extends MultipartKey, Fields> = Fields extends unknown
  ? Exclude<keyof Fields, keyof MultipartFields<K>>
  : never;

// Check each tuple separately, including extra fields on variables and spread arguments.
type ExactMultipartArguments<Args> = Args extends [
  infer K extends MultipartKey,
  infer Fields,
]
  ? ExtraFields<K, Fields> extends never
    ? Args
    : never
  : never;

export function multipartFiles(files: Iterable<File>): AdminUploadFile[] {
  return Array.from(files, (file) => ({
    name: file.name,
    filename: file.name,
    content: file,
  }));
}

/** File parts keep their order, duplicate names and original bytes. Text is never coerced. */
export function registryMultipart<Args extends MultipartArguments>(
  ...args: Args & NoInfer<ExactMultipartArguments<Args>>
): FormData {
  const [key, fields]: MultipartArguments = args;
  if (registryRoutes[key]?.request.codec !== "multipart") {
    throw new TypeError("Expected a multipart registry route");
  }
  const form = new FormData();
  for (const [name, value] of Object.entries(fields)) {
    if (value === undefined) continue;
    if (name === "files") {
      if (!Array.isArray(value))
        throw new TypeError("Expected multipart files");
      for (const file of value as AdminUploadFile[]) {
        if (!file.filename)
          throw new TypeError("A multipart filename is required");
        const content =
          file.content instanceof Blob
            ? file.content
            : new Blob([file.content]);
        form.append(file.name ?? file.filename, content, file.filename);
      }
    } else {
      if (typeof value !== "string")
        throw new TypeError(`Expected multipart text: ${name}`);
      form.append(name, value);
    }
  }
  return form;
}
