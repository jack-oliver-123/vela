export const EVIDENCE_BYTES_LIMIT = 8 * 1024 * 1024;
const TEXT_LIMIT = 128 * 1024;
const BASE64_LIMIT = 4 * Math.ceil(EVIDENCE_BYTES_LIMIT / 3);

export type EvidencePreview =
  | { kind: 'image'; src: string }
  | { kind: 'text'; text: string; truncated: boolean }
  | { kind: 'unsupported'; message: string };

function imageType(bytes: Uint8Array) {
  const starts = (signature: number[], offset = 0) =>
    signature.every((value, index) => bytes[index + offset] === value);
  if (starts([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) return 'image/png';
  if (starts([0xff, 0xd8, 0xff])) return 'image/jpeg';
  if (starts([0x52, 0x49, 0x46, 0x46]) && starts([0x57, 0x45, 0x42, 0x50], 8)) return 'image/webp';
  if (starts([0x47, 0x49, 0x46, 0x38, 0x37, 0x61]) || starts([0x47, 0x49, 0x46, 0x38, 0x39, 0x61])) return 'image/gif';
  if (starts([0x42, 0x4d]) && bytes.length >= 26) return 'image/bmp';
  return null;
}

export function previewEvidence(encoded: string, kind: string): EvidencePreview {
  const malformed = { kind: 'unsupported', message: '证据编码无效，无法预览。' } as const;
  const tooLarge = { kind: 'unsupported', message: '证据超过 8 MiB，无法预览。' } as const;
  if (encoded.length > BASE64_LIMIT) return tooLarge;
  if (encoded.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$(?![\s\S])/.test(encoded)) return malformed;
  let decoded: string;
  try {
    decoded = atob(encoded);
  } catch {
    return malformed;
  }
  if (decoded.length > EVIDENCE_BYTES_LIMIT) return tooLarge;
  const bytes = new Uint8Array(decoded.length);
  for (let index = 0; index < decoded.length; index++) bytes[index] = decoded.charCodeAt(index);

  if (kind === 'image') {
    const mime = imageType(bytes);
    return mime ? { kind: 'image', src: `data:${mime};base64,${encoded}` }
      : { kind: 'unsupported', message: '图片格式不受支持或文件已损坏。' };
  }

  try {
    const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    // TextDecoder accepts NUL and other control bytes, common in non-text files.
    if (/[\u0000-\u0008\u000e-\u001a\u001c-\u001f\u007f]/u.test(text)) {
      return { kind: 'unsupported', message: '此二进制文件无法预览。' };
    }
    const truncated = text.length > TEXT_LIMIT;
    // Do not leave a detached UTF-16 high surrogate at the cut boundary.
    return { kind: 'text', text: text.slice(0, TEXT_LIMIT).replace(/[\ud800-\udbff]$/, ''), truncated };
  } catch {
    return { kind: 'unsupported', message: '此文件不是 UTF-8 文本，无法预览。' };
  }
}
