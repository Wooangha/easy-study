// Golden vectors for the native app's port of the web client's pure logic (DESIGN §30): the TypeScript functions run
// over a grid of inputs and their answers are written to desktop/native/crates/es-core/tests/golden/, where the Rust
// port must give the same ones. tests/native-golden.test.ts fails when the file is not what this script writes now, so
// a change to the TypeScript is carried to the Rust too.
//
//   node scripts/native-golden.ts --write
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { looseDocIds, normalizeUnits, unitsByMembership } from '../shared/courseUnits.ts';
import {
  decodeInkPoints,
  encodeInkPoints,
  inkDistance,
  inkOutline,
  inkPieces,
  inkRect,
  inkTouches,
  simplifyInk,
  type InkPoint,
} from '../shared/ink.ts';
import { layoutRevision } from '../shared/layoutRevision.ts';
import type { Course, CourseGroup, CourseUnit, LayoutItem, LibraryLayout } from '../shared/types.ts';
import {
  allCollapseKeys,
  applyCourseMove,
  applyGroupMove,
  applyLectureMove,
  applyUnitChange,
  applyUnitMove,
  childrenOf,
  courseLabel,
  coursesInside,
  groupPath,
  isWithin,
  layoutEntries,
  layoutRows,
  lectureMovePatch,
  neighbourAfterDelete,
  normalizeLayout,
  parentOf,
  sameLayout,
  targetUnitId,
  withCourseAdded,
  withGroupAppended,
  withGroupTitle,
  withoutCourses,
  withoutGroup,
  type LayoutRow,
  type LectureMove,
  type UnitChange,
} from '../web/src/lib/libraryLayout.ts';
import { normalizeMathDelimiters } from '../web/src/lib/mathDelimiters.ts';

export const GOLDEN_FILE = fileURLToPath(new URL('../desktop/native/crates/es-core/tests/golden/library.json', import.meta.url));
export const MARKDOWN_FILE = fileURLToPath(new URL('../desktop/native/crates/es-core/tests/golden/markdown.json', import.meta.url));
export const INK_FILE = fileURLToPath(new URL('../desktop/native/crates/es-core/tests/golden/ink.json', import.meta.url));

// --- compact text forms, written the same way by the Rust test ---------------------------------------------------

const itemText = (item: LayoutItem | null | undefined): string => (item ? `${item.type === 'group' ? 'g' : 'c'}:${item.id}` : '-');
const parseItem = (text: string): LayoutItem | null =>
  text === '-' ? null : { type: text.startsWith('g:') ? 'group' : 'course', id: text.slice(2) };

/** "order / g1[title]=c:c1,g:g2; g2[…]=…" */
export function layoutText(layout: LibraryLayout): string {
  const groups = layout.groups.map((g) => `${g.id}[${g.title}]=${g.items.map(itemText).join(',')}`).join('; ');
  return `${layout.order.map(itemText).join(',')} / ${groups}`;
}

/** "c1=d1,d2;u1:d3,d4;u2:" per course, joined by " | ". */
export function coursesText(courses: readonly Course[]): string {
  return courses.map((c) => [`${c.id}=${c.docIds.join(',')}`, ...c.units.map((u) => `${u.id}[${u.title}]:${u.docIds.join(',')}`)].join(';')).join(' | ');
}

const unitsText = (units: readonly CourseUnit[]) => units.map((u) => `${u.id}[${u.title}]:${u.docIds.join(',')}`).join(';');

function rowsText(rows: readonly LayoutRow[]): string {
  return rows
    .map((row) => (row.type === 'course' ? `c:${row.course.id}` : `g:${row.group.id}(${rowsText(row.children)})`))
    .join(',');
}

// --- inputs -------------------------------------------------------------------------------------------------------

const unit = (id: string, docIds: string[], title = id.toUpperCase()): CourseUnit => ({ id, title, docIds });
const course = (id: string, docIds: string[], units: CourseUnit[] = []): Course => ({
  id,
  title: `과목 ${id}`,
  createdAt: '2026-01-01T00:00:00.000Z',
  docIds,
  units,
});
const group = (id: string, items: string[], title = `그룹 ${id}`): CourseGroup => ({
  id,
  title,
  createdAt: '2026-01-01T00:00:00.000Z',
  items: items.map((t) => parseItem(t)!),
});
const layoutOf = (order: string[], groups: CourseGroup[]): LibraryLayout => ({ order: order.map((t) => parseItem(t)!), groups });

export const COURSES: Course[] = [
  course('c1', ['d1', 'd2', 'd3']),
  course('c2', ['d4', 'd5', 'd6', 'd7'], [unit('u1', ['d5', 'd6']), unit('u2', ['d7'])]),
  course('c3', ['d8'], [unit('u3', ['d8']), unit('u4', [])]),
  course('c4', []),
  course('c5', ['d9', 'd10'], [unit('ua', ['d10'])]),
];

/** Raw layouts as a server or an old file could hold them; each is normalised first. */
const RAW_LAYOUTS: Array<LibraryLayout | null> = [
  null,
  { groups: [], order: [] },
  layoutOf(['g:g1', 'c:c3', 'g:g3', 'c:c4'], [group('g1', ['c:c1', 'g:g2']), group('g2', ['c:c2']), group('g3', [])]),
  // A course twice, a group in two places, a group inside itself, unknown ids, a group nowhere, a group defined twice.
  layoutOf(
    ['c:c1', 'g:g1', 'c:c1', 'c:zz', 'g:gz', 'g:g2'],
    [group('g1', ['g:g1', 'c:c2', 'g:g2']), group('g2', ['c:c3', 'g:g1']), group('g4', ['c:c5']), group('g1', ['c:c4'], 'twice')],
  ),
  layoutOf(['g:a'], [group('a', ['g:b']), group('b', ['g:c']), group('c', ['c:c2', 'c:c1'])]),
];

// --- the cases ----------------------------------------------------------------------------------------------------

function layoutCases(raw: LibraryLayout | null) {
  const layout = normalizeLayout(raw, COURSES);
  const groupIds = layout.groups.map((g) => g.id);
  const items: LayoutItem[] = [
    ...groupIds.map((id): LayoutItem => ({ type: 'group', id })),
    ...COURSES.map((c): LayoutItem => ({ type: 'course', id: c.id })),
    { type: 'course', id: 'cz' },
    { type: 'group', id: 'gz' },
  ];
  const parents: Array<string | null> = [null, ...groupIds, 'gz'];
  const befores = (parent: string | null): Array<LayoutItem | null> => [null, ...childrenOf(layout, parent), { type: 'course', id: 'c1' }];

  const courseMoves = COURSES.flatMap((c) =>
    parents.flatMap((groupId) =>
      befores(groupId).map((before) => ({
        courseId: c.id,
        groupId,
        before: itemText(before),
        out: layoutText(applyCourseMove(layout, { kind: 'course', courseId: c.id, groupId, before })),
      })),
    ),
  );
  const groupMoves = [...groupIds, 'gz'].flatMap((groupId) =>
    parents.flatMap((parentId) =>
      befores(parentId).map((before) => ({
        groupId,
        parentId,
        before: itemText(before),
        out: layoutText(applyGroupMove(layout, { kind: 'group', groupId, parentId, before })),
      })),
    ),
  );
  return {
    raw,
    normalized: layoutText(layout),
    revision: layoutRevision(layout),
    sameAsRaw: raw ? sameLayout(layout, raw) : null,
    rows: rowsText(layoutRows(layout, COURSES)),
    entries: layoutEntries(layout, COURSES).map((e) => `${e.course.id}@${e.group?.id ?? '-'}=${courseLabel(e)}`),
    collapseKeys: allCollapseKeys(layout, COURSES),
    items: items.map((item) => {
      const parent = parentOf(layout, item);
      return {
        item: itemText(item),
        parent: parent === undefined ? '?' : (parent ?? '-'),
        path: groupPath(layout, item).map((g) => g.id),
        neighbour: itemText(neighbourAfterDelete(layout, item)),
        inside: item.type === 'group' ? coursesInside(layout, item.id) : null,
      };
    }),
    within: groupIds.flatMap((a) => [...groupIds, 'gz'].map((b) => `${a}<${b}=${isWithin(layout, a, b)}`)),
    courseMoves,
    groupMoves,
    added: parents.map((groupId) => ({ groupId, out: layoutText(withCourseAdded(layout, 'cn', groupId)) })),
    appended: parents.map((parentId) => ({
      parentId,
      out: layoutText(withGroupAppended(layout, group('gn', ['c:c1', 'c:c3']), parentId)),
    })),
    withoutGroup: [...groupIds, 'gz'].map((groupId) => ({ groupId, out: layoutText(withoutGroup(layout, groupId)) })),
    withoutCourses: [['c1'], ['c2', 'c5'], []].map((ids) => ({ ids, out: layoutText(withoutCourses(layout, ids)) })),
    titled: groupIds.slice(0, 1).map((groupId) => ({ groupId, out: layoutText(withGroupTitle(layout, groupId, '새 이름')) })),
  };
}

