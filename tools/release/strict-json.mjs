import { InputError, lineAt, problem } from '../ci/common.mjs';

export function parseStrictJson(source, file) {
  let value;
  try {
    value = JSON.parse(source);
  } catch (error) {
    const offset = Number(/position (\d+)/.exec(error.message)?.[1] ?? 0);
    throw new InputError(problem(file, lineAt(source, offset), 'invalid JSON'));
  }

  // Syntax is already valid, so only object keys can be strings followed by a colon.
  const objects = [];
  for (const match of source.matchAll(/("(?:[^"\\]|\\.)*")([ \t\r\n]*:)?|[{}]/g)) {
    const [token, string, colon] = match;
    if (token === '{') objects.push(new Set());
    else if (token === '}') objects.pop();
    else if (colon) {
      const key = JSON.parse(string);
      const keys = objects.at(-1);
      if (keys.has(key)) {
        throw new InputError(problem(file, lineAt(source, match.index), `duplicate JSON key ${JSON.stringify(key)}`));
      }
      keys.add(key);
    }
  }
  return value;
}
