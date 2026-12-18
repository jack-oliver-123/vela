import { expect, test } from 'vitest';
import { EVIDENCE_BYTES_LIMIT, previewEvidence } from './evidence-preview';
import images from './evidence-preview.fixtures.json';

const base64 = (text: string) => btoa(Array.from(new TextEncoder().encode(text), (value) => String.fromCharCode(value)).join(''));

test('accepts real raster image bytes using only detected MIME', () => {
  for (const [mime, payload] of Object.entries(images)) {
    expect(previewEvidence(payload, 'image')).toEqual({ kind: 'image', src: `data:image/${mime};base64,${payload}` });
  }
});

test('decodes Unicode and preserves HTML and SVG as plain text rather than markup', () => {
  const html = '<script>throw Error("blocked")</script>检验\n';
  expect(previewEvidence(base64(html), 'report')).toEqual({ kind: 'text', text: html, truncated: false });
  const svg = base64('<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>');
  expect(previewEvidence(svg, 'other').kind).toBe('text');
  expect(previewEvidence(svg, 'image').kind).toBe('unsupported');
});

test('rejects bad Base64, invalid UTF-8, binary controls and overly large inputs', () => {
  for (const bad of ['abcd###=', 'AAA\n', btoa('\x00bytes'), btoa('\xff')]) {
    expect(previewEvidence(bad, 'log').kind).toBe('unsupported');
  }
  expect(previewEvidence('A'.repeat(4 * Math.ceil((EVIDENCE_BYTES_LIMIT + 1) / 3)), 'log'))
    .toMatchObject({ kind: 'unsupported', message: expect.stringContaining('8 MiB') });
});

test('bounds preview text without splitting surrogate pairs', () => {
  const text = 'a'.repeat(128 * 1024 - 1);
  expect(previewEvidence(base64(text + '😀!'), 'log')).toEqual({ kind: 'text', text, truncated: true });
});
