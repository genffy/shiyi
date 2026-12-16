import fs from 'node:fs';
import path from 'node:path';
import Database from 'better-sqlite3';
import { randomUUID } from 'node:crypto';
import type { ShiYiDb } from './db.js';
import { truncate, type CommonSession } from './types.js';
import type { ImportOutcome } from './import.js';

export function isSessionFile(name: string) {
  return !name.startsWith('.') && name.endsWith('.shiyi.json');
}

function object(value: unknown, field: string): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw Error(`${field}: expected object`);
  return value as Record<string, unknown>;
}

function optionalString(value: unknown, field: string): string | undefined {
  if (value === undefined || typeof value === 'string') return value;
  throw Error(`${field}: expected string`);
}

function timestamp(value: unknown, field: string) {
  if (value === undefined) return undefined;
  if (typeof value !== 'string' || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)$/.test(value) || !Number.isFinite(Date.parse(value))) {
    throw Error(`${field}: expected ISO timestamp with timezone`);
  }
  // Date.parse normalizes dates such as February 30; require an actual calendar date.
  const day = value.slice(0, 10);
  if (new Date(day + 'T00:00:00Z').toISOString().slice(0, 10) !== day || Number(value.slice(11, 13)) > 23) {
    throw Error(`${field}: invalid calendar date or time`);
  }
  return new Date(value).toISOString();
}

export function readSessionFile(file: string): CommonSession {
  const item = object(JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(fs.readFileSync(file))), 'session');
  if (typeof item.source !== 'string' || !item.source.trim() || item.source.includes(':')) throw Error('source: expected a nonempty name without ":"');
  if (typeof item.id !== 'string' || !item.id.trim()) throw Error('id: expected nonempty string');
  if (!Array.isArray(item.messages) || !item.messages.length) throw Error('messages: expected nonempty array');
  const messages = item.messages.map((raw, index) => {
    const field = `messages[${index}]`;
    const m = object(raw, field);
    if (m.role !== 'user' && m.role !== 'assistant') throw Error(`${field}.role: expected user or assistant`);
    if (typeof m.content !== 'string') throw Error(`${field}.content: expected string`);
    return { role: m.role as 'user' | 'assistant', content: m.content, createdAt: timestamp(m.createdAt, field + '.createdAt') };
  });
  return {
    nativeId: item.id, source: item.source, messages,
    title: optionalString(item.title, 'title')?.trim() || truncate(messages.find(m => m.content.trim())?.content || '（无内容）', 60),
    project: optionalString(item.project, 'project'),
    startedAt: timestamp(item.startedAt, 'startedAt') ?? messages[0]?.createdAt,
    endedAt: timestamp(item.endedAt, 'endedAt') ?? messages.at(-1)?.createdAt,
  };
}

function filesIn(dir: string): string[] {
  try {
    return fs.readdirSync(dir, { withFileTypes: true }).filter(f => f.isFile() && isSessionFile(f.name)).map(f => f.name);
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return [];
    throw e;
  }
}

// Both collectors take this SQLite lock across the session commit and filesystem archive.
// A crashed collector releases the lock and leaves its claimed file for the next scan.
export function processSessionFiles(db: ShiYiDb, dir: string): ImportOutcome[] {
  const pending = path.join(dir, '.processing');
  if (!filesIn(pending).length && !filesIn(dir).length) return [];
  fs.mkdirSync(pending, { recursive: true });
  const lock = new Database(path.join(pending, 'lock.sqlite'));
  try {
    return lock.transaction(() => {
      const outcomes: ImportOutcome[] = [];
      for (const name of new Set([...filesIn(pending), ...filesIn(dir)])) {
        const ready = path.join(dir, name);
        const claim = path.join(pending, name);
        try {
          for (;;) {
            if (!fs.existsSync(claim)) {
              if (!fs.existsSync(ready)) break;
              // Check before moving so an invalid delivery stays in place, with no watcher loop.
              readSessionFile(ready);
              fs.renameSync(ready, claim);
            }
            let session: CommonSession;
            try {
              session = readSessionFile(claim);
            } catch (e) {
              // A producer may have replaced the ready file just before the rename.
              try { fs.linkSync(claim, ready); } catch (linkError) {
                if ((linkError as NodeJS.ErrnoException).code !== 'EEXIST') throw linkError;
              }
              fs.unlinkSync(claim);
              throw e;
            }
            db.upsertSession(session);
            const archive = path.join(dir, 'imported');
            fs.mkdirSync(archive, { recursive: true });
            fs.renameSync(claim, path.join(archive, randomUUID() + '.shiyi.json'));
            outcomes.push({ file: ready, source: session.source, sessions: 1 });
          }
        } catch (e) {
          outcomes.push({ file: ready, sessions: 0, error: (e as Error).message });
        }
      }
      return outcomes;
    }).immediate();
  } finally { lock.close(); }
}
