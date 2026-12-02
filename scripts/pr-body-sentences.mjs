#!/usr/bin/env node
import { readFileSync } from 'node:fs';

const body = readFileSync(process.argv[2], 'utf8').replace(/\r\n/g, '\n');
const lines = body.split('\n');
const issue = lines.findIndex(line => /^(Closes|Fixes|Resolves) #[0-9]+(?:[\s.,;:!?)]|$)/.test(line));
let prose = lines.slice(issue + 1).join('\n');
prose = prose.replace(/(?:^|\n)🤖 Generated with \[Claude Code\]\(https:\/\/claude\.com\/claude-code\)\s*(?:https:\/\/claude\.ai\/code\/session_[A-Za-z0-9]+\s*)?$/, '');
const sentences = [...new Intl.Segmenter('en', { granularity: 'sentence' }).segment(prose)]
  .filter(({ segment }) => /\S/.test(segment)).length;
if (sentences > 3) {
  console.error(`PR body has ${sentences} sentences after the issue line; at most three are allowed (excluding the generated attribution footer).`);
  process.exitCode = 1;
}
