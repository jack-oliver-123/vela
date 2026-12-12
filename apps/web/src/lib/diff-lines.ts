export function diffLines(patch: string) {
  let oldLine: number | null = null;
  let newLine: number | null = null;
  return patch.replace(/\r?\n$/, '').split(/\r?\n/).map((text) => {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(text);
    if (hunk) {
      oldLine = Number(hunk[1]);
      newLine = Number(hunk[2]);
    } else if (oldLine !== null && newLine !== null) {
      if (text.startsWith('-')) return { text, oldLine: oldLine++, newLine: null };
      if (text.startsWith('+')) return { text, oldLine: null, newLine: newLine++ };
      if (text.startsWith(' ')) return { text, oldLine: oldLine++, newLine: newLine++ };
    }
    return { text, oldLine: null, newLine: null };
  });
}
