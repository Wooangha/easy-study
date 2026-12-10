// The golden vectors of the native app's port (scripts/native-golden.ts) are what the TypeScript answers now: after a
// change to the library logic, run `node scripts/native-golden.ts --write` and make the Rust give the new answers.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { GOLDEN_FILE, goldenText } from '../scripts/native-golden.ts';

test('the native golden vectors are up to date', () => {
  assert.ok(readFileSync(GOLDEN_FILE, 'utf8') === goldenText(), 'run: node scripts/native-golden.ts --write');
});
