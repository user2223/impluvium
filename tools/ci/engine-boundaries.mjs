import path from 'node:path';
import { lineAt, read } from './common.mjs';
import { rustCode } from './check-features.mjs';

export const engineBuildPackages = [
  'impluvium-platform', 'impluvium-engine', 'impluvium-launch', 'impluvium-builder',
  'impluvium-cli', 'impl-log', 'impluvium-testkit',
];

const platform = 'impluvium-platform';
const core = 'impluvium-engine';
const testkit = 'impluvium-testkit';
const protocol = 'impluvium-protocol';
const http = /^(?:axum|connectrpc|curl|h2|http|hyper|native-tls|openssl|reqwest|rustls|ureq)(?:-|$)/;
const relative = (root, file) => path.relative(root, file).split(path.sep).join('/');
const classified = (pkg, root, entries) => {
  const entry = entries?.[pkg.name];
  return pkg.source === null && entry?.manifest === relative(root, pkg.manifest_path) ? entry : undefined;
};

function requestsProtocolTransport(parent, edge, target) {
  const declarations = parent.dependencies.filter(dep => dep.kind !== 'dev' && dep.name === protocol &&
    (dep.rename ?? dep.name).replaceAll('-', '_') === edge.name);
  const aliases = new Set(declarations.map(dep => dep.rename ?? dep.name));
  const requested = new Set(declarations.flatMap(dep => [...dep.features, ...(dep.uses_default_features ? ['default'] : [])]));
  for (const forwarding of Object.values(parent.features ?? {}).flat()) {
    const [alias, feature] = forwarding.split('/');
    if (feature && aliases.has(alias.replace(/\?$/, ''))) requested.add(feature);
  }
  for (const feature of requested) {
    if (['client', 'server', 'server-test-support'].includes(feature)) return true;
    for (const forwarded of target.features?.[feature] ?? []) requested.add(forwarded);
  }
  return false;
}

export function engineDependencyIssues(metadata, root, entries) {
  const packages = new Map(metadata.packages.map(pkg => [pkg.id, pkg]));
  const nodes = new Map(metadata.resolve.nodes.map(node => [node.id, node]));
  const issues = [];
  for (const origin of metadata.packages.filter(pkg => classified(pkg, root, entries)?.kind === 'product')) {
    const file = relative(root, origin.manifest_path);
    const visited = new Set([origin.id]);
    const queue = [{ id: origin.id, route: [origin.name] }];
    for (const { id, route } of queue) {
      for (const edge of nodes.get(id).deps) {
        if (edge.dep_kinds.every(kind => kind.kind === 'dev') || visited.has(edge.pkg)) continue;
        const target = packages.get(edge.pkg);
        const name = target.name;
        const local = classified(target, root, entries);
        const next = [...route, name];
        if (origin.name === core && local && name === protocol) {
          // All-feature metadata also enables transport for other workspace
          // callers. The protocol core profile checks its transport-free closure.
          if (requestsProtocolTransport(packages.get(id), edge, target)) {
            issues.push({ code: 'engine-dependency', file, line: 1,
              message: 'protocol transport features are forbidden in the engine core (' + next.join(' -> ') + ')' });
          }
          continue;
        }
        visited.add(edge.pkg);
        let message;
        if (local && name === testkit) message = 'engine products may use the test kit only as a dev-dependency';
        else if (origin.name === platform && local && [core, 'impl-log'].includes(name)) message = 'platform must be independent of engine and logging';
        else if (origin.name === core && (http.test(name) || (local && name === 'impluvium-client'))) message = 'HTTP dependencies are forbidden in the engine core';
        if (message) issues.push({ code: 'engine-dependency', file, line: 1, message: message + ' (' + next.join(' -> ') + ')' });
        queue.push({ id: edge.pkg, route: next });
      }
    }
  }
  return issues;
}

const filesystemNamespaces = ['std', 'tokio', 'async_std', 'cap_std', 'smol', 'rustix', 'nix'];
const namespaceAlias = new RegExp(String.raw`\b(?:use|extern\s+crate)\s+(?:::)?\s*(${filesystemNamespaces.join('|')})\s+as\s+((?:r#)?[A-Za-z_]\w*)\b`, 'g');
const pathMethod = /\bPath(?:Buf)?\s*::\s*(?:canonicalize|exists|is_dir|is_file|is_symlink|metadata|read_dir|read_link|symlink_metadata|try_exists)\b/;

