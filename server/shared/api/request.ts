// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type {
  AnswerCodec,
  BodyCodec,
  HeaderMetadata,
  ParamMetadata,
  QueryFieldMetadata,
} from "./generated/routes";
import { readFailure, type ApiError } from "./error.ts";

export interface WireRoute {
  method: string;
  path: string;
  params: readonly ParamMetadata[];
  query: { codec: "url-encoded"; fields: readonly QueryFieldMetadata[] };
  request: { codec: BodyCodec };
  answers: readonly {
    status: number;
    kind: AnswerCodec;
    headers: readonly HeaderMetadata[];
  }[];
}

function record(value: unknown): Record<string, unknown> {
  if (value === undefined) return {};
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("Expected request fields");
  }
  return value as Record<string, unknown>;
}

function scalar(value: unknown, field: ParamMetadata): string {
  if (typeof value !== field.representation) {
    throw new Error(`Invalid representation for ${field.name}`);
  }
  const text = String(value);
  if (
    (field.validation === "hyphenated-uuid" &&
      !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(text)) ||
    (field.validation === "unsigned-decimal" &&
      (!/^\d+$/.test(text) ||
        !Number.isSafeInteger(Number(value)) ||
        (field.min !== undefined && Number(value) < field.min) ||
        (field.max !== undefined && Number(value) > field.max)))
  ) {
    throw new Error(`Invalid parameter: ${field.name}`);
  }
  return text;
}

export function registryURL(
  route: WireRoute,
  params?: unknown,
  query?: unknown,
): string {
  const values = record(params);
  const used = new Set<string>();
  const path = route.path.replace(/\{([A-Za-z0-9_]+)\}/g, (_, name: string) => {
    const field = route.params.find((field) => field.name === name);
    if (!field || !Object.hasOwn(values, name)) {
      throw new Error(`Missing path parameter: ${name}`);
    }
    const text = scalar(values[name], field);
    if (!text || text === "." || text === "..") {
      throw new Error(`Invalid path parameter: ${name}`);
    }
    used.add(name);
    return encodeURIComponent(text);
  });
  for (const name of Object.keys(values)) {
    if (!used.has(name)) throw new Error(`Unexpected path parameter: ${name}`);
  }
  const fields = record(query);
  const search = new URLSearchParams();
  for (const [name, value] of Object.entries(fields)) {
    const field = route.query.fields.find((field) => field.name === name);
    if (!field) throw new Error(`Unexpected query field: ${name}`);
    if (value === undefined) continue;
    if (field.codec === "repeated-key") {
      if (
        !Array.isArray(value) ||
        !value.every((item) => typeof item === "string")
      ) {
        throw new Error(`Expected repeated query values: ${name}`);
      }
      for (const item of value) search.append(name, item);
    } else {
      // CSV DTOs already contain the comma-separated wire string. Do not
      // reinterpret scalar strings or silently accept arrays for those fields.
      search.append(name, scalar(value, field));
    }
  }
  const suffix = search.toString();
  return suffix ? `${path}?${suffix}` : path;
}

export function registryBody(
  codec: BodyCodec,
  body: unknown,
  headers: Headers,
): BodyInit | undefined {
  if (headers.has("Content-Type")) {
    throw new Error("The registry owns Content-Type");
  }
  switch (codec) {
    case "none":
      if (body !== undefined) throw new Error("This route has no request body");
      return undefined;
    case "json": {
      const json = JSON.stringify(body);
      if (json === undefined) throw new Error("A JSON body is required");
      headers.set("Content-Type", "application/json");
      return json;
    }
    case "form": {
      if (body === undefined) throw new Error("A form body is required");
      const form = new URLSearchParams();
      for (const [name, value] of Object.entries(record(body))) {
        if (value === undefined) continue;
        if (typeof value !== "string") {
          throw new Error(`Invalid form field: ${name}`);
        }
        form.append(name, value);
      }
      headers.set("Content-Type", "application/x-www-form-urlencoded");
      return form;
    }
    case "multipart":
      if (!(body instanceof FormData)) {
        throw new Error("A FormData body is required");
      }
      return body;
    case "binary":
      if (
        !(body instanceof Blob) &&
        !(body instanceof Uint8Array && body.buffer instanceof ArrayBuffer)
      ) {
        throw new Error(
          "A Blob or ArrayBuffer-backed Uint8Array body is required",
        );
      }
      headers.set(
        "Content-Type",
        body instanceof Blob && body.type
          ? body.type
          : "application/octet-stream",
      );
      return body as Blob | Uint8Array<ArrayBuffer>;
  }
}

export type WireAnswer = {
  status: number;
  kind: AnswerCodec;
  headers: Readonly<Record<string, string | null>>;
  body?: unknown;
};
export type RegistryRequestError = Error & {
  response: { status: number; headers: Headers; _data?: unknown };
  apiError?: ApiError;
};

/** Select the declared status before interpreting any bytes. */
export async function registryAnswer(
  route: WireRoute,
  response: Response,
): Promise<WireAnswer> {
  const answer = route.answers.find(
    (answer) => answer.status === response.status,
  );
  if (!answer) {
    const error: RegistryRequestError = Object.assign(
      new Error(`Undeclared registry response status: ${response.status}`),
      {
        response: {
          status: response.status,
          headers: response.headers,
          _data: await response.text(),
        },
      },
    );
    const reading = readFailure(error);
    if (reading?.kind === "api") error.apiError = reading.error;
    throw error;
  }
  const result: WireAnswer = {
    status: answer.status,
    kind: answer.kind,
    // Forbidden browser headers (including Set-Cookie) remain null.
    headers: Object.fromEntries(
      answer.headers.map(({ name }) => [name, response.headers.get(name)]),
    ),
  };
  const media = response.headers
    .get("Content-Type")
    ?.split(";", 1)[0]
    ?.trim()
    .toLowerCase();
  switch (answer.kind) {
    case "text":
      if (!media?.startsWith("text/")) {
        void response.body?.cancel();
        throw new Error("Expected a text registry response");
      }
      return { ...result, body: await response.text() };
    case "empty":
      if (response.body !== null && (await response.arrayBuffer()).byteLength) {
        throw new Error("Expected an empty registry response");
      }
      return result;
    case "redirect":
      if (!response.headers.get("Location")) {
        throw new Error("A registry redirect requires Location");
      }
      void response.body?.cancel();
      return result;
    case "json":
      if (
        media !== "application/json" &&
        !/^application\/.+\+json$/.test(media ?? "")
      ) {
        void response.body?.cancel();
        throw new Error("Expected a JSON registry response");
      }
      return { ...result, body: await response.json() };
    case "binary":
    case "stream":
      if (!media) {
        void response.body?.cancel();
        throw new Error("Expected a binary registry response");
      }
      // Object metadata owns the media type, including for JSON files. The
      // declared binary/stream codec always keeps those bytes opaque.
      if (answer.kind === "binary") {
        return { ...result, body: await response.blob() };
      }
      if (!response.body) {
        throw new Error("Expected a streaming registry response");
      }
      return { ...result, body: response.body };
  }
}
