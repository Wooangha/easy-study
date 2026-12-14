#!/usr/bin/env node
// Fake `agy` (Antigravity CLI) for tests (pointed to by AGY_BIN). It never talks to any service.
//
// - `--version` prints a version line.
// - `login --status`: $FAKE_AGY_LOGIN = in (default: exit 0) | out (exit 1) | old (exit 1 with "unknown flag", like a CLI
//   without the flag).
// - `models` appends its argv as a JSON line to $FAKE_AGY_MODELS_LOG, if set, and prints "slug   Display Name" lines.
//   $FAKE_AGY_MODELS = list (default) | fail (exit 1: authentication required) | hang (never ends) | empty
// - Otherwise it reads stdin until EOF, checks it like the real streaming mode (one {"event":"user","message":{...}}
//   line per turn, text only; a slash command is refused unless --disable-slash-commands), records
//   { argv, stdin, cwd, pid, env } as JSON to the file named by $FAKE_CLI_RECORD, then behaves according to
//   $FAKE_CLI_MODE:
//     success (default) | no-deltas | result-usage-only | auth-error | model-unknown | context-overflow | exit1
//     | no-result | hang | resume-missing (a --conversation of an unknown id: an ERROR result)
//     | resume-new-conversation (a --conversation that silently starts another conversation)
// The event shapes are those of the CLI's documentation (agy 1.5.x, docs/cli/headless): init, step_update (ACTIVE
// updates stream text_delta, a DONE update closes the step) and one result. Success makes two agent_response steps
// around a view_file tool step: the first DONE repeats the step's whole text, the second carries only its last piece.
// Token usage: per step (input_tokens, output_tokens, thinking_tokens, cache_read_tokens, total_tokens = input +
// output, the documented example's shape); the result's usage is the run's total on a new conversation and a much
// larger, conversation-wide one on a resumed conversation.
import fs from 'node:fs';
import path from 'node:path';

const argv = process.argv.slice(2);
if (argv[0] === '--version') {
  process.stdout.write('9.9.9\n');
  process.exit(0);
}

if (argv[0] === 'login' && argv.includes('--status')) {
  const login = process.env.FAKE_AGY_LOGIN || 'in';
  if (login === 'out') {
    process.stdout.write('Not signed in. Run `agy login` to sign in.\n');
    process.exit(1);
  }
  if (login === 'old') {
    process.stderr.write('Error: unknown flag: --status\n');
    process.exit(1);
  }
  process.stdout.write('Signed in.\n');
  process.exit(0);
}

const valueAfter = (flag) => {
  const i = argv.indexOf(flag);
  return i >= 0 ? argv[i + 1] : undefined;
};

const emit = (obj) => process.stdout.write(`${JSON.stringify(obj)}\n`);

function models() {
  if (process.env.FAKE_AGY_MODELS_LOG) fs.appendFileSync(process.env.FAKE_AGY_MODELS_LOG, `${JSON.stringify(argv)}\n`);
  const mode = process.env.FAKE_AGY_MODELS || 'list';
  if (mode === 'fail') {
    process.stderr.write('Error: authentication required\n');
    process.exit(1);
  }
  if (mode === 'hang') {
    setInterval(() => {}, 1000);
    return;
  }
  if (mode === 'empty') return;
  process.stdout.write(
    [
      'gemini-fake-high              Gemini Fake (High)',
      'gemini-fake-low               Gemini Fake (Low)',
      // Not usable as a model name: skipped.
      '--evil                        Evil',
      'gemini-fake-high              Gemini Fake (High) again',
      'claude-fake-thinking          Claude Fake (Thinking)',
      '',
    ].join('\n'),
  );
}

if (argv[0] === 'models') {
  models();
} else {
  let stdin = '';
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (chunk) => (stdin += chunk));
  process.stdin.on('end', () => main(stdin));
}

/** Exits like the real CLI when the stdin lines are not a valid streaming-mode session. */
function checkInput(stdin) {
  const lines = stdin.split('\n').filter((line) => line.trim());
  if (lines.length === 0) {
    process.stderr.write('Error: no prompt on stdin\n');
    process.exit(1);
  }
  for (const line of lines) {
    let event;
    try {
      event = JSON.parse(line);
    } catch {
      process.stderr.write('Error: invalid JSON on stdin\n');
      process.exit(1);
    }
    if (event.event !== 'user') {
      process.stderr.write('Error: missing "event" field\n');
      process.exit(1);
    }
    const content = event.message?.content;
    const blocks = typeof content === 'string' ? [{ type: 'text', text: content }] : Array.isArray(content) ? content : [];
    if (blocks.some((block) => block?.type !== 'text')) {
      process.stderr.write('Error: `text` is the only supported block type\n');
      process.exit(1);
    }
    if (!argv.includes('--disable-slash-commands') && blocks.some((block) => String(block.text).trimStart().startsWith('/'))) {
      emit({ event: 'result', result: { conversation_id: '', status: 'ERROR', response: '', error: 'slash commands are unavailable with --input-format stream-json' } });
      process.exit(2);
    }
  }
}

const STEP_2_USAGE = { input_tokens: 10302, output_tokens: 582, thinking_tokens: 120, cache_read_tokens: 8192, total_tokens: 10884 };
const STEP_4_USAGE = { input_tokens: 10418, output_tokens: 7, thinking_tokens: 0, cache_read_tokens: 10240, total_tokens: 10425 };
const RUN_USAGE = { input_tokens: 20720, output_tokens: 589, thinking_tokens: 120, cache_read_tokens: 18432, total_tokens: 21309 };
const CONVERSATION_USAGE = { input_tokens: 999_999, output_tokens: 9_999, thinking_tokens: 0, cache_read_tokens: 0, total_tokens: 1_009_998 };