function filesystemAccess(code) {
  const namespaces = [...filesystemNamespaces], standard = ['std'];
  for (const [, namespace, alias] of code.matchAll(namespaceAlias)) {
    namespaces.push(alias);
    if (namespace === 'std') standard.push(alias);
  }
  const filesystemPath = new RegExp([
    String.raw`\b(?:${namespaces.join('|')})\s*::\s*(?:os\s*::\s*\w+\s*::\s*)?(?:r#)?(?:fs|fs_utf8)\b`,
    String.raw`\b(?:${standard.join('|')})\s*::\s*env\s*::\s*(?:current_dir|set_current_dir)\b`,
  ].join('|'));
  return filesystemPath.exec(code) ?? pathMethod.exec(code) ?? filesystemImport(code, filesystemPath);
}

function filesystemImport(code, filesystemPath) {
  for (const statement of code.matchAll(/\buse\s+([^;]+);/g)) {
    if (!statement[1].includes('{')) continue;
    const groups = [[]];
    let segments = [], alias = false;
    for (const token of statement[1].match(/(?:r#)?[A-Za-z_]\w*|[{},]/g) ?? []) {
      if (token === '{') groups.push([...segments]);
      else if (token === '}' || token === ',') {
        if (token === '}') groups.pop();
        segments = [...(groups.at(-1) ?? [])];
        alias = false;
      } else if (token === 'as') alias = true;
      else if (!alias) {
        segments.push(token);
        if (filesystemPath.test(segments.join('::'))) return statement;
      }
    }
  }
  return null;
}

// Keep offsets intact for diagnostics. Whole Rust test targets are selected
// separately by Cargo. Inline unit test modules can use test-only operations.
function productCode(code) {
  if (/^\s*#\s*!\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/.test(code)) return '';
  const test = /#\s*\[\s*(?:test|cfg\s*\(\s*test\s*\))\s*\]\s*(?:#\s*\[[^\]]*\]\s*)*(?:mod\s+\w+\s*|(?:async\s+)?fn\s+\w+[^{};]*)\{/g;
  const mask = text => text.replace(/[^\n]/g, ' ');
  let start = 0, output = '';
  for (const match of code.matchAll(test)) {
    if (match.index < start) continue;
    let end = match.index + match[0].length, depth = 1;
    while (end < code.length && depth) {
      if (code[end] === '{') depth++;
      if (code[end] === '}') depth--;
      end++;
    }
    output += code.slice(start, match.index) + mask(code.slice(match.index, end));
    start = end;
  }
  return output + code.slice(start);
}

const panicSite = /\b(?:dbg|panic|todo|unimplemented|unreachable)\s*!|(?:\.|::)\s*(?:unwrap|expect)\b|\bpanic\s*::\s*panic_any\b/;

export function engineSourceIssues(metadata, root, entries, source) {
  const issues = [];
  for (const pkg of metadata.packages.filter(pkg => classified(pkg, root, entries)?.kind === 'product')) {
    const directory = path.posix.dirname(relative(root, pkg.manifest_path));
    const targets = new Set((pkg.targets ?? []).filter(target =>
      target.src_path && target.kind.some(kind => ['lib', 'bin', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro'].includes(kind)))
      .map(target => relative(root, target.src_path)));
    const files = source.files.map(item => item.path).filter(file =>
      file.endsWith('.rs') && (file.startsWith(directory + '/src/') || targets.has(file)));
    for (const file of files) {
      const code = productCode(rustCode(read(path.join(root, file)), file));
      const report = (match, message) => {
        if (match) issues.push({ code: 'engine-source', file, line: lineAt(code, match.index), message });
      };
      if (pkg.name !== platform) {
        report(/\bunsafe\b/.exec(code), 'unsafe Rust is reserved for the platform crate');
        report(filesystemAccess(code), 'direct file system access is reserved for the platform crate');
      }
      if (engineBuildPackages.includes(pkg.name)) report(panicSite.exec(code), 'forbidden panic or debug site in engine product code');
    }
  }
  return issues;
}
