// 出荷する docs/reversi.wasm そのものを検証する。
// 使い方: node tools/test.mjs
//
// 1. 本体サイズ ≤ 16384 バイト、import なし
// 2. __heap_base (スタック + 定数 + 静的変数の末尾) ≤ 2048
// 3. 2048 以降のメモリに番兵を書き、対局後も一切書き換わっていないこと
// 4. スタック領域の使用量 (番兵が書き換わった深さ)
// 5. 素朴な JS 実装とルール (合法手・盤面・パス・終局) が一致すること
// 6. AI の強さと 1 手あたりの時間
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const ROM_LIMIT = 16384;
const RAM_LIMIT = 2048;
const SENTINEL = 0xa5;

let failed = 0;
function check(ok, msg) {
  console.log(`${ok ? "OK  " : "NG  "} ${msg}`);
  if (!ok) failed++;
}

// ---------------------------------------------------------------- 読み込み
const bytes = readFileSync(join(root, "docs/reversi.wasm"));
const mod = new WebAssembly.Module(bytes);
const inst = new WebAssembly.Instance(mod, {});
const e = inst.exports;
const mem = new Uint8Array(e.memory.buffer);
const stackSize = Number(
  /stack-size=(\d+)/.exec(readFileSync(join(root, "core/.cargo/config.toml"), "utf8"))[1],
);

check(bytes.length <= ROM_LIMIT, `本体サイズ ${bytes.length} バイト (上限 ${ROM_LIMIT})`);
check(WebAssembly.Module.imports(mod).length === 0, "import なし (ブラウザでそのまま読み込める)");
const heapBase = e.__heap_base.value;
check(heapBase <= RAM_LIMIT, `使用メモリ末尾 __heap_base = ${heapBase} バイト (上限 ${RAM_LIMIT})`);
console.log(
  `     内訳: スタック ${stackSize} / 定数 ${e.rv_ram_addr() - stackSize} / RAM構造体 ${e.rv_ram_size()} / 余り ${heapBase - e.rv_ram_addr() - e.rv_ram_size()}`,
);

// 番兵: 2048 以降すべてと、スタック領域 [0, stackSize)
mem.fill(SENTINEL, RAM_LIMIT);
mem.fill(SENTINEL, 0, stackSize);

// ---------------------------------------------------------------- JS の参照実装 (素朴な配列版)
const DIRS = [[0, 1], [0, -1], [1, 0], [-1, 0], [1, 1], [-1, -1], [1, -1], [-1, 1]];
function refFlips(b, me, sq) {
  if (b[sq] !== 0) return [];
  const r0 = sq >> 3, c0 = sq & 7, op = 3 - me, out = [];
  for (const [dr, dc] of DIRS) {
    const line = [];
    let r = r0 + dr, c = c0 + dc;
    while (r >= 0 && r < 8 && c >= 0 && c < 8 && b[r * 8 + c] === op) {
      line.push(r * 8 + c);
      r += dr;
      c += dc;
    }
    if (line.length && r >= 0 && r < 8 && c >= 0 && c < 8 && b[r * 8 + c] === me) out.push(...line);
  }
  return out;
}
const refMoves = (b, me) => [...Array(64).keys()].filter((i) => refFlips(b, me, i).length > 0);
const wasmBoard = () => [...Array(64).keys()].map((i) => e.rv_cell(i));
const wasmMoves = () => [...Array(64).keys()].filter((i) => e.rv_legal(i));

// ---------------------------------------------------------------- ルールの照合
let rng = 1;
const rnd = (n) => {
  rng = (rng * 1103515245 + 12345) & 0x7fffffff;
  return rng % n;
};
let ruleOk = true, games = 0, passes = 0, undos = 0;
for (let g = 0; g < 300 && ruleOk; g++) {
  e.rv_reset();
  let b = wasmBoard(), me = 1;
  while (ruleOk) {
    const legal = refMoves(b, me);
    const wm = wasmMoves();
    if (e.rv_turn() !== me || JSON.stringify(legal) !== JSON.stringify(wm)) {
      ruleOk = false;
      console.log("  不一致", { g, turn: e.rv_turn(), me, legal, wm });
      break;
    }
    const sq = legal[rnd(legal.length)];
    const f = refFlips(b, me, sq);
    b[sq] = me;
    for (const i of f) b[i] = me;
    if (e.rv_play(sq) !== f.length) ruleOk = false;
    // 次の手番 (パス・終局) を参照実装で決める
    let next = 3 - me;
    if (!refMoves(b, next).length) {
      if (refMoves(b, me).length) {
        next = me;
        passes++;
        if (!e.rv_passed()) ruleOk = false;
      } else next = 0;
    }
    if (JSON.stringify(b) !== JSON.stringify(wasmBoard())) ruleOk = false;
    // ときどき 1 手戻して、また進め直す
    if (rnd(10) === 0 && e.rv_undo()) {
      undos++;
      e.rv_play(sq);
      if (JSON.stringify(b) !== JSON.stringify(wasmBoard())) ruleOk = false;
    }
    me = next;
    if (!me) {
      if (e.rv_turn() !== 0) ruleOk = false;
      break;
    }
  }
  const n1 = b.filter((x) => x === 1).length, n2 = b.filter((x) => x === 2).length;
  if (e.rv_count(1) !== n1 || e.rv_count(2) !== n2) ruleOk = false;
  games++;
}
check(ruleOk, `ルール照合: ランダム ${games} 局 (パス ${passes} 回, 戻す ${undos} 回) で参照実装と一致`);

