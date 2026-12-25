// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

/** Runs the script of a page without a browser: the test plays Nuxt and the server. */

import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import { failureStatus, failureText, readFailure } from '../../../server/shared/api/error.ts';

const server = new URL('../../../server/', import.meta.url);
const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
export const refused = (status, code, fields) => Object.assign(new Error(), {
  response: { status, headers: new Headers() },
  data: { code, message: `Refused: ${code}.`, request_id: 'request', ...(fields && { fields }) },
});

/** Runs the script of a page, or a composable, with the names it finds in Nuxt. */
export async function run(file, context, result) {
  const source = await readFile(new URL(file, server), 'utf8');
  const script = file.endsWith('.vue') ? source.match(/<script setup lang="ts">([\s\S]*?)<\/script>/)[1] : source;
  const code = stripTypeScriptTypes(script)
    .replace(/^import \{[^}]*\} from "[^"]+";$/gm, '')
    .replaceAll('export ', '');
  return new AsyncFunction(...Object.keys(context), `${code}\nreturn { ${result} };`)(...Object.values(context));
}

/** A browser at an address. `answer` gets every request. */
export async function browser(address, answer) {
  const url = new URL(address, 'https://games.example.test');
  const state = { requests: [], went: [], signinName: { value: '' }, emitted: [] };
  const context = {
    failureStatus, failureText, readFailure,
    throwAccountLoadError: (error) => { throw error; },
    ref: (value) => ({ value }),
    reactive: (value) => value,
    useSigninError: () => async () => 'other',
    computed: (get) => ({ get value() { return get(); } }),
    useState: () => state.signinName,
    useI18n: () => ({ t: (key) => key }),
    watch: () => {},
    useHead: () => {},
    definePageMeta: () => {},
    defineModel: () => ({ value: true }),
    defineEmits: () => (...event) => { state.emitted.push(event); },
    useRoute: () => ({ path: url.pathname, hash: url.hash, fullPath: url.pathname + url.search }),
    useRouter: () => ({
      replace: async (target) => { state.went.push(['replace', target]); },
      push: async (target) => { state.went.push(['push', target]); },
    }),
    $registryFetch: async (key, options) => {
      state.requests.push([key, options?.body]);
      return { body: await answer(key) };
    },
  };
  Object.assign(context, await run('composables/link.ts', context, 'takeCode, isInvalidLink, useOneTimeLink, useSigninName'));
  Object.assign(context, await run('composables/recent-signin.ts', context, 'useRecentSignin'));
  return { ...state, context };
}
