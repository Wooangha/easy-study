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

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (!process.argv.includes('--write')) {
    console.error('usage: node scripts/native-golden.ts --write');
    process.exit(2);
  }
  writeFileSync(GOLDEN_FILE, goldenText());
  writeFileSync(MARKDOWN_FILE, markdownText());
  writeFileSync(INK_FILE, inkText());
  console.log(`wrote ${GOLDEN_FILE}, ${MARKDOWN_FILE} and ${INK_FILE}`);
}
