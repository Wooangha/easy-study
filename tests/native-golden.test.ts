// The golden vectors of the native app's port (scripts/native-golden.ts) are what the TypeScript answers now: after a
// change to the library logic, run `node scripts/native-golden.ts --write` and make the Rust give the new answers.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  CHAT_FILE,
  GOLDEN_FILE,
  INK_FILE,
  MARKDOWN_FILE,
  RECORDING_FILE,
  chatText,
  goldenText,
  inkText,
  markdownText,
  recordingText,
} from '../scripts/native-golden.ts';

test('the native golden vectors are up to date', async () => {
  assert.ok(readFileSync(GOLDEN_FILE, 'utf8') === goldenText(), 'run: node scripts/native-golden.ts --write');
  assert.ok(readFileSync(MARKDOWN_FILE, 'utf8') === markdownText(), 'run: node scripts/native-golden.ts --write');
  assert.ok(readFileSync(INK_FILE, 'utf8') === inkText(), 'run: node scripts/native-golden.ts --write');
  assert.ok(readFileSync(CHAT_FILE, 'utf8') === (await chatText()), 'run: node scripts/native-golden.ts --write');
  assert.ok(readFileSync(RECORDING_FILE, 'utf8') === (await recordingText()), 'run: node scripts/native-golden.ts --write');
});
