import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFile, spawn } from 'node:child_process';
import { promisify } from 'node:util';
import { randomUUID } from 'node:crypto';
import type { SourceSyncStats } from '../core/sync.js';
import { dbPath, shiyiHome } from '../core/paths.js';

const exec = promisify(execFile);
const label = 'io.github.genffy.shiyi';
const plist = () => path.join(os.homedir(), 'Library', 'LaunchAgents', label + '.plist');
const installed = () => path.resolve(shiyiHome(), 'bin', 'shiyid');
const release = fileURLToPath(new URL('../../target/release/shiyid', import.meta.url));

export function binary(): string | undefined {
  return [process.env.SHIYID_BIN, installed(), release].find((p): p is string => !!p && fs.existsSync(p));
}

export async function collector(command: 'status' | 'sync' | 'activity', full = false) {
  const bin = binary();
  if (!bin) throw new Error('Build the collector with cargo build --release --locked');
  const { stdout } = await exec(bin, [command, ...(full ? ['--full'] : [])]);
  return JSON.parse(stdout);
}

export async function nativeSync(full = false): Promise<SourceSyncStats[]> {
  const stats = await collector('sync', full);
  return Object.entries(stats.sources as Record<string, { imported: number; skipped: number; failed: number; duration_ms: number }>).map(([source, s]) => ({
    source, files: s.imported + s.skipped + s.failed, parsed: s.imported, skipped: s.skipped, failed: s.failed,
    backedUp: source === 'antigravity' ? stats.backed_up : undefined, durationMs: s.duration_ms,
  }));
}

export async function foregroundCollector() {
  const bin = binary();
  if (!bin || (await collector('status')).running || fs.existsSync(plist())) return;
  const child = spawn(bin, ['watch', '--parent-stdin'], { stdio: ['pipe', 'inherit', 'inherit'] });
  child.on('error', (err) => console.error('[shiyid]', err.message));
  child.on('exit', (code) => {
    if (code) console.error('[shiyid] collector exited with code', code);
  });
  // Enabling the LaunchAgent while the Web server is open transfers the writer lock.
  const timer = setInterval(() => {
    if (fs.existsSync(plist())) child.stdin.end();
  }, 1000);
  timer.unref();
  child.once('exit', () => clearInterval(timer));
}

function xml(s: string) {
  return s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
}

export async function manage(action: string) {
  if (action === 'status') {
    return { enabled: fs.existsSync(plist()), database: path.resolve(dbPath()), ...(binary() ? await collector('status') : { running: false }) };
  }
  if (process.platform !== 'darwin') throw new Error('Login startup requires macOS');
  const domain = 'gui/' + process.getuid!();
  const job = domain + '/' + label;
  const ctl = (...args: string[]) => exec('/bin/launchctl', args);
  const loaded = await ctl('print', job).then(() => true, () => false);
  if (action === 'disable') {
    if (loaded) await ctl('bootout', job);
    fs.rmSync(plist(), { force: true });
    return { enabled: false };
  }
  if (action !== 'enable') throw new Error('Use enable, status or disable');
  const source = process.env.SHIYID_BIN ?? (fs.existsSync(release) ? release : binary());
  if (!source) throw new Error('Build the collector with cargo build --release --locked');
  const target = installed();
  fs.mkdirSync(path.dirname(target), { recursive: true, mode: 0o700 });
  if (path.resolve(source) !== target) {
    const tmp = target + '.' + randomUUID();
    try {
      fs.copyFileSync(source, tmp);
      fs.chmodSync(tmp, 0o700);
      fs.renameSync(tmp, target);
    } finally {
      fs.rmSync(tmp, { force: true });
    }
  }
  fs.mkdirSync(path.dirname(plist()), { recursive: true });
  const document = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>${label}</string>
<key>ProgramArguments</key><array><string>${xml(target)}</string><string>watch</string></array>
<key>EnvironmentVariables</key><dict><key>SHIYI_HOME</key><string>${xml(path.resolve(shiyiHome()))}</string><key>SHIYI_DB</key><string>${xml(path.resolve(dbPath()))}</string>${process.env.SHIYI_INBOX ? `<key>SHIYI_INBOX</key><string>${xml(path.resolve(process.env.SHIYI_INBOX))}</string>` : ''}</dict>
<key>RunAtLoad</key><true/><key>KeepAlive</key><true/><key>ThrottleInterval</key><integer>5</integer>
</dict></plist>\n`;
  const temp = plist() + '.' + randomUUID();
  try {
    fs.writeFileSync(temp, document, { mode: 0o600 });
    await exec('/usr/bin/plutil', ['-lint', temp]);
    fs.renameSync(temp, plist());
  } finally {
    fs.rmSync(temp, { force: true });
  }
  if (loaded) await ctl('bootout', job);
  await ctl('enable', job);
  await ctl('bootstrap', domain, plist());
  return { enabled: true, database: path.resolve(dbPath()) };
}
