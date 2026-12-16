import { describe, expect, it } from 'vitest';
import { parseMessage } from '../src/web/src/message-format.js';

describe('imported message presentation', () => {
  it('separates a prompt from its payload and decodes nested Markdown', () => {
    const data = { instruction: '检查构建配置', input: { report: '# 结果\n\n|列|\n|---|' } };
    expect(parseMessage('背景\n' + JSON.stringify(data))).toEqual({ kind: 'json', prefix: '背景', data });
  });

  it('keeps fenced log context outside the final tool output', () => {
    const body = '背景\n>>> LOG START\n[1] Order: 0\nuser: 请求\n[2] tool exec result: Output:\n[1,2]\n>>> LOG END\n其他上下文';
    expect(parseMessage(body)).toEqual({
      kind: 'transcript', prefix: '背景', suffix: '其他上下文',
      entries: [{ number: '1', role: 'user', body: '请求' }, { number: '2', role: 'tool exec result', body: 'Output:\n[1,2]' }],
    });
  });

  it('parses bare numbered entries without consuming inline role lines', () => {
    const body = '[1] user: 第一行\nassistant: 引用内容\n[2] assistant: 回复';
    expect(parseMessage(body)).toEqual({
      kind: 'transcript', prefix: '', suffix: '',
      entries: [
        { number: '1', role: 'user', body: '第一行\nassistant: 引用内容' },
        { number: '2', role: 'assistant', body: '回复' },
      ],
    });
  });

  it('preserves ordinary Markdown, including numbered references and fenced examples', () => {
    for (const text of ['[1] 资料\n[2] 链接', '示例\n```json\n{"x":1}\n```', '请求\n{"unfinished":}']) {
      expect(parseMessage(text)).toEqual({ kind: 'text' });
    }
  });
});
