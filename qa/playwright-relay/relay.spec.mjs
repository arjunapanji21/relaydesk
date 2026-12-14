// Playwright fixture tests for the RelayDesk worker inject + observer
// scripts. The scripts under test are dumped from relay-core itself
// (cargo run --example dump_scripts), so these tests exercise the
// exact JavaScript the app evals in worker webviews.
//
// Run (from the repo root, with Playwright installed):
//   cd qa/playwright-relay && npx playwright test
//
// The fixtures simulate provider DOM patterns; they are NOT the real
// muse.ai DOM (that inspection happens on the owner's machine).
import { test, expect } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');
const scriptCache = new Map();

function dumpScripts(preset, prompt) {
  const key = `${preset}\n${prompt}`;
  if (!scriptCache.has(key)) {
    const out = execFileSync(
      'cargo',
      ['run', '--quiet', '--example', 'dump_scripts', '--', preset, prompt],
      {
        cwd: path.join(repoRoot, 'crates', 'relay-core'),
        env: { ...process.env, PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH}` },
        encoding: 'utf8',
      },
    );
    scriptCache.set(key, JSON.parse(out));
  }
  return scriptCache.get(key);
}

// Stub the Tauri IPC bridge the observer reports through. Payloads are
// collected on window.__reports; the stub answers { completed: false }
// (Rust decides completion — covered by relay-core unit tests).
async function stubIpc(page) {
  await page.evaluate(() => {
    window.__reports = [];
    window.__TAURI_INTERNALS__ = {
      invoke: (cmd, args) => {
        window.__reports.push({ cmd, payload: args.payload });
        return Promise.resolve({ completed: false });
      },
    };
  });
}

async function reports(page) {
  return page.evaluate(() => window.__reports);
}

test('muse preset: React-controlled textarea receives prompt, new reply observed', async ({ page }) => {
  const { inject, observer } = dumpScripts('muse', 'halo test 123');
  await page.goto(`file://${path.join(here, 'fixture-textarea.html')}`);
  await stubIpc(page);

  // Observer first (baseline = the old reply), then inject — the same
  // order worker_host::inject_prompt uses.
  await page.evaluate(observer);
  await page.evaluate(inject);

  // The prompt must actually send: user node appears, composer clears.
  await expect(page.locator('article[data-message-author="user"]')).toHaveText('halo test 123');
  await expect(page.locator('#composer')).toHaveValue('');

  // Streaming reply is observed until it is complete and stable.
  await expect
    .poll(async () => {
      const rs = await reports(page);
      return rs.length ? rs[rs.length - 1].payload.text : '';
    }, { timeout: 10_000 })
    .toBe('Halo Arjuna, ini balasan baru dari fixture.');

  const rs = await reports(page);
  // Baseline guard: the old reply is never reported, and no report
  // carries empty text (the 2026-12-14 empty-reply bug).
  for (const r of rs) {
    expect(r.cmd).toBe('worker_report_result');
    expect(r.payload.text.trim()).not.toBe('');
    expect(r.payload.text).not.toContain('Balasan lama');
    expect(r.payload.message_count).toBeGreaterThan(1);
  }
});

test('claude preset: contenteditable composer + stop indicator', async ({ page }) => {
  const { inject, observer } = dumpScripts('claude', 'halo claude');
  await page.goto(`file://${path.join(here, 'fixture-contenteditable.html')}`);
  await stubIpc(page);
  await page.evaluate(observer);
  await page.evaluate(inject);

  await expect
    .poll(async () => {
      const rs = await reports(page);
      return rs.length ? rs[rs.length - 1].payload.text : '';
    }, { timeout: 10_000 })
    .toBe('Siap, prompt diterima dan dibalas.');

  const rs = await reports(page);
  for (const r of rs) {
    expect(r.payload.text.trim()).not.toBe('');
    expect(r.payload.text).not.toContain('Balasan lama');
  }
  // The stop button was present while streaming, so at least one
  // observation must have generating=true.
  expect(rs.some((r) => r.payload.generating)).toBe(true);
});

test('selector mismatch: observer reports nothing, never an empty reply', async ({ page }) => {
  const { inject, observer } = dumpScripts('muse', 'halo tanpa balasan');
  await page.goto(`file://${path.join(here, 'fixture-empty.html')}`);
  await stubIpc(page);
  await page.evaluate(observer);
  await page.evaluate(inject);

  // Several observer polls pass with no matching message node.
  await page.waitForTimeout(3200);
  expect(await reports(page)).toEqual([]);
});
