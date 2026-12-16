#!/usr/bin/env node
import { readFileSync } from 'node:fs';

const printLead = process.argv[2] === '--lead';
const file = printLead ? process.argv[3] : process.argv[2];
const body = readFileSync(file, 'utf8').replace(/\r\n/g, '\n');
const lines = body.split('\n');
const isFoundryKit = lines.some(line => line.startsWith('FoundryKit-Run:'));

let prose;
if (isFoundryKit) {
  const start = lines.findIndex(line => /^## What changed & why[ \t]*$/.test(line));
  if (start === -1) {
    console.error("FoundryKit PR body is missing a '## What changed & why' section.");
    process.exit(1);
  }
  const rest = lines.slice(start + 1);
  const end = rest.findIndex(line => line.startsWith('## '));
  prose = (end === -1 ? rest : rest.slice(0, end)).join('\n');
  if (printLead) {
    process.stdout.write(prose + '\n');
    process.exit(0);
  }
} else {
  if (printLead) {
    process.stdout.write(body);
    process.exit(0);
  }
  const issue = lines.findIndex(line => /^(Closes|Fixes|Resolves|Part of) #[0-9]+(?:[\s.,;:!?)]|$)/.test(line));
  prose = lines.slice(issue + 1).join('\n');
  prose = prose.replace(/(?:^|\n)🤖 Generated with \[Claude Code\]\(https:\/\/claude\.com\/claude-code\)\s*(?:https:\/\/claude\.ai\/code\/session_[A-Za-z0-9]+\s*)?$/, '');
}

const sentences = [...new Intl.Segmenter('en', { granularity: 'sentence' }).segment(prose)]
  .filter(({ segment }) => /\S/.test(segment)).length;
if (sentences > 3) {
  const where = isFoundryKit ? "in '## What changed & why'" : 'after the issue line';
  console.error(`PR body has ${sentences} sentences ${where}; at most three are allowed (excluding the generated attribution footer).`);
  process.exitCode = 1;
}
