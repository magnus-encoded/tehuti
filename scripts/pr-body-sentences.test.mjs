import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

const footer = '\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)\n\nhttps://claude.ai/code/session_example';
for (const [name, body, expected] of [
  ['accepts partial issue references', 'Part of #1.\nOne. Two. Three.', 0],
  ['accepts three sentences', 'Closes #1.\nOne. Two! Three?', 0],
  ['rejects four sentences', 'Closes #1.\nOne. Two! Three? Four.', 1],
  ['ignores the generated footer', 'Closes #1.\nOne. Two. Three.' + footer, 0],
  ['rejects four sentences with a footer', 'Closes #1.\nOne. Two. Three. Four.' + footer, 1],
  ['accepts a footer without a session', 'Closes #1.\nOne. Two. Three.' + footer.split('\n\nhttps:')[0], 0],
  ['counts an unfinished sentence', 'Closes #1.\nOne. Two. Three. Four', 1],
  ['counts paragraphs and CRLF', 'Closes #1.\r\nOne.\r\n\r\nTwo.\r\nThree.\r\nFour.', 1],
  ['keeps URLs and decimals within sentences', 'Closes #1.\nUse https://example.org/path for version 1.2. Check it. Ship it.', 0],
  ['counts prose following a footer', 'Closes #1.\nOne. Two. Three.' + footer + '\nFour.', 1],
  ['supports other closing keywords', 'Fixes #1.\nOne. Two. Three. Four.', 1],
  ['checks ADR prose without an issue line', 'One. Two. Three. Four.', 1],
  ['accepts an empty description', 'Closes #1.\n', 0],
  [
    'scopes FoundryKit bodies to What changed & why',
    '## What changed & why\n\nOne. Two. Three.\n\n## How FoundryKit checked it\n\nCloses #1\n\nFour. Five. Six. Seven.\n\nFoundryKit-Run: 20261212T130823Z-57d95a\n',
    0,
  ],
  [
    'rejects four sentences in FoundryKit lead',
    '## What changed & why\n\nOne. Two. Three. Four.\n\n## How FoundryKit checked it\n\nCloses #1\n\nFoundryKit-Run: 20261212T130823Z-57d95a\n',
    1,
  ],
  [
    'checks whole body when FoundryKit-Run trailer is absent',
    '## What changed & why\n\nOne. Two. Three.\n\n## How FoundryKit checked it\n\nCloses #1\n\nFour. Five. Six. Seven.\n',
    1,
  ],
]) {
  test(name, () => {
    const dir = mkdtempSync(join(tmpdir(), 'pr984-sentences-'));
    try {
      const file = join(dir, 'body.md');
      writeFileSync(file, body);
      const result = spawnSync(process.execPath, ['scripts/pr-body-sentences.mjs', file], { encoding: 'utf8' });
      assert.equal(result.status, expected, result.stderr);
      if (expected) assert.match(result.stderr, /at most three/);
    } finally {
      rmSync(dir, { recursive: true });
    }
  });
}
