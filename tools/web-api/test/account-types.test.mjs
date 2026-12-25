// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { dirname, relative } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkRegistryTypes } from '../check-registry-types.mjs';

const server = new URL('../../../server/', import.meta.url);
const api = new URL('shared/api/', server);
const fixture = fileURLToPath(new URL('fixtures/account-types.ts', import.meta.url));
const globalsPath = fileURLToPath(new URL('account-contract-globals.d.ts', server));
const globals = `
  import type { RegistryFetch } from "./shared/api/client";
  declare global {
    const $registryFetch: RegistryFetch;
    function useState<T>(key?: string): { value: T };
    function ref<T>(value: T): { value: T };
    function ref<T>(): { value: T | undefined };
    function computed<T>(getter: () => T): { readonly value: T };
    function watch<T>(source: { value: T }, change: () => void): void;
    function onMounted(callback: () => void): void;
    function useI18n(): { t(key: string): string };
    function useRoute(): { params: Record<string, string>; query: Record<string, string | undefined> };
    function useRouter(): { push(to: string | { query: Record<string, string | undefined>; path: string }): Promise<void> };
    function definePageMeta(meta: { layout: false | "admin" }): void;
    function useHead(head: { title: string }): void;
    function completeSignin(): Promise<void>;
    function announceSessionChange(): void;
    function useSigninName(): { value: string };
    function useSigninError(): (error: unknown) => Promise<string>;
    function createError(details: { statusCode: number; message?: string; statusMessage?: string; fatal?: boolean; cause?: unknown }): Error;
    const ModalType: { Notification: symbol };
    function createModal(type: symbol, props: { title: string; description: string }, onClose: (value: unknown, close: () => void) => void): void;
  }
`;

function resolveUiImports(source, file) {
  return source.replace(/from "~\/([^"]+)"/g, (_, specifier) => {
    const path = relative(dirname(file), fileURLToPath(new URL(specifier, server)));
    return `from "${path.startsWith('.') ? path : './' + path}"`;
  });
}

async function passkeyBinding(source) {
  const loop = source.match(/v-for="(\w+) in (passkeys)"/);
  const date = source.match(/<RelativeTime\s+:date="([^"]+)"/);
  const relativeTime = await readFile(new URL('components/RelativeTime.vue', server), 'utf8');
  const props = relativeTime.match(/defineProps<(\{[^}]+\})>\(\)/);
  assert.ok(loop && date && props, 'Missing the passkey loop or its RelativeTime prop binding');
  return `
    declare function checkRelativeTime(props: ${props[1]}): void;
    for (const ${loop[1]} of ${loop[2]}) checkRelativeTime({ date: ${date[1]} });
  `;
}

function mfaBindings(source) {
  const checks = [...source.matchAll(/v-if="(mfa\.includes\([^"]+\))"/g)];
  assert.equal(checks.length, 2);
  return checks.map(([, check]) => `void ${check};`).join('\n');
}

const userState = `
  function checkUserState(state: ReturnType<typeof useUser>) {
    state.value = null;
    state.value = undefined;
    // @ts-expect-error A boolean is outside the account state contract.
    state.value = false;
  }
`;

