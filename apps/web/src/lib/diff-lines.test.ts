import { expect, it } from 'vitest';
import { diffLines } from './diff-lines';

it('maps annotations to actual old and new lines across CRLF hunks, never to headers', () => {
  const patch = ['--- a/中文.ts', '+++ b/中文.ts', '@@ -20,2 +40,3 @@', ' same', '-old', '+new', '+extra', '@@ -91 +112 @@', '-last', '+replacement'].join('\r\n');
  expect(diffLines(patch).map(({ oldLine, newLine }) => [oldLine, newLine])).toEqual([
    [null, null], [null, null], [null, null], [20, 40], [21, null], [null, 41], [null, 42], [null, null], [91, null], [null, 112],
  ]);
});
