// Regression tests for the CDP readiness/fallback logic in
// windows-webview.cjs (issue #183). Run with `node --test`; the smoke
// script itself only runs on a Windows runner.
const assert = require('node:assert/strict');
const { test } = require('node:test');
const {
  CdpUnavailableError,
  isVelaTarget,
  pickVelaPage,
  reservePort,
  waitForVelaTarget,
} = require('./windows-webview.cjs');

const velaTarget = { type: 'page', title: 'Vela', url: 'http://tauri.localhost/' };
const foreignTarget = { type: 'page', title: 'Other', url: 'http://127.0.0.1:3000/' };

function jsonResponse(body) {
  return { ok: true, status: 200, json: async () => body };
}

function sequenceFetch(steps) {
  let index = 0;
  return async () => {
    const step = steps[Math.min(index, steps.length - 1)];
    index += 1;
    if (step instanceof Error) throw step;
    return step;
  };
}

const fast = { timeoutMs: 200, pollMs: 5 };

test('isVelaTarget requires page type, Vela title and Tauri origin', () => {
  assert.equal(isVelaTarget(velaTarget), true);
  assert.equal(isVelaTarget({ ...velaTarget, url: 'https://tauri.localhost/index.html' }), true);
  assert.equal(isVelaTarget(foreignTarget), false);
  assert.equal(isVelaTarget({ ...velaTarget, title: 'Other' }), false);
  assert.equal(isVelaTarget({ ...velaTarget, type: 'service_worker' }), false);
  assert.equal(isVelaTarget({ ...velaTarget, url: 'http://tauri.localhost.evil.example/' }), false);
  assert.equal(isVelaTarget({ ...velaTarget, url: 'not a url' }), false);
  assert.equal(isVelaTarget(null), false);
  assert.equal(isVelaTarget(undefined), false);
});

test('waitForVelaTarget survives fetch and JSON parse failures', async () => {
  const fetchImpl = sequenceFetch([
    new Error('connect ECONNREFUSED'),
    { ok: true, status: 200, json: async () => { throw new SyntaxError('Unexpected token'); } },
    { ok: false, status: 503, json: async () => [] },
    jsonResponse([foreignTarget]),
    jsonResponse([foreignTarget, velaTarget]),
  ]);
  const target = await waitForVelaTarget('http://127.0.0.1:1', { ...fast, fetchImpl });
  assert.equal(target, velaTarget);
});

test('waitForVelaTarget expiry is CDP-unavailable, not a connect-anyway', async () => {
  const fetchImpl = sequenceFetch([jsonResponse([foreignTarget])]);
  await assert.rejects(
    waitForVelaTarget('http://127.0.0.1:1', { timeoutMs: 40, pollMs: 5, fetchImpl }),
    error => error instanceof CdpUnavailableError
      && /no Vela page target/.test(error.message)
      && /Other/.test(error.message));
});

test('waitForVelaTarget expiry after parse failures is CDP-unavailable', async () => {
  const fetchImpl = sequenceFetch([
    { ok: true, status: 200, json: async () => { throw new SyntaxError('bad json'); } },
  ]);
  await assert.rejects(
    waitForVelaTarget('http://127.0.0.1:1', { timeoutMs: 40, pollMs: 5, fetchImpl }),
    error => error instanceof CdpUnavailableError && /bad json/.test(error.message));
});

test('waitForVelaTarget treats a non-array target list as not ready', async () => {
  const fetchImpl = sequenceFetch([jsonResponse({}), jsonResponse([velaTarget])]);
  const target = await waitForVelaTarget('http://127.0.0.1:1', { ...fast, fetchImpl });
  assert.equal(target, velaTarget);
});

test('app exit while waiting is a hard failure, not a UIA fallback', async () => {
  const fetchImpl = sequenceFetch([jsonResponse([])]);
  await assert.rejects(
    waitForVelaTarget('http://127.0.0.1:1', {
      ...fast, fetchImpl, isAppAlive: () => false,
    }),
    error => !(error instanceof CdpUnavailableError)
      && /Vela exited/.test(error.message));
});

test('pickVelaPage selects by Tauri origin across contexts', () => {
  const foreign = { url: () => 'http://127.0.0.1:3000/' };
  const vela = { url: () => 'https://tauri.localhost/' };
  const browser = {
    contexts: () => [
      { pages: () => [foreign] },
      { pages: () => [] },
      { pages: () => [vela] },
    ],
  };
  assert.equal(pickVelaPage(browser), vela);
  assert.equal(pickVelaPage({ contexts: () => [] }), undefined);
  assert.equal(
    pickVelaPage({ contexts: () => [{ pages: () => [foreign] }] }), undefined);
});

test('reservePort returns a usable ephemeral port', async () => {
  const port = await reservePort();
  assert.equal(Number.isInteger(port), true);
  assert.ok(port > 0 && port < 65536);
});
