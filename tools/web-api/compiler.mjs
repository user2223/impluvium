import { createRequire } from 'node:module';
import { join } from 'node:path';

export function compiler(root) {
  const require = createRequire(join(root, 'server/package.json'));
  return require('typescript');
}

export function createProgram(root, virtualFiles = new Map(), extraRoots = []) {
  const ts = compiler(root);
  const configPath = join(root, 'server/server/tsconfig.json');
  const config = ts.readConfigFile(configPath, ts.sys.readFile);
  if (config.error) throw new Error(ts.flattenDiagnosticMessageText(config.error.messageText, '\n'));
  const parsed = ts.parseJsonConfigFileContent(config.config, ts.sys, join(root, 'server/server'));
  if (parsed.errors.length) throw new Error(formatDiagnostics(ts, parsed.errors));
  // The project type-checks with exactOptionalPropertyTypes off (server/tsconfig.json). With it on,
  // Prisma drops conditional includes from its result types and responses resolve to the wrong shape.
  const options = { ...parsed.options, exactOptionalPropertyTypes: false, noEmit: true, incremental: false, composite: false };
  const host = ts.createCompilerHost(options);
  const readFile = host.readFile.bind(host);
  const fileExists = host.fileExists.bind(host);
  host.readFile = (file) => virtualFiles.get(file) ?? readFile(file);
  host.fileExists = (file) => virtualFiles.has(file) || fileExists(file);
  const program = ts.createProgram({
    rootNames: [...parsed.fileNames, ...virtualFiles.keys(), ...extraRoots],
    options,
    host,
  });
  return { ts, program, checker: program.getTypeChecker() };
}

export function formatDiagnostics(ts, diagnostics) {
  return ts.formatDiagnostics(diagnostics, {
    getCanonicalFileName: (file) => file,
    getCurrentDirectory: () => '.',
    getNewLine: () => '\n',
  });
}

function handlerCallback(ts, source) {
  const assignment = source.statements.find(ts.isExportAssignment);
  const call = assignment?.expression;
  if (!call || !ts.isCallExpression(call)) throw new Error(`Unsupported handler export: ${source.fileName}`);
  const callback = call.arguments[0];
  if (!callback || (!ts.isArrowFunction(callback) && !ts.isFunctionExpression(callback))) {
    throw new Error(`Unsupported handler callback: ${source.fileName}`);
  }
  return callback;
}

export function inferHandlerResponseSource(ts, file, text) {
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
  const callback = handlerCallback(ts, source);
  if (!callback.type) return text;
  const colon = callback.getChildren(source).find((child) => child.kind === ts.SyntaxKind.ColonToken);
  if (!colon) throw new Error(`Missing response annotation delimiter: ${file}`);
  // A structural return annotation can hide fields in a returned variable.
  // Remove it from a compiler-only copy so the body determines the response.
  return text.slice(0, colon.getStart(source)) + text.slice(callback.type.end);
}

export function callbackResponseType(ts, checker, source) {
  const callback = handlerCallback(ts, source);
  if (callback.type) throw new Error(`Infer the handler response before comparing it: ${source.fileName}`);
  const signature = checker.getSignatureFromDeclaration(callback);
  if (!signature) throw new Error(`Missing handler signature: ${source.fileName}`);
  // Inspect the callback itself: a request-only generic on an H3 wrapper can
  // otherwise erase the inferred response through its default type parameter.
  const type = checker.getAwaitedType(checker.getReturnTypeOfSignature(signature));
  if (!type) throw new Error(`Unresolved awaited response: ${source.fileName}`);
  return type;
}
