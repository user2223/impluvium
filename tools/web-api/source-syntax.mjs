// Keep template text opaque while visiting each interpolation as code. Nested
// templates, strings, comments and object braces retain their own boundaries.
export function tokenize(source) {
  let position = 0;
  function code(interpolation = false) {
    const tokens = [];
    const expressions = [];
    let braces = 0;
    while (position < source.length) {
      const start = position;
      const character = source[position];
      if (/\s/.test(character)) { position++; continue; }
      if (source.startsWith('//', position)) {
        while (position < source.length && source[position] !== '\n') position++;
        continue;
      }
      if (source.startsWith('/*', position)) {
        const end = source.indexOf('*/', position + 2);
        position = end === -1 ? source.length : end + 2;
        continue;
      }
      if (character === '"' || character === "'") {
        position++;
        while (position < source.length) {
          if (source[position] === '\\') position += 2;
          else if (source[position++] === character) break;
        }
      } else if (character === '`') {
        position++;
        let interpolated = false;
        while (position < source.length) {
          if (source[position] === '\\') position += 2;
          else if (source[position] === '`') { position++; break; }
          else if (source.startsWith('${', position)) {
            position += 2;
            interpolated = true;
            expressions.push(code(true));
          } else position++;
        }
        tokens.push(interpolated ? '<template>' : source.slice(start, position));
        continue;
      } else if (character === '}' && interpolation && braces === 0) {
        position++;
        break;
      } else if (/[A-Za-z_$]/.test(character)) {
        while (position < source.length && /[\w$]/.test(source[position])) position++;
      } else {
        if (character === '{') braces++;
        if (character === '}') braces--;
        position++;
      }
      tokens.push(source.slice(start, position));
    }
    return { tokens, expressions };
  }
  return code();
}

export const literal = (token) => token && /^["'`]/.test(token);
export function specifier(token) {
  return token.slice(1, -1).replace(
    /\\(?:u\{([0-9a-f]+)\}|u([0-9a-f]{4})|x([0-9a-f]{2})|(.))/gi,
    (_, point, unicode, byte, escaped) => point || unicode || byte
      ? String.fromCodePoint(Number.parseInt(point || unicode || byte, 16)) : escaped,
  );
}