function lectureCases() {
  const docs = ['d1', 'd4', 'd5', 'd7', 'd8', 'd10', 'd99'];
  const targets: Array<string | null> = [null, 'c1', 'c2', 'c3', 'c4', 'cz'];
  const cases = [];
  for (const docId of docs) {
    for (const courseId of targets) {
      const target = COURSES.find((c) => c.id === courseId);
      const befores = [null, docId, 'd1', ...(target?.docIds ?? [])].filter((v, i, all) => all.indexOf(v) === i);
      const units: Array<string | null | undefined> = [undefined, null, ...(target?.units.map((u) => u.id) ?? []), 'uz'];
      for (const beforeDocId of befores) {
        for (const unitId of units) {
          const move: LectureMove = { kind: 'lecture', docId, courseId, beforeDocId, ...(unitId === undefined ? {} : { unitId }) };
          const patch = lectureMovePatch(COURSES, move);
          cases.push({
            docId,
            courseId,
            beforeDocId,
            unitId: unitId === undefined ? '?' : unitId,
            target: target ? targetUnitId(target, move) : null,
            out: coursesText(applyLectureMove(COURSES, move)),
            patch: patch ? `${patch.courseId}=${patch.docIds.join(',')};${unitsText(patch.units)}` : null,
          });
        }
      }
    }
  }
  return cases;
}

function unitCases() {
  const changes = (c: Course): UnitChange[] => [
    { kind: 'create', unitId: 'un', title: '새 섹션' },
    ...c.units.map((u): UnitChange => ({ kind: 'create', unitId: u.id, title: 'dup' })),
    ...c.units.map((u): UnitChange => ({ kind: 'rename', unitId: u.id, title: '바뀐 이름' })),
    ...c.units.map((u): UnitChange => ({ kind: 'delete', unitId: u.id })),
    { kind: 'rename', unitId: 'uz', title: 'x' },
    { kind: 'delete', unitId: 'uz' },
  ];
  return {
    changes: COURSES.flatMap((c) =>
      changes(c).map((change) => ({ courseId: c.id, change, out: coursesText([applyUnitChange(c, change)]) })),
    ),
    moves: [...COURSES, course('cz', [])].flatMap((c) =>
      [...c.units.map((u) => u.id), 'uz'].flatMap((unitId) =>
        [null, ...c.units.map((u) => u.id), 'uz'].map((beforeUnitId) => ({
          courseId: c.id,
          unitId,
          beforeUnitId,
          out: coursesText(applyUnitMove(COURSES, { kind: 'unit', courseId: c.id, unitId, beforeUnitId })),
        })),
      ),
    ),
    loose: COURSES.map((c) => ({ courseId: c.id, out: looseDocIds(c) })),
  };
}

function shapeCases() {
  const inputs: Array<{ docIds: string[]; units: CourseUnit[] }> = [
    { docIds: [], units: [] },
    { docIds: ['a', 'b', 'c'], units: [] },
    { docIds: ['a', 'b', 'c', 'd'], units: [unit('u1', ['c', 'a']), unit('u2', ['d'])] },
    { docIds: ['a', 'b', 'c'], units: [unit('u1', ['a', 'x', 'a']), unit('u2', ['a', 'b'])] },
    { docIds: ['c', 'b', 'a', 'b'], units: [unit('u1', ['a', 'b']), unit('u2', ['c'])] },
    { docIds: ['e', 'a'], units: [unit('u1', ['b', 'a', 'e'])] },
  ];
  return inputs.map(({ docIds, units }) => {
    const n = normalizeUnits(docIds, units);
    const m = unitsByMembership(docIds, units);
    return {
      docIds,
      units,
      normalized: `${n.docIds.join(',')};${unitsText(n.units)}`,
      byMembership: `${m.docIds.join(',')};${unitsText(m.units)}`,
    };
  });
}

function revisionCases() {
  const texts = ['', 'c1', '과목😀', 'g:\u0000', 'a'.repeat(300)];
  return [
    ...texts.map((id) => ({ layout: { groups: [], order: [{ type: 'course' as const, id }] }, out: '' })),
    { layout: layoutOf(['g:x', 'g:x'], [group('x', ['g:x', 'c:y'])]), out: '' },
    { layout: layoutOf(['g:x'], [group('x', ['c:1']), group('x', ['c:2'])]), out: '' },
  ].map((c) => ({ ...c, out: layoutRevision(c.layout) }));
}

export function goldenCases() {
  return {
    courses: COURSES,
    layouts: RAW_LAYOUTS.map(layoutCases),
    lectures: lectureCases(),
    units: unitCases(),
    shapes: shapeCases(),
    revisions: revisionCases(),
  };
}

export const goldenText = () => `${JSON.stringify(goldenCases())}\n`;

// --- LLM Markdown before rendering (web/src/lib/mathDelimiters.ts) -------------------------------------------------

/** Pieces of LLM Markdown: delimiters, code, tables, lists, prose with stray `$`, half-written answers. */
const MARKDOWN_PIECES = [
  '\\( \\mathrm{FOLLOW}(E) = \\{ ), \\$ \\} \\)',
  '집합은\n\\[\n\\mathrm{FOLLOW}(S) = \\{ \\$ \\}\n\\]\n입니다.',
  '따라서 \\[ \\mathrm{FOLLOW}(S) = \\{ \\$ \\} \\] 이다.',
  '  \\[ a\n  + b \\] tail',
  '$$\\mathrm{FOLLOW}(A) = \\{ b, \\$ \\}$$',
  '   $$ x $$  ',
  '$$a$$ $$b$$',
  '$$$x$$$',
  '$$\n\\{ \\$ \\}\n$$',
  '| 비단말 | $\\texttt{id}$ | $+$ | $\\$$ |\n|---|---|---|---|\n| $ \\$ $ | $\\{ ), \\$ \\}$ | $\\texttt{\\$}$ | EOF |',
  'a | b\n--- | :---:\nc $\\$$ | d',
  '### FOLLOW = $\\{ \\$ \\}$',
  '- $\\mathrm{FOLLOW}(A) = \\{ b, \\$ \\}$',
  '> 주의: $\\{ \\$ \\}$ 는 입력의 끝',
  '1. 시작 기호 $S$에 대해 $\\$ \\in \\mathrm{FOLLOW}(S)$',
  '긴 식 $\\mathrm{FOLLOW}(S) =\n\\{ \\$ \\}$ 이어서',
  '가격은 \\$5 이고 $x$ 는 변수',
  '인라인 `$\\{ \\$ \\}$` 코드',
  '```\n$\\{ \\$ \\}$ \\( x \\)\n```',
  '~~~~\n\\[ y \\]\n~~~\n~~~~',
  'The end marker $ is appended to the input; FIRST($\\alpha$) is computed first.',
  '입력 끝에 $를 붙이고, $\\alpha$의 FIRST를 구해요.',
  '가격은 $5이고 할인하면 $3이에요. 변수 $x$ 도 있어요.',
  '$x$ 와 $ x + y $ 그리고 $a_1 b$',
  '$\\text{시작 기호}$ 와 $x \\in \\{ 가, 나 \\}$',
  'FOLLOW = $\\{ \\$ ',
  'a $x$ and \\( y',
  'price: $',
  'a \\\\[4pt] b \\\\(x\\\\)',
  '\\(\\) empty \\[ \\]',
  '``a `$x$` b`` and `$y$',
  '####### not a heading $a\\$b$',
  '1234567890. $c\\$$',
  '+ $d$\n\n  $$\n  e\n  $$',
  '$5 and $10 $\\{x\\}$',
  '수식 😀 \\(z\\) 그리고 $\\$$',
  'x\r\n$$y$$\r\n',
];

