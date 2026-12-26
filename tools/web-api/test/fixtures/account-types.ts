// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { $registryFetch } from "../../../../server/composables/request";
import type { CurrentUser } from "../../../../server/shared/api/shapes/CurrentUser";

export async function accountContractTest() {
  const userState: { value: CurrentUser | undefined } = { value: undefined };
  const { body: currentUser } = await $registryFetch("GET /api/v1/user");
  userState.value = currentUser;
  const anonymous: CurrentUser = null;
  const { body: mfa } = await $registryFetch("GET /api/v1/user/mfa");
  const credentials = mfa.mecs.WebAuthn?.credentials;
  if (Array.isArray(credentials)) {
    for (const passkey of credentials) {
      const timestamp: string = passkey.created;
      void Date.parse(timestamp);
    }
  }
  const { body: methods } = await $registryFetch("GET /api/v1/auth/mfa");
  methods.includes("TOTP");
  const { body: auth } = await $registryFetch("GET /api/v1/auth");
  const provider: string | undefined = auth.oidcProviderName;
  auth.enabledAuthProviders.includes("OpenID");
  void [userState, anonymous, provider];

  const assertion = {
    id: "credential",
    rawId: "credential",
    type: "public-key" as const,
    response: { clientDataJSON: "client", authenticatorData: "authenticator", signature: "signature" },
    clientExtensionResults: {},
  };
  for (const key of [
    "POST /api/v1/auth/passkey/finish",
    "POST /api/v1/auth/mfa/webauthn/finish",
  ] as const) {
    await $registryFetch(key, { body: assertion });
  }
  const registration = {
    id: "credential",
    rawId: "credential",
    type: "public-key" as const,
    response: { clientDataJSON: "client", attestationObject: "attestation" },
    clientExtensionResults: {},
  };
  await $registryFetch("POST /api/v1/user/mfa/webauthn/finish", { body: registration });
  // @ts-expect-error Authentication uses a signed assertion.
  await $registryFetch("POST /api/v1/auth/passkey/finish", { body: registration });
  // @ts-expect-error Registration uses an attestation.
  await $registryFetch("POST /api/v1/user/mfa/webauthn/finish", { body: assertion });

  await $registryFetch("PATCH /api/v1/admin/settings", { body: {} });
  const { body: { id: logoId } } = await $registryFetch("POST /api/v1/admin/settings/logo", {
    body: new Blob(),
  });
  for (const mLogoObjectId of [null, logoId]) {
    const { body: settings } = await $registryFetch("PATCH /api/v1/admin/settings", {
      body: { generalSettings: { serverName: "Sample", mLogoObjectId } },
    });
    const logo: string | null = settings.generalSettings.mLogoObjectId;
    void logo;
  }
  // @ts-expect-error A present general settings section requires the logo field.
  await $registryFetch("PATCH /api/v1/admin/settings", { body: { generalSettings: { serverName: "Sample" } } });
  // @ts-expect-error Omit the section to leave it unchanged.
  await $registryFetch("PATCH /api/v1/admin/settings", { body: { generalSettings: null } });

  const membership = await $registryFetch("PATCH /api/v1/admin/groups/{id}/members", {
    params: { id: "group" },
    body: { userIds: ["user"] },
  });
  if (membership.status === 200) {
    const name: string = membership.body.users[0].displayName;
    void name;
  }
  if (membership.status === 204) {
    // @ts-expect-error A concurrent deletion has no members body.
    void membership.body.users;
  }
  // @ts-expect-error The member replacement body uses userIds.
  await $registryFetch("PATCH /api/v1/admin/groups/{id}/members", { params: { id: "group" }, body: { users: ["user"] } });

  const tokenBody = { name: "Sample", acls: ["read"], expiry: "2030-01-01T12:00:00+01:00" };
  for (const key of ["POST /api/v1/user/token", "POST /api/v1/admin/token"] as const) {
    const { body: { token } } = await $registryFetch(key, { body: tokenBody });
    const tokenValue: string = token;
    void tokenValue;
    await $registryFetch(key, { body: { name: "Sample", acls: ["read"] } });
    // @ts-expect-error The wire expiry is an optional date-time string.
    await $registryFetch(key, { body: { name: "Sample", acls: ["read"], expiry: 0 } });
  }
  // Inline property checks catch accidental changes to optional fields.
  await $registryFetch("POST /api/v1/user/token", { body: { ...tokenBody, expiry: tokenBody.expiry } });
  const params = { id: "02d50a8e-f36b-4c9b-a6cc-f1d5d2c9d4d2" };
  await $registryFetch("DELETE /api/v1/user/token/{id}", { params });
  await $registryFetch("DELETE /api/v1/admin/token/{id}", { params });
  // @ts-expect-error Token deletion uses a path parameter rather than a body.
  await $registryFetch("DELETE /api/v1/user/token/{id}", { body: params });
  // @ts-expect-error Registry placeholders use braces.
  await $registryFetch("DELETE /api/v1/admin/token/:id", { params });
}