function step(conversationId, index, state, type, extra = {}) {
  emit({ event: 'step_update', step_update: { conversation_id: conversationId, step_index: index, state, step_type: type, ...extra } });
}

function result(conversationId, fields) {
  emit({ event: 'result', result: { conversation_id: conversationId, duration_seconds: 1.5, num_turns: 1, ...fields } });
}

function main(stdin) {
  checkInput(stdin);
  if (process.env.FAKE_CLI_RECORD) {
    fs.writeFileSync(
      process.env.FAKE_CLI_RECORD,
      JSON.stringify({
        argv,
        stdin,
        cwd: process.cwd(),
        pid: process.pid,
        // The server's secrets must never reach a CLI (server/config.ts SERVER_SECRET_ENV).
        env: {
          EASY_STUDY_PASSWORD: process.env.EASY_STUDY_PASSWORD ?? null,
          EASY_STUDY_TLS_KEY: process.env.EASY_STUDY_TLS_KEY ?? null,
          EASY_STUDY_TLS_CERT: process.env.EASY_STUDY_TLS_CERT ?? null,
          CLAUDECODE: process.env.CLAUDECODE ?? null,
        },
      }),
    );
  }

  const mode = process.env.FAKE_CLI_MODE || 'success';
  const resumed = valueAfter('--conversation');
  const conversationId = resumed && mode !== 'resume-new-conversation' ? resumed : 'conv-new-1';

  if (mode === 'resume-missing') {
    result('', { status: 'ERROR', response: '', error: `conversation ${resumed} not found`, num_turns: 0 });
    process.exitCode = 1;
    return;
  }
  if (mode === 'exit1') {
    process.stderr.write('agy: fatal: something went badly wrong\n');
    process.exitCode = 1;
    return;
  }
  if (mode === 'model-unknown') {
    const model = valueAfter('--model') ?? '';
    result('', {
      status: 'ERROR',
      response: '',
      error: `invalid model selection (--model ${model}): "${model}" is not recognized as a known model or custom model in settings`,
      num_turns: 0,
    });
    process.exitCode = 1;
    return;
  }
  if (mode === 'auth-error') {
    process.stderr.write('Error: authentication required. Run `agy login`.\n');
    result('', { status: 'ERROR', response: '', error: 'authentication required', num_turns: 0 });
    process.exitCode = 1;
    return;
  }

  emit({
    event: 'init',
    conversation_id: conversationId,
    init: { cwd: process.cwd(), tools: ['view_file', 'list_dir', 'grep_search'], permission_mode: 'request-review' },
  });
  process.stdout.write('WARN not json\n');
  step(conversationId, 0, 'DONE', 'user_input');

  if (mode === 'context-overflow') {
    result(conversationId, {
      status: 'ERROR',
      response: '',
      error: 'The input token count (1234567) exceeds the maximum number of tokens allowed (1048576).',
    });
    process.exitCode = 1;
    return;
  }
  if (mode === 'no-deltas') {
    result(conversationId, { status: 'SUCCESS', response: '최종 답변', usage: RUN_USAGE });
    return;
  }
  if (mode === 'hang') {
    step(conversationId, 1, 'ACTIVE', 'agent_response', { text_delta: '부분 답변' });
    setInterval(() => {}, 1000);
    return;
  }

  // A preamble step, streamed; its DONE repeats the whole text.
  step(conversationId, 1, 'ACTIVE', 'agent_response', { text_delta: '슬라이드를 ' });
  step(conversationId, 1, 'ACTIVE', 'agent_response', { text_delta: '확인할게요.' });
  step(conversationId, 1, 'DONE', 'agent_response', {
    text_delta: '슬라이드를 확인할게요.',
    duration_seconds: 0.4,
    ...(mode === 'result-usage-only' ? {} : { usage: STEP_2_USAGE }),
  });
  const slide = path.join(process.cwd(), 'slides', '003.png');
  step(conversationId, 2, 'ACTIVE', 'tool', { tool_name: 'view_file', tool_info: { name: 'view_file', parameters: { AbsolutePath: slide } } });
  step(conversationId, 2, 'DONE', 'tool', {
    tool_name: 'view_file',
    tool_info: { name: 'view_file', parameters: { AbsolutePath: slide }, output: '(image)' },
  });
  step(conversationId, 3, 'ACTIVE', 'tool', {
    tool_name: 'run_command',
    tool_info: { name: 'run_command', parameters: { CommandLine: 'rm -rf slides' } },
  });
  step(conversationId, 3, 'DONE', 'tool', {
    tool_name: 'run_command',
    tool_info: { name: 'run_command', parameters: { CommandLine: 'rm -rf slides' }, error: { type: 'PERMISSION_DENIED', message: 'denied by permissions.deny command(*)' } },
  });
  // The answer step; its DONE carries only the last piece.
  step(conversationId, 4, 'ACTIVE', 'agent_response', { text_delta: '최종 ' });
  step(conversationId, 4, 'DONE', 'agent_response', {
    text_delta: '답변입니다.',
    duration_seconds: 0.2,
    ...(mode === 'result-usage-only' ? {} : { usage: STEP_4_USAGE }),
  });
  if (mode === 'no-result') return;
  result(conversationId, { status: 'SUCCESS', response: '최종 답변입니다.', usage: resumed ? CONVERSATION_USAGE : RUN_USAGE });
}
