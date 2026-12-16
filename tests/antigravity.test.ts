import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { expect, it } from 'vitest';
import { AntigravityAdapter } from '../src/core/sources/antigravity.js';
import { ShiYiDb } from '../src/core/db.js';
import { syncLocalSources } from '../src/core/sync.js';
import { startWatcher } from '../src/core/watcher.js';

it('imports one transcript per session and watches subsequent revisions', async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'shiyi-antigravity-'));
  const root = path.join(tmp, 'brain');
  const logs = path.join(root, 'session', '.system_generated', 'logs');
  fs.mkdirSync(logs, { recursive: true });
  const compact = path.join(logs, 'transcript.jsonl');
  const full = path.join(logs, 'transcript_full.jsonl');
  const row = (index: number, type: string, content: string, extra = {}) =>
    JSON.stringify({ step_index: index, type, content, ...extra }) + '\n';
  fs.writeFileSync(compact, row(0, 'USER_INPUT', 'summary'));
  fs.writeFileSync(full,
    row(0, 'USER_INPUT', '<USER_REQUEST>Fix tests</USER_REQUEST><ADDITIONAL_METADATA>IDE state</ADDITIONAL_METADATA>') +
    row(1, 'VIEW_FILE', 'tool output') + row(2, 'PLANNER_RESPONSE', 'draft') +
    row(2, 'PLANNER_RESPONSE', 'Done', { thinking: 'Investigating', tool_calls: [{ name: 'view_file', args: { AbsolutePath: '/test' } }] })
  );
  const adapter = new AntigravityAdapter([root], path.join(tmp, 'backups'));
  const db = new ShiYiDb(':memory:');
  const watcher = startWatcher(db, [adapter]);
  try {
    await watcher.ready;
    expect(adapter.listFiles().map((f) => f.path)).toEqual([full]);
    expect(adapter.acceptsPath(path.join(logs, 'chunks', 'transcript_full', '00000001.jsonl'))).toBe(false);
    const parsed = await adapter.parseFile(full);
    expect(parsed?.messages).toMatchObject([
      { role: 'user', content: 'Fix tests' },
      { role: 'assistant', content: 'Done', thinking: 'Investigating', toolCalls: [{ name: 'view_file', brief: '/test' }] },
    ]);
    expect(await syncLocalSources(db, [adapter])).toMatchObject([{ parsed: 1 }]);
    expect(await syncLocalSources(db, [adapter])).toMatchObject([{ skipped: 1 }]);
    fs.appendFileSync(full, row(3, 'USER_INPUT', 'Run it again'));
    await expect.poll(() => db.getSession('antigravity:session')?.message_count, { timeout: 7000 }).toBe(3);
    expect(db.sourceCounts()).toEqual([{ source: 'antigravity', count: 1 }]);
  } finally {
    await watcher.stop();
    db.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}, 10000);

it('keeps each observed legacy archive revision after deletion and full sync', async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'shiyi-legacy-'));
  const installation = path.join(tmp, 'antigravity-ide');
  const conversations = path.join(installation, 'conversations');
  const source = path.join(conversations, 'abc.pb');
  const backups = path.join(tmp, 'backups');
  const adapter = new AntigravityAdapter([path.join(installation, 'brain')], backups);
  const db = new ShiYiDb(':memory:');
  try {
    fs.mkdirSync(conversations, { recursive: true });
    expect(adapter.watchRoots()).toContain(conversations);
    expect(adapter.acceptsPath(source)).toBe(true);
    fs.writeFileSync(source, 'first');
    expect(await syncLocalSources(db, [adapter])).toMatchObject([{ backedUp: 1, failed: 0 }]);
    expect(await syncLocalSources(db, [adapter])).toMatchObject([{ backedUp: 0 }]);
    fs.writeFileSync(source, 'second');
    expect(await syncLocalSources(db, [adapter])).toMatchObject([{ backedUp: 1 }]);
    fs.unlinkSync(source);
    await syncLocalSources(db, [adapter], { full: true });
    const dir = path.join(backups, 'antigravity-ide', 'abc');
    expect(fs.readdirSync(dir).map((f) => fs.readFileSync(path.join(dir, f), 'utf8')).sort()).toEqual(['first', 'second']);
  } finally {
    db.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
