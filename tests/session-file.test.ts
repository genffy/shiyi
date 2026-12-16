import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, expect, it, vi } from 'vitest';
import { buildApp } from '../src/api/server.js';
import { ShiYiDb } from '../src/core/db.js';
import { importFile } from '../src/core/import.js';
import { processSessionFiles } from '../src/core/session-file.js';
import { startInboxWatcher } from '../src/core/watcher.js';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'shiyi-snapshots-'));
const db = new ShiYiDb(':memory:');
const input = path.join(root, 'delivery.shiyi.json');
const sample = { source: 'custom', id: 'a/%25', messages: [{ role: 'user', content: 'searchable snapshot' }] };
const publish = (payload: unknown) => {
  fs.writeFileSync(path.join(root, '.writing'), JSON.stringify(payload));
  fs.renameSync(path.join(root, '.writing'), input);
};
afterAll(() => { db.close(); fs.rmSync(root, { recursive: true, force: true }); });
afterEach(() => {
  for (const name of fs.readdirSync(root)) fs.rmSync(path.join(root, name), { recursive: true, force: true });
});

it('imports and archives pending snapshots before a newer same-name delivery', async () => {
  const pending = path.join(root, '.processing');
  fs.mkdirSync(pending);
  fs.writeFileSync(path.join(pending, path.basename(input)), JSON.stringify(sample));
  publish({ ...sample, title: 'updated', messages: [...sample.messages, { role: 'assistant', content: 'replacement text' }] });
  expect(processSessionFiles(db, root).map(result => result.sessions)).toEqual([1, 1]);
  expect(fs.readdirSync(path.join(root, 'imported'))).toHaveLength(2);
  const app = await buildApp({ db, adapters: [] });
  try {
    expect((await app.inject('/api/stats')).json().sources).toContainEqual({ source: 'custom', label: 'custom', count: 1 });
    expect((await app.inject('/api/sessions?source=custom&q=replacement')).json().total).toBe(1);
    expect((await app.inject('/api/sessions?source=codex&q=replacement')).json().total).toBe(0);
    expect((await app.inject('/api/sessions/' + encodeURIComponent('custom:a/%25'))).json().messages).toHaveLength(2);
  } finally { await app.close(); }
});

it('retains invalid files and imports a correction through the same direct import parser', async () => {
  publish({ ...sample, messages: [{ role: 'service', content: 'bad' }] });
  const rows = db.getMessages('custom:a/%25');
  expect(processSessionFiles(db, root)[0]?.error).toContain('messages[0].role');
  expect(db.getMessages('custom:a/%25')).toEqual(rows);
  expect(fs.existsSync(input)).toBe(true);
  publish(sample);
  expect(await importFile(db, input)).toMatchObject({ source: 'custom', sessions: 1 });
  expect(fs.existsSync(input)).toBe(true);
  expect(processSessionFiles(db, root)[0]?.sessions).toBe(1);
  expect(db.getMessages('custom:a/%25')).toHaveLength(1);
});

it('watches offline deliveries and successive atomic replacements', async () => {
  publish({ ...sample, id: 'watched' });
  const watcher = startInboxWatcher(db, root);
  try {
    await watcher.ready;
    expect(db.getSession('custom:watched')).toBeTruthy();
    for (const title of ['second', 'third']) {
      publish({ ...sample, id: 'watched', title });
      await vi.waitFor(() => expect(db.getSession('custom:watched')?.title).toBe(title), { timeout: 7000, interval: 80 });
    }
    expect(fs.readdirSync(path.join(root, 'imported'))).toHaveLength(3);
  } finally { await watcher.stop(); }
}, 20000);