/** Each piece, then two pieces after each other in one paragraph, on two lines and in two paragraphs. */
function markdownCases() {
  const inputs = [...MARKDOWN_PIECES];
  for (const a of MARKDOWN_PIECES) for (const b of MARKDOWN_PIECES) for (const sep of [' ', '\n', '\n\n']) inputs.push(`${a}${sep}${b}`);
  return inputs.map((input) => [input, normalizeMathDelimiters(input)]);
}

export const markdownText = () => `${JSON.stringify(markdownCases())}\n`;

// ---------------------------------------------------------------------------
// 펜 strokes (shared/ink.ts): taps, lines, curves, sharp turns and a stroke long enough to be split, at three widths and
// aspects. Inputs sit on a grid of 1/1024 (pressure 1/64), so they are exact in JSON.
// ---------------------------------------------------------------------------

function mulberry32(seed: number) {
  let a = seed;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const grid = (v: number) => Math.round(Math.min(1, Math.max(0, v)) * 1024) / 1024;
const pressure = (v: number) => Math.round(Math.min(1, Math.max(0, v)) * 64) / 64;

function inkStrokes(): InkPoint[][] {
  const rand = mulberry32(20261210);
  const strokes: InkPoint[][] = [];
  const at = (x: number, y: number, p: number): InkPoint => ({ x: grid(x), y: grid(y), p: pressure(p) });
  // Taps: one point; a few that barely move while the pressure ramps up.
  strokes.push([at(0.5, 0.5, 0.5)]);
  strokes.push([at(0.3, 0.3, 0.2), at(0.3, 0.3, 0.4), at(0.301, 0.3, 0.6)]);
  strokes.push([at(0, 0, 1), at(0.001, 0, 0.5)]);
  // Straight lines, constant and changing pressure; a line along an edge.
  strokes.push([at(0.1, 0.2, 0.5), at(0.6, 0.2, 0.5)]);
  strokes.push(Array.from({ length: 20 }, (_, i) => at(0.1 + i * 0.02, 0.4 + i * 0.01, i / 19)));
  strokes.push(Array.from({ length: 12 }, (_, i) => at(0.999, 0.05 + i * 0.05, 0.5)));
  // Sharp turns: a V, an N, a zigzag.
  strokes.push([at(0.2, 0.2, 0.5), at(0.25, 0.4, 0.6), at(0.3, 0.2, 0.5)]);
  strokes.push([at(0.2, 0.6, 0.5), at(0.2, 0.4, 0.5), at(0.3, 0.6, 0.5), at(0.3, 0.4, 0.5)]);
  strokes.push(Array.from({ length: 16 }, (_, i) => at(0.1 + i * 0.03, i % 2 ? 0.3 : 0.35, 0.3 + (i % 3) * 0.2)));
  // Handwriting-like random walks: small steps, the pressure drifting.
  for (let s = 0; s < 24; s++) {
    const n = 2 + Math.floor(rand() * 120);
    let x = 0.1 + rand() * 0.8;
    let y = 0.1 + rand() * 0.8;
    let dir = rand() * Math.PI * 2;
    let p = rand();
    const pts: InkPoint[] = [];
    for (let i = 0; i < n; i++) {
      pts.push(at(x, y, p));
      dir += (rand() - 0.5) * (s % 3 === 0 ? 2.5 : 0.6);
      const step = (rand() * 0.006) * (s % 4 === 0 ? 0.1 : 1);
      x += Math.cos(dir) * step;
      y += Math.sin(dir) * step;
      p = Math.min(1, Math.max(0, p + (rand() - 0.5) * 0.2));
    }
    strokes.push(pts);
  }
  // A long scribble: more than MAX_INK_POINTS points after simplification (split into pieces).
  const long: InkPoint[] = [];
  for (let i = 0; i < 2100; i++) long.push(at(0.05 + (i % 400) * 0.002 + rand() * 0.003, 0.1 + Math.floor(i / 400) * 0.07 + rand() * 0.01, rand()));
  strokes.push(long);
  return strokes;
}

const xyp = (points: readonly InkPoint[]) => points.map((pt) => [pt.x, pt.y, pt.p]);

function inkCases() {
  const rand = mulberry32(7);
  const widths = [0.002, 0.0032, 0.0055];
  const aspects = [16 / 9, 4 / 3, 1];
  return inkStrokes().map((points, i) => {
    const width = widths[i % 3];
    const aspect = aspects[Math.floor(i / 3) % 3];
    const h = [540, 1500, 233][i % 3];
    const w = h * aspect;
    const rect = inkRect(points, width, aspect);
    const pts = encodeInkPoints(points, rect);
    const decoded = decodeInkPoints(pts, rect);
    const simple = simplifyInk(points, aspect);
    const probes = Array.from({ length: 4 }, () => [grid(rand()), grid(rand())]);
    const segments = Array.from({ length: 4 }, () => [grid(rand()), grid(rand()), grid(rand()), grid(rand()), Math.round(rand() * 40) / 4]);
    return {
      points: xyp(points),
      width,
      aspect,
      w,
      h,
      rect,
      pts,
      decoded: xyp(decoded),
      kept: simple.map((pt) => points.indexOf(pt)),
      pieces: inkPieces(points, width, aspect),
      // (Not for the long scribble: its path alone would be most of the file.)
      outline: points.length > 300 ? null : inkOutline(decoded, width, w, h),
      distances: probes.map(([x, y]) => [x, y, inkDistance(decoded, x, y, w, h)]),
      touches: segments.map(([ax, ay, bx, by, r]) => [ax, ay, bx, by, r, inkTouches(decoded, width, { x: ax, y: ay }, { x: bx, y: by }, w, h, r)]),
    };
  });
}

export const inkText = () => `${JSON.stringify(inkCases())}\n`;

// ---------------------------------------------------------------------------
// The chat side panel: Date.parse / toISOString of the server's timestamps, the usage limits read from them
// (web/src/lib/usage.ts, shared/usage.ts), selection geometry and what a drop / paste contains
// (web/src/lib/attachments.ts), the first line of a question (web/src/lib/format.ts). Those web modules import the
// client's texts, which need the DOM types this tsconfig leaves out: they are loaded at run time (web/tsconfig.json
// checks them). Nothing here depends on the time zone or the clock: no formatted times are written.
// ---------------------------------------------------------------------------

export const CHAT_FILE = fileURLToPath(new URL('../desktop/native/crates/es-core/tests/golden/chat.json', import.meta.url));

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const webModule = (path: string): Promise<any> => import(new URL(path, import.meta.url).href);

const nullIfNaN = (n: number) => (Number.isNaN(n) ? null : n);

/**
 * ISO 8601 forms (V8 reads the same instant in every time zone: an offset, or a date alone) and strings it refuses.
 * Not here: forms V8 reads as local time (a time without an offset, '2026-9-29', '+2026-09-29') and its other legacy
 * forms ('2026-09-29 03:00:00Z'), which es_core::js_date does not read.
 */
const DATE_STRINGS = [
  '2026-09-29T03:00:00.000Z',
  '2026-09-29T03:00:00Z',
  '2026-09-29T03:00Z',
  '2026-09-29T03:00:00.1Z',
  '2026-09-29T03:00:00.12Z',
  '2026-09-29T03:00:00.123456Z',
  '2026-09-29T03:00:00.999999999Z',
  '2026-09-29T23:59:59.9999Z',
  '2026-09-29T24:00:00Z',
  '2026-09-29T24:00Z',
  '2026-09-29T24:00:00.000Z',
  '2026-09-29T24:00:00.001Z',
  '2026-09-29T24:00:01Z',
  '2026-09-29T25:00:00Z',
  '2026-09-29T03:60:00Z',
  '2026-09-29T03:00:60Z',
  '2026-02-28T00:00:00Z',
  '2026-02-29T00:00:00Z',
  '2026-02-30T00:00:00Z',
  '2024-02-29',
  '2026-02-31',
  '2026-09-31',
  '2026-12-31T23:59:59.999Z',
  '2026-09-29t03:00:00z',
  '2026-09-29T03:00:00.000z',
  '2026-09-29T03:00:00+09:00',
  '2026-09-29T03:00:00.000+09:00',
  '2026-09-29T03:00:00+0900',
  '2026-09-29T03:00:00.123+0900',
  '2026-09-29T03:00+09:00',
  '2026-09-29T03:00:00-00:30',
  '2026-09-29T03:00:00-00:00',
  '2026-09-29T03:00:00+23:59',
  '2026-09-29T03:00:00.000-23:59',
  '2026-09-29T03:00:00+24:00',
  '2026-09-29T03:00:00+00:60',
  '2026-09-29T03:00:00+0960',
  '2026-09-29T03:00:00+09',
  '2026-09-29T03:00:00+09:3',
  '2026-09-29T03:00:00+09:00:00',
  '2026-09-29T03:00:00+09:00Z',
  '2026-09-29',
  '2026-09',
  '2026',
  '2026-09-29Z',
  '2026-09Z',
  '2026Z',
  '+002026-09-29T03:00:00Z',
  '-002026-09-29T03:00:00Z',
  '+002026',
  '+002026-09',
  '-000000-01-01T00:00:00Z',
  '-000001-01-01T00:00:00Z',
  '0000-01-01T00:00:00Z',
  '9999-12-31T23:59:59.999Z',
  '1970-01-01T00:00:00.000Z',
  '1970-01-01T00:00:00.000+00:00',
  '1969-12-31T23:59:59.999Z',
  '+275760-09-13T00:00:00.000Z',
  '+275760-09-13T00:00:00.001Z',
  '+275760-09-13T00:00:00.000+00:01',
  '+275760-09-13',
  '-271821-04-20T00:00:00.000Z',
  '-271821-04-19T23:59:59.999Z',
  '-271821-04-20',
  '',
  'x',
  'soon',
  ' 2026-09-29T03:00:00Z',
  '2026-09-29T03:00:00Z ',
  '2026-09-29T03:00:00.000Z\n',
  '2026-13-01',
  '2026-00-01',
  '2026-09-00',
  '2026-09-29T03Z',
  '2026-09-29TZ',
  '2026-09-29T3:00:00Z',
  '2026-09-29T03:0:00Z',
  '2026-09-29T03:00:00.Z',
  '2026-09-29T03:00:00,123Z',
  '20260929T030000Z',
  '2026-09-29T03:00:00.000Zx',
];

/** Instants (ms) for toISOString: four- and six-digit years, the ends of the range, fractions (cut towards zero). */
const ISO_TIMES = [
  0, 1, -1, 1.5, -1.5, -0.5, 0.9999, 1790650800123, 951782400000, -62167219200000, -62167219200001, -62198755200000,
  253402300799999, 253402300800000, 8.64e15, -8.64e15, -126078152400000,
];

/** Usage limits as a turn reports them, at random around NOW, each looked at from several moments. */
function limitReports() {
  const NOW = Date.parse('2026-09-29T03:00:00.000Z');
  const HOUR = 3_600_000;
  const iso = (hours: number) => new Date(NOW + hours * HOUR).toISOString();
  const rand = mulberry32(20261212);
  const pick = <T>(list: readonly T[]): T => list[Math.floor(rand() * list.length)];
  const limitWindow = () => {
    const w: Record<string, unknown> = {
      minutes: pick([90, 300, 1440, 4320, 10_080, 0, 61]),
      usedPercent: pick([0, 9, 12.4, 12.5, 40, 70, 79.4, 79.5, 80, 85, 99.5, 100, 101, -0.5, 0.49999999999999994, 2.5]),
    };
    const r = rand();
    if (r < 0.55) w.resetsAt = iso(pick([-6, -1, -0.1, 0, 0.5, 1, 2, 24, 50, 90]));
    else if (r < 0.6) w.resetsAt = 'soon';
    if (rand() < 0.2) w.label = pick(['Opus', 'Spark']);
    if (rand() < 0.25) w.binding = true;
    return w;
  };
  const reports = [];
  for (let i = 0; i < 120; i++) {
    const n = Math.floor(rand() * 4);
    reports.push({
      at: rand() < 0.05 ? 'never' : iso(pick([-0.02, -1, -1.5, -2, -3, -30, -48])),
      status: pick(['ok', 'warning', 'reached']),
      windows: Array.from({ length: n }, limitWindow),
    });
  }
  const nows = [-3, 0, 0.5, 1, 2, 6, 23, 30, 200].map((hours) => NOW + hours * HOUR);
  return { reports, nows };
}

/** What readUsageLimits makes of stored JSON: good reports, bad ones, and windows it drops or rounds. */
const RAW_LIMITS: unknown[] = [
  null,
  'junk',
  [1],
  {},
  { at: 'x', status: 'ok', windows: [] },
  { at: '2026-09-29T03:00:00.000Z', windows: {} },
  { at: '2026-09-29T03:00:00.000Z', status: 'weird', windows: [] },
  { at: '2026-09-29T03:00:00.000Z', status: 'reached', windows: [], extra: 1 },
  {
    at: '2026-09-29T03:00:00.000Z',
    status: 'warning',
    windows: [
      { minutes: 300, usedPercent: 12.4, resetsAt: '2026-09-29T05:00:00.000Z', label: 'Opus', binding: true },
      { minutes: 10_080, usedPercent: 9 },
      { minutes: 2.5, usedPercent: 1 },
      { minutes: 0, usedPercent: 5 },
      { minutes: -1, usedPercent: 5 },
      { minutes: '300', usedPercent: 5 },
      { minutes: 300, usedPercent: '5' },
      { minutes: 300, usedPercent: 50, resetsAt: 'soon', label: '', binding: 'yes' },
      { minutes: 300, usedPercent: 50, resetsAt: 5, label: 7 },
      null,
      'w',
    ],
  },
];

async function chatCases() {
  const attachments = await webModule('../web/src/lib/attachments.ts');
  const usage = await webModule('../web/src/lib/usage.ts');
  const format = await webModule('../web/src/lib/format.ts');
  const { readUsageLimits } = await import('../shared/usage.ts');
  const rand = mulberry32(20261211);

  // Selection geometry: drags on slide boxes at several zoom levels, letterboxed or not, past the edges, thin ones.
  const boxes = [
    { left: 100, top: 50, width: 800, height: 450 },
    { left: 300, top: 120, width: 400, height: 225 },
    { left: -900, top: -2600, width: 2400, height: 1350 },
    { left: 13.37, top: 7.5, width: 333.3, height: 187.4 },
    { left: 0, top: 0, width: 0, height: 300 },
  ];
  const aspects: Array<[number, number | null]> = [
    [16 / 9, 16 / 9],
    [16 / 9, 4 / 3],
    [4 / 3, 16 / 9],
    [16 / 9, 1600 / 901],
    [1, 0.7071],
    [16 / 9, null],
    [0, 1.5],
    [1.5, 0],
    [0.75, 1.3333],
  ];
  const frames = aspects.map(([box, image]) => ({ box, image, frame: attachments.imageFrame(box, image) }));
  const minPxs = [0, 5, 12, 40, 5000];
  const drags = [];
  for (let i = 0; i < 450; i++) {
    const box = boxes[i % boxes.length];
    const frame = frames[Math.floor(i / boxes.length) % frames.length].frame;
    const client = () => [box.left + (rand() * 1.4 - 0.2) * box.width, box.top + (rand() * 1.4 - 0.2) * box.height];
    const from = client();
    const to = i % 3 === 0 ? [from[0] + (rand() - 0.5) * box.width, from[1] + (rand() - 0.5) * 6] : client();
    const minPx = minPxs[i % minPxs.length];
    const a = attachments.toImagePoint(from[0], from[1], box, frame);
    const b = attachments.toImagePoint(to[0], to[1], box, frame);
    const size = attachments.framePixels(box, frame);
    const rect = attachments.regionFromPoints(a, b, size, minPx);
    drags.push({
      box,
      frame,
      from,
      to,
      minPx,
      a,
      b,
      size,
      rect,
      inBox: attachments.rectInBox(rect, frame),
      hypot: Math.hypot(to[0] - from[0], to[1] - from[1]),
      moved: [5, 6, 8].map((t) => attachments.movedBeyond({ x: from[0], y: from[1] }, { x: to[0], y: to[1] }, t)),
    });
  }
  const rects = [
    { x: 1, y: 1, w: 0, h: 0 },
    { x: 0.7, y: 0, w: 0.30000001, h: 1 },
    { x: -0.2, y: 0.5, w: 0.3, h: 0.6 },
    { x: 0.99995, y: 0.00005, w: 0.00001, h: 0.99999 },
    { x: 0.12345678, y: 0.87654321, w: 0.5, h: 0.2 },
  ];
  for (let i = 0; i < 300; i++) {
    const x = rand();
    const y = rand();
    rects.push({ x, y, w: rand() * (1.2 - x), h: rand() * (1 - y) });
  }

  // What a drop, a paste or a pick contains.
  const files: Array<[string, string]> = [
    ['lec3.pdf', 'application/pdf'],
    ['Lec4.PDF', ''],
    ['x.pdf', 'image/png'],
    ['x', 'application/pdf'],
    ['shot.png', 'image/png'],
    ['photo.HEIC', ''],
    ['scan.jpeg', 'application/octet-stream'],
    ['a.JPG', ''],
    ['b.Jfif', ''],
    ['c.avif', ''],
    ['d.heif', 'application/octet-stream'],
    ['logo.svg', 'image/svg+xml'],
    ['notes.docx', 'application/vnd.openxmlformats-officedocument.wordprocessingml.document'],
    ['README', ''],
    ['scan.bmp', 'image/bmp'],
    ['fax.tiff', 'image/tiff'],
    ['old.TIF', ''],
    ['icon.ico', 'image/vnd.microsoft.icon'],
    ['anim.gif', 'image/gif'],
    ['pic.webp', 'image/webp'],
    ['pic.avif', 'image/avif'],
    ['live.heic', 'image/heic-sequence'],
    ['old.jpg', 'image/pjpeg'],
    ['up.png', 'image/PNG'],
    ['UP.PNG', 'IMAGE/PNG'],
    ['.png', ''],
    ['a.', ''],
    ['a.tar.gz', ''],
    ['a.png.txt', 'text/plain'],
    ['a.ＰＮＧ', ''],
    ['그래프 1.HEIC', ''],
    ['blob', ''],
    ['a.png', 'text/plain'],
  ];
  const dragTypes = [
    ['application/pdf'],
    ['image/png', 'image/jpeg'],
    ['image/png', ''],
    [],
    ['image/bmp'],
    ['image/tiff', 'image/svg+xml'],
    ['IMAGE/PNG'],
    ['application/PDF'],
    ['image/heic-sequence', 'application/pdf'],
    ['image/pjpeg'],
    ['text/plain'],
  ];
  const pastedNames = [
    'image.png', 'Image.JPEG', '', 'graph.png', 'image.jpg', 'image.jpeg', 'image.jpgg', 'image.tif', 'image.tiff',
    'image.tifff', 'image.bmp', 'image.heic', 'image.HEIC', 'image.webp', 'image.gif', 'image.svg', 'images.png',
    'image.png ', ' image.png', 'image.png\n', 'imagexpng', 'İmage.png', 'ımage.png', 'IMAGE.GIF',
  ];
  const texts = ['', '  ', '\n\t', ' ', '﻿', '\u0085', '​', '　', ' ', '᠎', '\v\f\r', 'x', ' x ', 'Lemma 3.2'];
  const serverMessages = [
    'Payload Too Large', '첨부 실패 (HTTP 413)', '이미지 해상도가 너무 커서 처리할 수 없습니다', '이미지가 너무 큽니다 (최대 10 MB)',
    'HTTP 413 Payload Too Large', 'HTTP 413', 'HTTP 4130 x', 'HTTP 413x', 'HTTP 413_', 'HTTP 413-', 'HTTP 413 ',
    'http 413 payload too large', '413 Request Entity Too Large', '413  request entity too large.', 'Request Entity Too Large',
    'content too large', 'CONTENT TOO LARGE.', 'content too large..', 'payload too large!', '<html><body>413</body></html>',
    '  <html>', '', '   ', 'too large', 'File is too large', '413 Payload Too Large', '413\u0085Payload Too Large',
    'Payload Too Large', 'Payload Too Large 너무 큼', '1234 Payload Too Large', '(HTTP 413)', 'x (HTTP 41)',
    'x (HTTP 4133)', 'x (HTTP 413) ', '　Payload Too Large　', 'Request  Entity Too Large', '12 Payload Too Large',
  ];
  const firstLines: Array<[string, number]> = [
    ['', 120], ['abc', 120], ['  lead and trail  ', 120], ['line1\nline2', 120], ['\n\nafter blank\nnext', 120],
    ['a\r\nb', 120], ['x'.repeat(130), 120], ['x'.repeat(120), 120], ['x'.repeat(121), 120], ['한'.repeat(125), 120],
    ['😀'.repeat(70), 121], ['😀'.repeat(60), 120], ['a😀'.repeat(40), 120], ['  nbsp ﻿', 120], ['\u0085x', 120],
    ['abcdef', 5], ['abcde', 5], ['ab', 1], ['a', 1],
  ];

  const { reports, nows } = limitReports();

  return {
    dates: DATE_STRINGS.map((s) => [s, nullIfNaN(Date.parse(s))]),
    isoStrings: ISO_TIMES.map((t) => [t, new Date(t).toISOString()]),
    frames,
    drags,
    roundRects: rects.map((r) => [r, attachments.roundRect(r)]),
    files: files.map(([name, type]) => {
      const f = { name, type };
      return [name, type, attachments.isPdfLike(f), attachments.isImageLike(f), attachments.imageContentType(f)];
    }),
    dragTypes: dragTypes.map((types) => [types, attachments.classifyDragTypes(types)]),
    pastedNames: pastedNames.map((name) => [name, attachments.isGenericPastedName(name)]),
    blank: texts.map((text) => [text, attachments.clipboardImages(text, [{ name: 'a.png', type: 'image/png' }]).length === 1]),
    serverMessages: serverMessages.map((m) => [m, m !== '' && attachments.attachErrorMessage(413, m) === m]),
    firstLines: firstLines.map(([text, max]) => [text, max, format.firstLine(text, max)]),
    limits: reports.map((limits) => ({
      limits,
      cases: nows.map((now) => {
        const current = usage.currentWindows(limits, now);
        const items: Array<{ text: string; level: string }> = usage.limitItems(limits, now);
        return {
          now,
          current: current.map((w: unknown) => limits.windows.indexOf(w as Record<string, unknown>)),
          percents: current.map((w: { usedPercent: number }) => Math.round(w.usedPercent)),
          holds: usage.statusHolds(limits, now),
          levels: items.map((i) => i.level),
          resets: items.map((i) => /% \(/.test(i.text)),
          aged: usage.limitsAge(limits, now) !== null,
          next: usage.nextLimitsChange(limits, now),
        };
      }),
    })),
    newer: reports.slice(0, 12).flatMap((a, i) => reports.slice(0, 12).map((b, j) => [i, j, usage.newerLimits(a, b) === a ? i : j])),
    readLimits: RAW_LIMITS.map((raw) => [raw, readUsageLimits(raw) ?? null]),
  };
}

export const chatText = async () => `${JSON.stringify(await chatCases())}\n`;

// ---------------------------------------------------------------------------
// The recording (녹음) side: JavaScript's number formatting (String(n), toFixed) where the copy shows numbers, the
// playback speed (web/src/lib/recording/rate.ts), the "여기부터 p.N" markers (markers.ts), time ↔ segment ↔ slide
// (timeline.ts), the SSE events and their reducer (events.ts), the uploader's arithmetic and request bodies
// (uploader.ts, pcm.ts), the labels' decisions (labels.ts) and the stored settings (settings.ts). Loaded at run time,
// like the chat's modules. Not here: levelOf (Math.log10 may differ in the last bit from the platform's), and inputs
// the Rust types cannot hold (segment ids or slides that are not whole numbers, slides past 2^32).
// ---------------------------------------------------------------------------

export const RECORDING_FILE = fileURLToPath(new URL('../desktop/native/crates/es-core/tests/golden/recording.json', import.meta.url));

/** A double with a random mantissa and decimal exponent in [lo, hi]. */
const randomDouble = (rand: () => number, lo: number, hi: number) => rand() * 10 ** (lo + Math.floor(rand() * (hi - lo + 1)));

function recordingInfo(patch: Record<string, unknown> = {}) {
  return {
    id: 'rec-1',
    docId: 'doc-1',
    title: '녹음',
    source: 'live',
    status: 'recording',
    language: 'ko',
    model: 'm',
    liveTranscribe: true,
    createdAt: '2026-09-27T00:00:00Z',
    durationSec: 10.5,
    transcriptStatus: 'running',
    transcribedSec: 4.25,
    alignment: 'timeline',
    hasManualMarkers: false,
    playback: null,
    ...patch,
  };
}

async function recordingCases() {
  const rate = await webModule('../web/src/lib/recording/rate.ts');
  const labels = await webModule('../web/src/lib/recording/labels.ts');
  const markers = await webModule('../web/src/lib/recording/markers.ts');
  const timeline = await webModule('../web/src/lib/recording/timeline.ts');
  const events = await webModule('../web/src/lib/recording/events.ts');
  const uploader = await webModule('../web/src/lib/recording/uploader.ts');
  const pcm = await webModule('../web/src/lib/recording/pcm.ts');
  const settings = await webModule('../web/src/lib/recording/settings.ts');
  const rand = mulberry32(20261213);
  const int = (n: number) => Math.floor(rand() * n);
  const pick = <T>(xs: readonly T[]): T => xs[int(xs.length)];

  // Number → string, and toFixed.
  const numbers = [
    0, 1, 1.5, 0.1 + 0.2, 1 / 3, 2 / 3, 1e21, 1e-7, 1.5e-7, 123456789012345680000, 1.005, 44.9, 5e-324, 1.7976931348623157e308,
    1e-6, 0.000001234, 1e20, 999999999999999900000, 2 ** 53, 2 ** 53 + 2, 100, 1e300, 4.35, -1.5, -0.000001, -1e21, 5e-7,
    0.5, 1.1 + 0.2, 25, 0.29, 1.01, 2.68, 1234.5678, 1e-300, 9.999999999999999e20, 1.0000000000000002,
  ];
  for (let i = 0; i < 150; i++) numbers.push(randomDouble(rand, -12, 25));
  for (let i = 0; i < 100; i++) numbers.push(Math.round(rand() * 30000) / 100);
  for (let i = 0; i < 50; i++) numbers.push(int(1000) / 10);
  const fixed = [
    0.5, 1.5, 2.5, 1.005, 1.045, 1.25, 1.35, 8.345, 0.05, 0.15, 999.95, 4.294967296, 1.2499999999999998, 1e20, 1.23e21, 0, 1e-10,
    -1.005, -0.04, 0.574041195, 0.190085487, 9.95, 99.95, 0.95,
  ];
  for (let i = 0; i < 150; i++) fixed.push(randomDouble(rand, -4, 12));
  for (let i = 0; i < 50; i++) fixed.push(int(100000) / 1000 + 0.05);

  const sizes = [0, 1, 499_999, 500_000, 999_999_999, 1e9, 1.05e9, 1.25e9, 1.35e9, 4 * 1024 ** 3, 574_041_195, 190_085_487, 2.5e6, 1.5e6];
  for (let i = 0; i < 100; i++) sizes.push(Math.floor(randomDouble(rand, 3, 10)));

  // The playback speed.
  const raws = [...rate.SNAP_RATES];
  for (const m of rate.SNAP_RATES as number[]) {
    for (const d of [rate.MAGNET_HOLD, rate.MAGNET_REACH, (rate.MAGNET_HOLD + rate.MAGNET_REACH) / 2, 0.06, 0.125, 0.01]) raws.push(m - d, m + d);
  }
  for (let i = 0; i < 300; i++) raws.push(-0.5 + rand() * 4);
  for (let i = 0; i < 100; i++) raws.push(int(400) / 100);
  for (let i = 0; i < 100; i++) raws.push(Math.round((0.3 + rand() * 3) * 1000) / 1000);
  const fractions: number[] = [0, 1, 0.2, 0.5];
  for (const travel of [140, 222, 400]) for (let x = 0; x <= travel; x += 0.25 * (1 + int(8))) fractions.push(x / travel);
  const typed = ['', ' ', 'abc', '-1', '1.2.3', '1e1', '0x2', '.', '1..5', 'x', '2xx', '1,5,0', '٣', '１.５', '1.5 x', '1.5 배속'];
  const suffixes = ['', 'x', 'X', '×', '배', '배속', ' x', '\t×', '　배속', '속'];
  const spaces = ['', ' ', ' ', '﻿', ' ', '\t\n'];
  for (let i = 0; i < 300; i++) {
    const decimals = int(5);
    let n = (rand() * pick([1, 4, 10, 1000])).toFixed(decimals);
    if (rand() < 0.2) n = n.replace('.', ',');
    if (rand() < 0.1 && n.startsWith('0.')) n = n.slice(1);
    if (rand() < 0.1 && decimals === 0) n += '.';
    typed.push(`${pick(spaces)}${n}${pick(suffixes)}${pick(spaces)}`);
  }
  typed.push('1.005', '1.255', '0.285', '2.675', '1.015', '1.125', '2.345', '0.005', '0.015', '9.995', '99999999999999999999999');

  // The markers: random edits, each giving the whole list.
  const markerRuns = [];
  for (let run = 0; run < 60; run++) {
    const pageCount = rand() < 0.3 ? null : 1 + int(30);
    let state: Array<{ t: number; slide: number | null }> = [];
    const slide = () => (rand() < 0.15 ? null : int((pageCount ?? 30) + 4));
    const time = () => {
      if (state.length > 0 && rand() < 0.4) return pick(state).t + (rand() - 0.5) * 1.3;
      return pick([Math.round(rand() * 600_000) / 1000, rand() * 600, -rand() * 5, int(600)]);
    };
    const steps = [];
    for (let i = 0; i < 12; i++) {
      const r = rand();
      let action;
      if (r < 0.6) action = { type: 'add', t: time(), slide: slide() };
      else if (r < 0.8) action = { type: 'remove', t: time() };
      else if (r < 0.95) action = { type: 'set', markers: Array.from({ length: int(6) }, () => ({ t: time(), slide: slide() })) };
      else action = { type: 'clear' };
      state = markers.markersReducer(state, action, pageCount);
      steps.push([action, state]);
    }
    markerRuns.push({ pageCount, steps });
  }
  const storedMarkers = [
    null, 'nope', 7, [], [{ t: 3, slide: null }, { t: 'x' }, 7], [{ t: 1, slide: 2.5 }, { t: 2, slide: 0 }, { t: 3, slide: -1 }],
    [{ t: 1.004, slide: 2 }, { t: 1.2, slide: 3 }, { t: 0.7, slide: null }], [{ t: -4, slide: 1 }, { t: 9 }, [1, 2], { slide: 3 }],
    [{ t: 10.125, slide: 4 }, { t: 10.135, slide: 5 }, { t: 2.675, slide: 1 }],
  ];

  // Time ↔ segment ↔ slide, on random transcripts.
  const transcripts = [];
  for (let k = 0; k < 40; k++) {
    const n = int(14);
    const segments = [];
    let t = rand() * 5;
    for (let id = 0; id < n; id++) {
      const start = rand() < 0.1 ? t : (t += Math.round(rand() * 8000) / 1000);
      const end = start + pick([Math.round(rand() * 6000) / 1000, rand() * 6, -0.5, 0]);
      segments.push({ id: pick([id, id * 3 + 1, n - id]), start, end, text: `s${id}`, slide: rand() < 0.2 ? null : 1 + int(5) });
    }
    const sorted = timeline.sortSegments(segments);
    const times = [-1, 0, ...Array.from({ length: 8 }, () => rand() * (t + 10)), ...sorted.map((s: { start: number }) => s.start)];
    transcripts.push({
      segments,
      sorted: sorted.map((s: { id: number; start: number }) => [s.id, s.start]),
      at: times.map((x) => [x, timeline.segmentIndexAt(sorted, x), timeline.slideAtTime(sorted, x)]),
      groups: timeline
        .groupBySlide(sorted)
        .map((g: { slide: number | null; start: number; segments: unknown[] }) => [g.slide, g.start, g.segments.length]),
      speech: [...timeline.speechSecondsBySlide(sorted)],
      last: events.lastSegmentId(sorted),
    });
  }
  const seconds = [0, -4, 0.5, 59.4, 59.5, 60, 65.9, 119.5, 3599.5, 3600, 3723, 86399.9, 360000];
  for (let i = 0; i < 150; i++) seconds.push(randomDouble(rand, -1, 5));
  const lags = Array.from({ length: 40 }, () => [rand() * 600, rand() * 600]);
  const loaded = Array.from({ length: 40 }, () => [rand() * 300, rand() * 300]);

  // The SSE events.
  const seg = (id: number, start: number, slide: number | null = 1) => ({ id, start, end: start + 2.5, text: `s${id}`, slide });
  const frames: Array<[string, string]> = [
    ['segment', JSON.stringify({ type: 'segment', segment: seg(1, 0) })],
    ['segment', JSON.stringify(seg(2, 1.25, null))],
    ['message', JSON.stringify({ type: 'segment', segment: seg(3, 2) })],
    ['segment', JSON.stringify({ type: 'segment', segment: { ...seg(4, 3), slide: 'x' } })],
    ['segment', JSON.stringify({ type: 'segment', segment: { id: 5, start: 1, end: 2, slide: 1 } })],
    ['segment', JSON.stringify({ type: 'segment', segment: null })],
    ['segment', JSON.stringify({ segment: seg(6, 4) })],
    ['segment', '{not json'],
    ['segment', ''],
    ['segment', '[]'],
    ['segment', '5'],
    ['status', JSON.stringify({ type: 'status', recording: recordingInfo() })],
    ['status', JSON.stringify(recordingInfo({ status: 'ready', error: 'x', detectedLanguage: 'en' }))],
    ['status', JSON.stringify(recordingInfo({ playback: { url: '/a.wav', mime: 'audio/wav' }, transcriptStatus: 'ready' }))],
    ['status', JSON.stringify({ type: 'status', recording: { id: 'r', status: 'ready' } })],
    ['status', '{}'],
    ['realigned', JSON.stringify([{ id: 1, slide: 4 }, { bad: true }, { id: 2, slide: null }, { id: 3 }])],
    ['realigned', JSON.stringify({ type: 'realigned', segments: [{ id: 7, slide: 2 }] })],
    ['message', JSON.stringify({ type: 'realigned', segments: 'no' })],
    ['realigned', JSON.stringify({ segments: [] })],
    ['realigned', '{}'],
    ['realigned', '"text"'],
    ['ping', ''],
    ['ping', '{}'],
    ['message', JSON.stringify({ type: 'ping' })],
    ['message', '{}'],
    ['whatever', '{}'],
    ['status', JSON.stringify({ type: 5, id: 'r', status: 'ready', docId: 'd' })],
  ];
  const feedRuns = [];
  for (let run = 0; run < 30; run++) {
    let state: { info: unknown; segments: Array<{ id: number }> } = { info: null, segments: [] };
    const steps = [];
    for (let i = 0; i < 15; i++) {
      const r = rand();
      let event;
      if (r < 0.6) {
        const id = int(12);
        const start = pick([int(20), Math.round(rand() * 20000) / 1000]);
        event = { type: 'segment', segment: seg(id, start, rand() < 0.2 ? null : 1 + int(4)) };
      } else if (r < 0.85) {
        event = { type: 'realigned', segments: Array.from({ length: int(4) }, () => ({ id: int(14), slide: rand() < 0.3 ? null : 1 + int(4) })) };
      } else if (r < 0.95) {
        event = { type: 'status', recording: recordingInfo({ transcribedSec: int(100) }) };
      } else {
        event = { type: 'ping' };
      }
      const next = events.applyRecordingEvent(state, event);
      steps.push([event, next !== state, next.segments]);
      state = next;
    }
    feedRuns.push(steps);
  }

  // The uploader's arithmetic and bodies.
  const jitters = Array.from({ length: 60 }, () => [pick([250, 500, 1000, 2000, 4000, 15000, 3]), rand()]);
  const offsets = [
    { offset: 12 }, { offset: 0 }, { offset: -1 }, { offset: 1.5 }, { offset: '3' }, null, [], { offset: 12.0 }, { offset: 2 ** 40 }, {}, 'x',
  ];
  const slideBodies = Array.from({ length: 20 }, () =>
    Array.from({ length: 1 + int(5) }, (_, i) => ({ seq: i + 1, t: Math.round(randomDouble(rand, -1, 4) * 1000) / 1000, slide: 1 + int(300) })),
  );
  slideBodies.push([{ seq: 1, t: 1e21, slide: 1 }, { seq: 2, t: 5e-7, slide: 2 }, { seq: 3, t: 0, slide: 3 }]);
  const byteCounts = [0, 1, 31_999, 32_000, 48_000, 16_000, 47_999, 3_200];
  for (let i = 0; i < 60; i++) byteCounts.push(Math.floor(randomDouble(rand, 2, 9)));
  const durations = [1.5, 0.00003, -1, 0, 1e-5, 3.1250001, 0.000031, 0.0000312];
  for (let i = 0; i < 60; i++) durations.push(randomDouble(rand, -5, 4));
  const clocks = Array.from({ length: 40 }, () => randomDouble(rand, -3, 4));

  // The labels' decisions.
  const progress = Array.from({ length: 60 }, () => [pick([0, -1, rand() * 500, int(500)]), pick([rand() * 600, int(600), 0])]);
  const downloads = Array.from({ length: 40 }, () => [int(2_000_000_000), pick([0, int(2_000_000_000), 1_000_000_000])]);
  const fileNames: Array<[string, string]> = [
    ['a.bin', 'audio/mp4'], ['lecture.MOV', ''], ['x.m4a', ''], ['slides.pdf', 'application/pdf'], ['x.txt', ''], ['m4a', ''],
    ['x.3g2', ''], ['x.AIFF', ''], ['x.aif', ''], ['x.aiff ', ''], ['x.webm', 'VIDEO/webm'], ['x', 'Audio/x'], ['x.ogg.txt', ''],
    ['.m4a', ''], ['a.M4A', 'text/plain'], ['ſ.mp3', ''], ['x.mp3\n', ''], ['x.oga', ''], ['x.weba', ''], ['x.amr', ''],
  ];
  const titles = [
    '3주차 강의.m4a', '.m4a', ' a .b.mp3', 'no-extension.', 'plain', '  spaced  .wav', ' nbsp .mp3', '﻿bom.m4a', ' . ',
    'a..b', ' line.mp3', 'x. ', '   .mp3', 'tab\t.m4a',
  ];
  const agents = [
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)', 'Mozilla/5.0 (X11; Linux x86_64)',
    'Mozilla/5.0 (Linux; Android 14)', 'Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)', 'Mozilla/5.0 (iPad; CPU OS 17_0)',
    'curl/8', 'MACINTOSH', 'android linux', 'x11', '',
  ];
  const settingValues = [
    null, {}, 'x', [], { model: 'small-q5_1', language: 'auto', liveTranscribe: false }, { model: '', language: 'de', liveTranscribe: 'no' },
    { model: 'm'.repeat(100) }, { model: 'm'.repeat(101) }, { model: '😀'.repeat(50) }, { model: '😀'.repeat(51) }, { model: 5 },
    { language: 'en' }, { language: 'ko', liveTranscribe: true }, { language: 'KO' },
  ];

  return {
    numbers: numbers.map((x) => [x, String(x)]),
    toFixed: fixed.flatMap((x) => [0, 1, 2, 3].map((d) => [x, d, x.toFixed(d)])),
    sizes: sizes.map((b) => [b, labels.formatSize(b)]),
    rates: raws.map((r) => [
      r,
      rate.pullToMark(r),
      rate.dragRate(r),
      rate.stepRate(r, 1),
      rate.stepRate(r, -1),
      rate.nextSnapRate(r, 1),
      rate.nextSnapRate(r, -1),
      rate.formatRate(r),
      rate.rateFraction(r),
      rate.clampRate(r),
      rate.isPlaybackRate(r),
    ]),
    fractions: fractions.map((f) => [f, rate.rateAt(f), rate.pullToMark(rate.rateAt(f)), rate.dragRate(rate.pullToMark(rate.rateAt(f)))]),
    parseRates: typed.map((t) => [t, rate.parseRate(t)]),
    markerRuns,
    storedMarkers: storedMarkers.map((v) => [v, markers.parseStoredMarkers(v)]),
    transcripts,
    clocks: seconds.map((x) => [x, timeline.formatClock(x), timeline.formatSpan(x), timeline.recentMinutes(x), timeline.recentMinutes(x, 5)]),
    lags: lags.map(([a, b]) => [a, b, timeline.transcriptLag(a, b)]),
    loaded: loaded.map(([l, t]) => [l, t, timeline.pastLoadedEnd(l, t)]),
    frames: frames.map(([name, data]) => [name, data, events.parseRecordingEvent(name, data)]),
    feedRuns,
    jitters: jitters.map(([ms, r]) => [ms, r, uploader.jitter(ms, () => r)]),
    backoffs: [[250, 4000], [1000, 15000], [3, 10]].map(([min, max]) => {
      const out = [];
      for (let b = 0, i = 0; i < 8; i++) out.push((b = uploader.nextBackoff(b, min, max)));
      return [min, max, out];
    }),
    offsets: offsets.map((v) => [v, uploader.offsetOf(v)]),
    slideBodies: slideBodies.map((evs) => [evs, JSON.stringify(evs.map((e) => ({ t: e.t, slide: e.slide })))]),
    bytes: byteCounts.map((n) => [n, pcm.bytesToSeconds(n), Math.round(pcm.bytesToSeconds(n))]),
    durations: durations.map((d) => [d, pcm.secondsToBytes(d)]),
    meter: [-100, -60, -30, 0, 6, -59.99, -0.01, ...Array.from({ length: 30 }, () => -80 + rand() * 90)].map((db) => [db, pcm.meterFraction(db)]),
    slideTimes: clocks.map((t) => [t, Math.round(t * 1000) / 1000]),
    progress: progress.map(([transcribed, duration]) => {
      const info = { durationSec: duration, transcribedSec: transcribed };
      const f = labels.transcriptFraction(info);
      return [transcribed, duration, f, f === null ? null : Math.round(f * 100)];
    }),
    downloads: downloads.map(([received, total]) => [
      received,
      total,
      labels.downloadFraction({ downloading: { receivedBytes: received, totalBytes: total } }),
    ]),
    files: fileNames.map(([name, type]) => [name, type, labels.isRecordingFile({ name, type })]),
    titles: titles.map((name) => [name, labels.titleFromFileName(name)]),
    platforms: agents.flatMap((ua) => [0, 1, 5].map((n) => [ua, n, labels.detectPlatform(ua, n)])),
    settings: settingValues.flatMap((v) => ['ko', 'en'].map((lang) => [v, lang, settings.parseRecordingSettings(v, lang)])),
  };
}

export const recordingText = async () => `${JSON.stringify(await recordingCases())}\n`;

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (!process.argv.includes('--write')) {
    console.error('usage: node scripts/native-golden.ts --write');
    process.exit(2);
  }
  writeFileSync(GOLDEN_FILE, goldenText());
  writeFileSync(MARKDOWN_FILE, markdownText());
  writeFileSync(INK_FILE, inkText());
  writeFileSync(CHAT_FILE, await chatText());
  writeFileSync(RECORDING_FILE, await recordingText());
  console.log(`wrote ${GOLDEN_FILE}, ${MARKDOWN_FILE}, ${INK_FILE}, ${CHAT_FILE} and ${RECORDING_FILE}`);
}
