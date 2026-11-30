import { setTimeout as delay } from 'node:timers/promises';
import { stripVTControlCharacters } from 'node:util';
import { collector } from './service.js';
import { SOURCE_LABELS, type SourceId } from '../core/types.js';

interface Entry {
  source: SourceId;
  phase: string;
  id: string | null;
  title: string | null;
  time: string;
}

interface Snapshot {
  running: boolean;
  syncing?: boolean;
  activity?: { current: Entry | null; recent: Entry[] };
  last_sync?: { finished_at?: string; imported?: number; skipped?: number; failed?: number; error?: string } | null;
}

const phases: Record<string, string> = {
  reading: '解析中', writing: '写入中', saved: '已入库', copying: '备份中',
  backed_up: '已备份', failed: '失败', scanning: '扫描中',
};

function plain(s: string) {
  return stripVTControlCharacters(s).replace(/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/gu, ' ');
}

function clock(time: string) {
  return new Date(time).toLocaleTimeString('zh-CN', { hour12: false });
}

function row(e: Entry) {
  return [clock(e.time), SOURCE_LABELS[e.source] ?? e.source, phases[e.phase] ?? e.phase,
    e.id ?? (e.phase === 'reading' ? '读取会话 ID 中' : ''), e.title].filter((part): part is string => !!part).map(plain).join('  ');
}

function render(s: Snapshot, rows: number) {
  if (!s.running) return '服务未运行';
  if (!s.activity) return '后台服务需要更新，请运行 shiyi service enable';
  const lines = [s.syncing ? '同步中' : '监听中 · 等待会话变化'];
  if (s.activity.current) lines.push(row(s.activity.current));
  const last = s.last_sync;
  if (last?.error) lines.push('上次同步失败  ' + plain(last.error));
  else if (last?.finished_at) lines.push(`上次完成  ${clock(last.finished_at)}  入库 ${last.imported}  跳过 ${last.skipped}  失败 ${last.failed}`);
  lines.push('', '最近活动  ·  时间 / Agent / 阶段 / 会话 ID / 标题');
  for (const entry of s.activity.recent.slice(0, Math.max(1, rows - lines.length - 3))) lines.push(row(entry));
  if (!s.activity.recent.length) lines.push('等待本次服务启动后的第一条记录');
  return lines.join('\n');
}

export async function monitor(once: boolean) {
  const { stdin, stdout } = process;
  const interactive = !once && !!stdout.isTTY && !!stdin.isTTY;
  const frame = async () => render(await collector('activity'), interactive ? stdout.rows : 100);
  if (!interactive) {
    console.log(await frame());
    return;
  }

  const controller = new AbortController();
  const quit = () => controller.abort();
  const key = (data: Buffer) => { if (/[qQ\x03]/.test(data.toString())) quit(); };
  const raw = stdin.isRaw;
  stdin.setRawMode(true);
  stdin.on('data', key);
  process.on('SIGINT', quit);
  process.on('SIGTERM', quit);
  stdout.write('\x1b[?1049h\x1b[?25l');
  try {
    while (!controller.signal.aborted) {
      let body: string;
      try { body = await frame(); }
      catch (e) { body = '连接失败 · 正在重试\n' + plain((e as Error).message.split('\n')[0] ?? ''); }
      stdout.write(`\x1b[H\x1b[J拾遗 monitor   ${clock(new Date().toISOString())}   q 退出\n\n${body}`);
      await delay(1000, undefined, { signal: controller.signal }).catch((err: Error) => {
        if (err.name !== 'AbortError') throw err;
      });
    }
  } finally {
    stdout.write('\x1b[?25h\x1b[?1049l');
    stdin.off('data', key);
    stdin.setRawMode(raw);
    stdin.pause();
    process.off('SIGINT', quit);
    process.off('SIGTERM', quit);
  }
}
