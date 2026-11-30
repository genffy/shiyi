import fs from 'node:fs';
import { randomUUID } from 'node:crypto';
import { shiyiHome } from '../paths.js';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { toIso } from './json-utils.js';
import { truncate, type CommonMessage, type CommonSession, type LocalSourceAdapter, type LocalSourceFile } from '../types.js';

const transcriptNames = ['transcript_full.jsonl', 'transcript.jsonl'];
const logs = path.join('.system_generated', 'logs');

interface Step {
  step_index: number;
  type: string;
  content?: string;
  thinking?: string;
  created_at?: string;
  tool_calls?: { name?: string; args?: Record<string, unknown> }[];
}

function message(step: Step): CommonMessage | undefined {
  const text = typeof step.content === 'string' ? step.content.trim() : '';
  const createdAt = toIso(step.created_at);
  if (step.type === 'USER_INPUT') {
    const content = (/<USER_REQUEST>([\s\S]*?)<\/USER_REQUEST>/.exec(text)?.[1] ?? text.split('<ADDITIONAL_METADATA>')[0])?.trim();
    if (content) return { role: 'user', content, createdAt };
  }
  if (step.type !== 'PLANNER_RESPONSE') return;
  const thinking = typeof step.thinking === 'string' ? step.thinking.trim() : '';
  const toolCalls = Array.isArray(step.tool_calls) ? step.tool_calls.flatMap((call) => {
    if (typeof call?.name !== 'string') return [];
    const args = call.args;
    const target = args?.CommandLine ?? args?.AbsolutePath ?? args?.TargetFile ?? args?.SearchDirectory;
    return [{ name: call.name, brief: typeof target === 'string' ? truncate(target, 80) : '' }];
  }) : [];
  if (text || thinking || toolCalls.length) {
    return { role: 'assistant', content: text, createdAt, thinking: thinking || undefined, toolCalls: toolCalls.length ? toolCalls : undefined };
  }
  return;
}

export class AntigravityAdapter implements LocalSourceAdapter {
  readonly source = 'antigravity' as const;
  readonly syncOnChange = true;

  constructor(private readonly roots = ['antigravity', 'antigravity-ide', 'antigravity-cli'].map(
    (name) => path.join(os.homedir(), '.gemini', name, 'brain')
  ), private readonly backupRoot = path.join(shiyiHome(), 'backups', 'antigravity')) {}

  watchRoots(): string[] {
    return [...this.roots, ...this.archiveDirs()];
  }

  private archiveDirs(): string[] {
    return this.roots.map((root) => path.join(path.dirname(root), 'conversations'));
  }

  backupOriginals(): { copied: number; failed: number } {
    let copied = 0;
    let failed = 0;
    for (const dir of this.archiveDirs()) {
      if (!fs.existsSync(dir)) continue;
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        if (!entry.isFile() || !entry.name.endsWith('.pb')) continue;
        const file = path.join(dir, entry.name);
        try {
          const before = fs.statSync(file, { bigint: true });
          if (!before.size) continue;
          const destination = path.join(this.backupRoot, path.basename(path.dirname(dir)), path.basename(file, '.pb'));
          const snapshot = path.join(destination, `${before.mtimeNs}-${before.size}.pb`);
          if (fs.existsSync(snapshot)) continue;
          fs.mkdirSync(destination, { recursive: true, mode: 0o700 });
          const temp = path.join(destination, `.${randomUUID()}.tmp`);
          try {
            fs.copyFileSync(file, temp, fs.constants.COPYFILE_EXCL);
            fs.chmodSync(temp, 0o600);
            const after = fs.statSync(file, { bigint: true });
            if (before.ino !== after.ino || before.size !== after.size || before.mtimeNs !== after.mtimeNs) {
              throw new Error('source changed during backup');
            }
            fs.renameSync(temp, snapshot);
            copied++;
          } finally {
            fs.rmSync(temp, { force: true });
          }
        } catch (e) {
          failed++;
          console.warn(`[antigravity] could not back up ${file}: ${(e as Error).message}`);
        }
      }
    }
    return { copied, failed };
  }

  acceptsPath(file: string): boolean {
    if (file.endsWith('.pb') && this.archiveDirs().includes(path.dirname(file))) return true;
    const id = path.basename(path.resolve(file, '../../..'));
    return transcriptNames.includes(path.basename(file)) &&
      this.roots.some((root) => file === path.join(root, id, logs, path.basename(file)));
  }

  listFiles(): LocalSourceFile[] {
    const files = new Map<string, LocalSourceFile>();
    for (const root of this.roots) {
      if (!fs.existsSync(root)) continue;
      for (const dir of fs.readdirSync(root, { withFileTypes: true })) {
        if (!dir.isDirectory()) continue;
        for (const name of transcriptNames) {
          const file = path.join(root, dir.name, logs, name);
          const stat = fs.statSync(file, { throwIfNoEntry: false });
          if (!stat?.isFile() || !stat.size) continue;
          const previous = files.get(dir.name);
          if (!previous || previous.mtimeMs < stat.mtimeMs) {
            files.set(dir.name, { path: file, mtimeMs: stat.mtimeMs, size: stat.size });
          }
        }
      }
    }
    return [...files.values()];
  }

  async parseFile(file: string): Promise<CommonSession | null> {
    const steps = new Map<number, CommonMessage>();
    const stream = fs.createReadStream(file, { encoding: 'utf8' });
    try {
      for await (const line of createInterface({ input: stream, crlfDelay: Infinity })) {
        if (!line.trim()) continue;
        const step: Step = JSON.parse(line);
        if (!Number.isInteger(step?.step_index)) continue;
        const entry = message(step);
        if (entry) steps.set(step.step_index, entry);
        else steps.delete(step.step_index);
      }
    } finally {
      stream.destroy();
    }
    const messages = [...steps].sort(([a], [b]) => a - b).map(([, entry]) => entry);
    if (!messages.length) return null;
    const nativeId = path.basename(path.resolve(file, '../../..'));
    return {
      nativeId, source: this.source, messages,
      title: truncate(messages.find((m) => m.role === 'user')?.content ?? '（无标题）', 60),
      startedAt: messages[0]?.createdAt, endedAt: messages.at(-1)?.createdAt,
    };
  }
}
