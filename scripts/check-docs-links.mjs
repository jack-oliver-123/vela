#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve } from 'node:path';

const root = execFileSync('git', ['rev-parse', '--show-toplevel'], {
  encoding: 'utf8',
}).trim();
const files = execFileSync('git', ['ls-files', '-z', '--', '*.md'], {
  cwd: root,
  encoding: 'utf8',
})
  .split('\0')
  .filter((file) => file && !/(^|\/)(node_modules|dist|build|target|\.git)(\/|$)/.test(file));

const errors = [];
const slugCache = new Map();
let linkCount = 0;

function slugify(text) {
  return text
    .replace(/<[^>]+>/g, '')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/`([^`]*)`/g, '$1')
    .replace(/[*_~]/g, '')
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\p{M}\s_-]/gu, '')
    .replace(/ /g, '-');
}

function anchors(file) {
  if (slugCache.has(file)) return slugCache.get(file);
  const found = new Set();
  const counts = new Map();
  let fence = null;
  for (const line of readFileSync(file, 'utf8').split(/\r?\n/)) {
    const marker = line.match(/^\s*(`{3,}|~{3,})/);
    if (marker) {
      if (!fence) fence = marker[1][0];
      else if (marker[1][0] === fence) fence = null;
      continue;
    }
    if (fence) continue;
    const heading = line.match(/^#{1,6}\s+(.+?)\s*#*\s*$/);
    if (heading) {
      const base = slugify(heading[1]);
      const count = counts.get(base) ?? 0;
      counts.set(base, count + 1);
      found.add(count ? `${base}-${count}` : base);
    }
    for (const match of line.matchAll(/<a\s+[^>]*(?:id|name)=["']([^"']+)["']/gi)) {
      found.add(match[1]);
    }
  }
  slugCache.set(file, found);
  return found;
}

function checkLink(file, lineNumber, rawTarget) {
  const target = rawTarget.replace(/^<|>$/g, '');
  if (!target || /^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(target)) return;
  linkCount += 1;
  const hash = target.indexOf('#');
  let pathPart = hash === -1 ? target : target.slice(0, hash);
  let anchor = hash === -1 ? '' : target.slice(hash + 1);
  try {
    pathPart = decodeURIComponent(pathPart);
    anchor = decodeURIComponent(anchor);
  } catch {
    errors.push(`${file}:${lineNumber}: malformed URL encoding -> ${target}`);
    return;
  }
  const absolute = !pathPart
    ? resolve(root, file)
    : pathPart.startsWith('/')
      ? resolve(root, `.${pathPart}`)
      : resolve(dirname(resolve(root, file)), pathPart);
  const rel = relative(root, absolute);
  if (rel.startsWith('..') || isAbsolute(rel)) {
    errors.push(`${file}:${lineNumber}: link escapes repository -> ${target}`);
    return;
  }
  if (!existsSync(absolute)) {
    errors.push(`${file}:${lineNumber}: missing target -> ${target}`);
    return;
  }
  if (anchor && /\.md$/i.test(absolute)) {
    if (!anchors(absolute).has(anchor)) {
      errors.push(`${file}:${lineNumber}: missing anchor #${anchor} -> ${target}`);
    }
  }
}

for (const file of files) {
  let fence = null;
  readFileSync(resolve(root, file), 'utf8')
    .split(/\r?\n/)
    .forEach((rawLine, index) => {
      const marker = rawLine.match(/^\s*(`{3,}|~{3,})/);
      if (marker) {
        if (!fence) fence = marker[1][0];
        else if (marker[1][0] === fence) fence = null;
        return;
      }
      if (fence) return;
      const line = rawLine.replace(/`+[^`]*`+/g, (code) => ' '.repeat(code.length));
      for (const match of line.matchAll(/!?\[[^\]]*\]\(\s*(<[^>]+>|(?:[^()\s]|\([^()]*\))+)(?:\s+(?:"[^"]*"|'[^']*'))?\s*\)/g)) {
        checkLink(file, index + 1, match[1]);
      }
      const definition = line.match(/^\s*\[[^\]]+\]:\s*(<[^>]+>|\S+)/);
      if (definition) checkLink(file, index + 1, definition[1]);
    });
}

if (errors.length) {
  for (const error of errors) console.error(error);
  console.error(`\n${errors.length} broken link(s) in ${files.length} Markdown files.`);
  process.exit(1);
}
console.log(`OK: ${linkCount} relative links checked in ${files.length} Markdown files.`);
