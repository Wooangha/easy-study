// What the next desktop app takes over from a page (DESIGN §24, window.__easyStudyExport): this app's localStorage
// items with their caps (lib/storage.ts exportedItems), and the count of recordings whose audio only this device has
// (lib/recording/store.ts countUnsent, UnsentCount). Run: node --test web/tests/*.test.ts
import assert from 'node:assert/strict';
import { afterEach, describe, test } from 'node:test';
import { exposePageHook, type PageExport } from '../src/lib/desktop.ts';
import { MemoryRecordingDb, UnsentCount, countUnsent, type LocalRecording } from '../src/lib/recording/store.ts';
import { EXPORT_MAX_BYTES, EXPORT_MAX_ITEMS, EXPORT_MAX_NAME_BYTES, exportedItems } from '../src/lib/storage.ts';

/** A Storage with the given items, in this order. */
function fakeStorage(initial: Record<string, string>) {
  const items = new Map(Object.entries(initial));
  return {
    get length() {
      return items.size;
    },
    key: (i: number) => [...items.keys()][i] ?? null,
    getItem: (key: string) => items.get(key) ?? null,
  };
}

afterEach(() => {
  Reflect.deleteProperty(globalThis, 'window');
});

describe('exportedItems: the items of this app, as stored', () => {
  test('every easy-study: item, without the prefix, the raw strings; nothing else', () => {
    const storage = fakeStorage({
      'easy-study:theme': '"dark"',
      'easy-study:recentDocs': '["d1","d2"]',
      'easy-study:slide:d1': '12',
      'other-app:theme': '"light"',
      'easy-study': 'no colon',
      'Easy-Study:zoom': '2',
      'easy-study:broken': '{not json',
    });
    assert.deepEqual(exportedItems(storage), {
      broken: '{not json',
      recentDocs: '["d1","d2"]',
      'slide:d1': '12',
      theme: '"dark"',
    });
    assert.deepEqual(exportedItems(fakeStorage({})), {});
  });

  test('window.localStorage by default; no window, or a storage that throws, never throws', () => {
    assert.deepEqual(exportedItems(), {});
    Object.assign(globalThis, { window: { localStorage: fakeStorage({ 'easy-study:lang': '"en"' }) } });
    assert.deepEqual(exportedItems(), { lang: '"en"' });
    Object.defineProperty(globalThis, 'window', {
      configurable: true,
      value: {
        get localStorage() {
          throw new Error('SecurityError');
        },
      },
    });
    assert.deepEqual(exportedItems(), {});
    // An item gone between key() and getItem(): skipped. A storage that fails half way: what was read before.
    const vanishing = { length: 3, key: (i: number) => `easy-study:k${i}`, getItem: (k: string) => (k === 'easy-study:k1' ? null : 'v') };
    assert.deepEqual(exportedItems(vanishing), { k0: 'v', k2: 'v' });
    const failing = {
      length: 3,
      key: (i: number) => `easy-study:k${i}`,
      getItem: (k: string) => {
        if (k === 'easy-study:k2') throw new Error('gone');
        return 'v';
      },
    };
    assert.deepEqual(exportedItems(failing), { k0: 'v', k1: 'v' });
  });

  test('names the shell would refuse, and lone surrogates, are left out; __proto__ stays an item', () => {
    const items = exportedItems(
      fakeStorage({
        'easy-study:': 'empty name',
        'easy-study:tab\there': 'x',
        'easy-study:line\nbreak': 'x',
        'easy-study:c1\u0085': 'x',
        'easy-study:lone\ud800': 'x',
        'easy-study:value': 'lone \udc00',
        'easy-study:pair': 'ok 😀',
        'easy-study:한글': '"값"',
        [`easy-study:${'n'.repeat(EXPORT_MAX_NAME_BYTES)}`]: 'longest name',
        [`easy-study:${'n'.repeat(EXPORT_MAX_NAME_BYTES + 1)}`]: 'too long',
        'easy-study:__proto__': '{"polluted":true}',
      }),
    );
    assert.deepEqual(Object.keys(items).sort(), ['__proto__', 'n'.repeat(EXPORT_MAX_NAME_BYTES), 'pair', '한글'].sort());
    assert.equal(items['pair'], 'ok 😀');
    assert.equal(Object.getOwnPropertyDescriptor(items, '__proto__')?.value, '{"polluted":true}');
    assert.equal(({} as Record<string, unknown>)['polluted'], undefined);
    // It round-trips through JSON as the shell reads it.
    assert.deepEqual(JSON.parse(JSON.stringify(items)), items);
  });

  test(`at most ${EXPORT_MAX_ITEMS} items, in name order`, () => {
    const many: Record<string, string> = {};
    for (let i = EXPORT_MAX_ITEMS + 49; i >= 0; i--) many[`easy-study:k${String(i).padStart(5, '0')}`] = '1';
    const items = exportedItems(fakeStorage(many));
    const names = Object.keys(items);
    assert.equal(names.length, EXPORT_MAX_ITEMS);
    assert.equal(names[0], 'k00000');
    assert.equal(names.at(-1), `k${String(EXPORT_MAX_ITEMS - 1).padStart(5, '0')}`);
  });

  test(`at most ${EXPORT_MAX_BYTES} bytes (UTF-8, names and values): what does not fit is skipped, smaller ones still go`, () => {
    const items = exportedItems(
      fakeStorage({
        'easy-study:a': 'x'.repeat(EXPORT_MAX_BYTES - 201), // 200 bytes left
        'easy-study:b': 'y'.repeat(300), // does not fit
        'easy-study:c': '가'.repeat(40), // 1 + 120 bytes: fits, 79 left
        'easy-study:d': '가'.repeat(40), // 121 bytes (41 UTF-16 units): does not fit
        'easy-study:e': 'z', // 2 bytes: fits
      }),
    );
    assert.deepEqual(Object.keys(items), ['a', 'c', 'e']);
    const bytes = Object.entries(items).reduce((n, [k, v]) => n + new TextEncoder().encode(k + v).byteLength, 0);
    assert.ok(bytes <= EXPORT_MAX_BYTES, `${bytes}`);
    // One value larger than the cap alone: left out, the rest goes.
    assert.deepEqual(exportedItems(fakeStorage({ 'easy-study:huge': 'h'.repeat(EXPORT_MAX_BYTES), 'easy-study:theme': '"dark"' })), { theme: '"dark"' });
  });

  test('the hook as main.tsx installs it', () => {
    const fakeWindow: Record<string, unknown> = { localStorage: fakeStorage({ 'easy-study:zoom': '1.5' }) };
    Object.assign(globalThis, { window: fakeWindow });
    const remove = exposePageHook('__easyStudyExport', (): PageExport => ({ v: 1, items: exportedItems(), unsentRecordings: 0 }));
    const hook = fakeWindow.__easyStudyExport as () => PageExport;
    assert.equal(JSON.stringify(hook()), '{"v":1,"items":{"zoom":"1.5"},"unsentRecordings":0}');
    remove();
    assert.equal('__easyStudyExport' in fakeWindow, false);
  });
});

