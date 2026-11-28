// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryRouteMap, registryRoutes } from "./generated/routes";

export type RegistryKey = keyof RegistryRouteMap;
type Field<Name extends string, Value> = [Value] extends [never]
  ? { [K in Name]?: never }
  : Record<string, never> extends Value
    ? { [K in Name]?: Value }
    : { [K in Name]: Value };
type Body<K extends RegistryKey> = K extends RegistryKey
  ? RegistryRouteMap[K]["body"]["codec"] extends "binary"
    ? Blob | Uint8Array<ArrayBuffer>
    : RegistryRouteMap[K]["body"]["input"]
  : never;
type BodyField<Value> = [Value] extends [never]
  ? { body?: never }
  : undefined extends Value
    ? { body?: Value }
    : { body: Value };

export type RegistryOptions<K extends RegistryKey> = {
  signal?: AbortSignal;
  timeout?: number;
  headers?: HeadersInit;
} & Field<"params", RegistryRouteMap[K]["params"]> &
  Field<"query", RegistryRouteMap[K]["query"]> &
  BodyField<Body<K>>;

export type RegistryArguments<K extends RegistryKey> =
  Record<string, never> extends RegistryOptions<K>
    ? [options?: RegistryOptions<K>]
    : [options: RegistryOptions<K>];

type Metadata<K extends RegistryKey> =
  (typeof registryRoutes)[K]["answers"][number];
type HeadersFor<K extends RegistryKey, S> = Readonly<
  Record<
    Extract<Metadata<K>, { status: S }>["headers"][number]["name"],
    string | null
  >
>;
type BrowserAnswer<K extends RegistryKey, A> = A extends {
  status: infer S;
  kind: infer Kind;
  body: infer B;
}
  ? { status: S; kind: Kind; headers: HeadersFor<K, S> } & (Kind extends
      | "empty"
      | "redirect"
      ? { body?: never }
      : { body: B })
  : never;

/** Each status retains its own kind, declared headers and browser body. */
export type RegistryAnswer<K extends RegistryKey> = BrowserAnswer<
  K,
  RegistryRouteMap[K]["answers"]
>;
export type RegistryFetch = <K extends RegistryKey>(
  key: K,
  ...args: RegistryArguments<NoInfer<K>>
) => Promise<RegistryAnswer<K>>;