const consumersByName = {
  currentUser: 'composables/user.ts',
  signin: 'pages/auth/signin.vue',
  security: 'pages/account/security.vue',
  mfa: 'pages/auth/mfa/index.vue',
  simple: 'components/Auth/Simple.vue',
  mfaWebAuthn: 'pages/auth/mfa/webauthn.vue',
  setupWebAuthn: 'pages/mfa/setup/webauthn.vue',
  generalSettings: 'pages/admin/settings/index.vue',
  storeSettings: 'pages/admin/settings/store/index.vue',
  group: 'pages/admin/users/groups/[id].vue',
  userTokens: 'pages/account/tokens.vue',
  adminTokens: 'pages/admin/settings/tokens.vue',
};
const probePath = (file) => file.replace(/\.(?:vue|ts)$/, '.account-contract.ts');
const probes = new Map();
const inputs = new Map([[globalsPath, globals]]);
for (const [name, file] of Object.entries(consumersByName)) {
  const source = await readFile(new URL(file, server), 'utf8');
  const script = file.endsWith('.vue') ? source.match(/<script setup lang="ts">([\s\S]*?)<\/script>/)?.[1] : source;
  assert.ok(script, `Missing TypeScript script in ${file}`);
  const probe = fileURLToPath(new URL(probePath(file), server));
  // The icon imports are used only by the template. Use the real browser
  // WebAuthn and serialization library types in the setup scripts.
  const setup = resolveUiImports(script, probe)
    .replace(/^import \{[^}]*\} from "@heroicons\/vue\/[^"]+";$/gm, '');
  const bindings = name === 'security' ? await passkeyBinding(source)
    : name === 'mfa' ? mfaBindings(source)
    : name === 'currentUser' ? userState : '';
  inputs.set(probe, `export {};\n${setup}\n${bindings}`);
  probes.set(name, probe);
}
const ageRatings = fileURLToPath(new URL('utils/ageRatings.ts', server));
inputs.set(ageRatings, resolveUiImports(await readFile(ageRatings, 'utf8'), ageRatings));

const roots = [fixture, globalsPath, ...probes.values()];
const clean = /all 3 wrapper modules/;
test('the strict registry program checks the account fixture and production callers', async () => {
  assert.match(await checkRegistryTypes(roots, inputs), clean);
});

const groupMembers = /("PATCH \/api\/v1\/admin\/groups\/\{id\}\/members": Route<[^\n]+) \| Answer<204, "empty", never>>;/;
const tokenParams = (scope) => new RegExp(`("DELETE /api/v1/${scope}/token/\\{id\\}": Route<"DELETE", "/api/v1/${scope}/token/\\{id\\}", \\{ )"id": string`);

for (const [module, before, after, consumers] of [
  ['shapes/AuthInfo.ts', 'oidcProviderName?: string', 'providerName?: string', ['signin']],
  ['shapes/CurrentUser.ts', 'UserAccount | null', 'UserAccount', ['currentUser']],
  ['shapes/PasskeySummary.ts', 'created: Timestamp', 'created: number', ['security']],
  ['shapes/MfaMethod.ts', '"TOTP"', '"NewFactor"', ['mfa']],
  ['shapes/AssertionResponse.ts', 'signature: string', 'signedData: string', ['mfaWebAuthn']],
  ['shapes/AttestationResponse.ts', 'attestationObject: string', 'attestation: string', ['setupWebAuthn']],
  ['shapes/AdminSettingsPatch.ts', 'generalSettings?: GeneralSettings', 'generalSettings: GeneralSettings', ['storeSettings']],
  ['shapes/GeneralSettings.ts', 'mLogoObjectId: string | null', 'mLogoObjectId?: string', ['generalSettings']],
  ['generated/routes.ts', groupMembers, '$1>;', ['group']],
  ['generated/routes.ts', tokenParams('user'), '$1"tokenId": string', ['userTokens']],
  ['generated/routes.ts', tokenParams('admin'), '$1"tokenId": string', ['adminTokens']],
  ['shapes/TokenCreate.ts', 'expiry?: string', 'expiry?: number', ['userTokens', 'adminTokens']],
]) test(`account mutation in ${module} (${before}) fails the expected consumers and restoration passes`, async () => {
  const file = fileURLToPath(new URL(module, api));
  const source = await readFile(file, 'utf8');
  const mutated = source.replace(before, after);
  assert.notEqual(mutated, source);
  const expected = consumers.map((name) => `server/${probePath(consumersByName[name])}`);
  expected.push('fixtures/account-types.ts');
  await assert.rejects(checkRegistryTypes(roots, new Map([...inputs, [file, mutated]])), (error) => {
    for (const file of expected) assert.ok(error.message.includes(file), `Missing diagnostic in ${file}:\n${error.message}`);
    return true;
  });
  assert.match(await checkRegistryTypes(roots, inputs), clean);
});