/** A local recording with only the fields countUnsent looks at set. */
function rec(id: string, acked: number, captured: number, stopAcked = false): LocalRecording {
  return {
    id,
    docId: 'd1',
    title: id,
    acked,
    captured,
    nextSeq: 1,
    eventsAckedSeq: 0,
    wantPaused: false,
    serverPaused: false,
    stopBytes: stopAcked ? captured : null,
    stopAcked,
    liveTranscribe: true,
    createdAt: 0,
    updatedAt: 0,
  };
}

describe('countUnsent: recordings whose audio only this device has', () => {
  test('captured past the acknowledged offset and not stopped', () => {
    assert.equal(countUnsent([]), 0);
    assert.equal(countUnsent([rec('sent', 64_000, 64_000), rec('empty', 0, 0)]), 0);
    assert.equal(countUnsent([rec('a', 0, 32_000), rec('b', 64_000, 64_001), rec('sent', 10, 10)]), 2);
    // Stopped and acknowledged: done (the recorder drops it at the next recovery).
    assert.equal(countUnsent([rec('done', 32_000, 32_000, true), { ...rec('odd', 0, 5), stopAcked: true }]), 0);
  });
});

describe('UnsentCount: the count kept for a synchronous reader', () => {
  /** A persistent store over the in-memory one (as IndexedDB would be), whose reads can fail. */
  function source(db: MemoryRecordingDb, persistent = true) {
    let fail = false;
    let reads = 0;
    const get = async () => ({
      persistent,
      list: async () => {
        reads++;
        if (fail) throw new Error('Connection to Indexed Database server lost');
        return db.list();
      },
    });
    return { get, fail: (on: boolean) => void (fail = on), reads: () => reads };
  }

  /** Lets every pending promise step run. */
  const settle = () => new Promise<void>((resolve) => setImmediate(resolve));

  test('nothing before watch(); then the count, and -1 while a change is counted', async () => {
    const db = new MemoryRecordingDb(() => 0);
    const src = source(db);
    const count = new UnsentCount(src.get);
    await count.recount();
    assert.equal(count.get(), -1, 'not watched: not counted');
    assert.equal(src.reads(), 0);
    await count.watch();
    assert.equal(count.get(), 0);

    const store = await db.create({ id: 'r1', docId: 'd1', title: 'r1', liveTranscribe: true });
    await store.appendAudio(new Uint8Array(32_000));
    const counting = count.recount();
    assert.equal(count.get(), -1, 'a change being counted is not known yet');
    await counting;
    assert.equal(count.get(), 1);

    await store.setAcked(32_000);
    await count.recount();
    assert.equal(count.get(), 0);
    await store.appendAudio(new Uint8Array(100));
    await store.update({ stopBytes: 32_100 });
    await count.recount();
    assert.equal(count.get(), 1, 'stopping does not send the rest');
    await store.destroy();
    await count.recount();
    assert.equal(count.get(), 0);
  });

  test('changes during a count are counted after it, once', async () => {
    let recs = [rec('a', 0, 10)];
    let reads = 0;
    let release = () => {};
    const count = new UnsentCount(async () => ({
      persistent: true,
      list: async () => {
        reads++;
        await new Promise<void>((resolve) => (release = resolve));
        return recs;
      },
    }));
    const first = count.watch();
    await settle();
    assert.equal(reads, 1);
    recs = [rec('a', 0, 10), rec('b', 0, 10)];
    const second = count.recount();
    const third = count.recount();
    assert.equal(count.get(), -1);
    release();
    await settle();
    assert.equal(reads, 2, 'counted again for the changes');
    assert.equal(count.get(), -1, 'the first, stale count is not given out');
    release();
    await Promise.all([first, second, third]);
    assert.equal(reads, 2);
    assert.equal(count.get(), 2);
  });

  test('a store that cannot be read, or the in-memory fallback: -1 (the shell does not install)', async () => {
    const db = new MemoryRecordingDb(() => 0);
    const src = source(db);
    const count = new UnsentCount(src.get);
    src.fail(true);
    await count.watch();
    assert.equal(count.get(), -1);
    src.fail(false);
    await count.recount();
    assert.equal(count.get(), 0, 'it comes back once the store reads again');

    const memory = new UnsentCount(source(db, false).get);
    await memory.watch();
    assert.equal(memory.get(), -1);
    const unopenable = new UnsentCount(() => Promise.reject(new Error('no IndexedDB')));
    await unopenable.watch();
    assert.equal(unopenable.get(), -1);
  });
});