// 棋譜
e.rv_reset();
[19, 18, 17].forEach((s) => e.rv_play(s));
check(e.rv_hist_len() === 3 && e.rv_hist(0) === 19 && e.rv_hist(2) === 17 && e.rv_hist(3) === -1, "棋譜の記録");

// ---------------------------------------------------------------- AI
function playGame(lvBlack, lvWhite, seed) {
  e.rv_reset();
  e.rv_seed(seed);
  let maxMs = 0, maxNodes = 0;
  while (e.rv_turn()) {
    const lv = e.rv_turn() === 1 ? lvBlack : lvWhite;
    const t = performance.now();
    const m = e.rv_ai(lv);
    const ms = performance.now() - t;
    if (lv > 0) {
      maxMs = Math.max(maxMs, ms);
      maxNodes = Math.max(maxNodes, e.rv_ai_nodes());
    }
    if (m < 0 || !e.rv_legal(m)) throw new Error(`AI が不正な手 ${m}`);
    e.rv_play(m);
  }
  return { diff: e.rv_count(1) - e.rv_count(2), maxMs, maxNodes };
}

for (let lv = 1; lv <= 6; lv++) {
  let win = 0, maxMs = 0, maxNodes = 0;
  const N = 10;
  for (let g = 0; g < N; g++) {
    // 先後を入れ替えながら、ランダム (level 0) と対戦
    const r = g & 1 ? playGame(0, lv, g + 1) : playGame(lv, 0, g + 1);
    if ((g & 1 ? -r.diff : r.diff) > 0) win++;
    maxMs = Math.max(maxMs, r.maxMs);
    maxNodes = Math.max(maxNodes, r.maxNodes);
  }
  check(win >= N * 0.8, `level ${lv} 対ランダム ${win}/${N} 勝, 1手最大 ${maxMs.toFixed(0)} ms / ${maxNodes} ノード`);
}
{
  // 強いレベルほど勝つか (先後入れ替え 2 局ずつ)
  let s = 0;
  for (let g = 0; g < 4; g++) {
    const r = g & 1 ? playGame(2, 5, g + 7) : playGame(5, 2, g + 7);
    s += Math.sign(g & 1 ? -r.diff : r.diff);
  }
  check(s > 0, `level 5 対 level 2 の勝ち越し (${s})`);
}
// 完全読みの値と実際の結果: 両者完全読みなら、読んだ値どおりに終わる
{
  e.rv_reset();
  e.rv_seed(99);
  while (e.rv_turn() && e.rv_count(1) + e.rv_count(2) < 50) e.rv_play(e.rv_ai(3));
  const me = e.rv_turn();
  e.rv_ai(6);
  const predicted = e.rv_ai_score();
  const wasExact = e.rv_ai_exact();
  while (e.rv_turn()) e.rv_play(e.rv_ai(6));
  const diff = (e.rv_count(1) - e.rv_count(2)) * (me === 1 ? 1 : -1);
  const empties = 64 - e.rv_count(1) - e.rv_count(2);
  const final = diff > 0 ? diff + empties : diff < 0 ? diff - empties : 0;
  check(wasExact && predicted === final, `完全読みの予測 ${predicted} と実際の最終石差 ${final} が一致`);
}

// ---------------------------------------------------------------- メモリ
let outside = 0;
for (let i = RAM_LIMIT; i < mem.length; i++) if (mem[i] !== SENTINEL) outside++;
check(outside === 0 && mem.length >= RAM_LIMIT, `2048 バイト以降は一度も書き換わっていない (${mem.length - RAM_LIMIT} バイトを検査)`);
let low = 0;
while (low < stackSize && mem[low] === SENTINEL) low++;
console.log(`     スタック使用量 (最大): ${stackSize - low} / ${stackSize} バイト`);
check(low > 0, "スタックに余裕がある");

console.log(failed ? `\n${failed} 件失敗` : "\nすべて成功");
process.exit(failed ? 1 : 0);
