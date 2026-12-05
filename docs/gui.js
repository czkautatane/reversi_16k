// GUI。ルールと AI はすべて reversi.wasm (コアモデル) にあり、ここは表示と入力だけを受け持つ。
// CPU の思考は ai-worker.js の別インスタンスで行い、画面が固まらないようにする。
"use strict";

const COLS = "abcdefgh";
const NAME = ["", "黒", "白"];
const sqName = (i) => COLS[i & 7] + ((i >> 3) + 1);
const $ = (id) => document.getElementById(id);

let core = null;      // wasm の exports
let cells = [];       // 盤の 64 個のボタン
let shown = [];       // いま画面に出ている石 (アニメーション判定用)
let lastMove = -1;
let message = "";
let evalText = "";
let thinking = false;
let requestId = 0;    // 古い思考結果を捨てるための番号
const worker = new Worker("ai-worker.js");

// ---------------------------------------------------------------- 起動
async function boot() {
  const buf = await (await fetch("reversi.wasm")).arrayBuffer();
  const { instance } = await WebAssembly.instantiate(buf, {});
  core = instance.exports;
  core.rv_seed(randomSeed());
  core.rv_reset();
  $("spec").textContent =
    `本体 ${buf.byteLength.toLocaleString()} B / 16,384 B ・ RAM ${core.__heap_base.value.toLocaleString()} B / 2,048 B`;

  buildBoard();
  buildPlayers();
  $("new").onclick = newGame;
  $("undo").onclick = undo;
  $("hints").onchange = render;
  worker.onmessage = onThought;
  newGame();
}

function randomSeed() {
  return (Math.random() * 0x7fffffff) | 1;
}

function buildBoard() {
  const board = $("board");
  for (let i = 0; i < 64; i++) {
    const b = document.createElement("button");
    b.className = "cell" + ([9, 13, 41, 45].includes(i) ? " star" : "");
    b.setAttribute("aria-label", sqName(i));
    b.onclick = () => clickCell(i);
    board.append(b);
    cells.push(b);
    shown.push(-1);
  }
}

function buildPlayers() {
  const opts = [["human", "人間"], ["0", "CPU Lv0 (ランダム)"]];
  for (let lv = 1; lv <= 6; lv++) opts.push([String(lv), `CPU Lv${lv}`]);
  for (const c of [1, 2]) {
    const sel = $(`player-${c}`);
    for (const [v, t] of opts) sel.add(new Option(t, v));
    sel.value = c === 1 ? "human" : "3";
    sel.onchange = () => { cancelThinking(); render(); next(); };
  }
}

/** 色 c の CPU レベル。人間なら -1。 */
function levelOf(c) {
  const v = $(`player-${c}`).value;
  return v === "human" ? -1 : Number(v);
}

// ---------------------------------------------------------------- 進行
function newGame() {
  cancelThinking();
  core.rv_seed(randomSeed());
  core.rv_reset();
  lastMove = -1;
  message = "";
  evalText = "";
  render();
  next();
}

function clickCell(i) {
  const t = core.rv_turn();
  if (!t || thinking || levelOf(t) >= 0 || !core.rv_legal(i)) return;
  evalText = "";
  play(i);
}

function play(i) {
  const mover = core.rv_turn();
  core.rv_play(i);
  lastMove = i;
  const t = core.rv_turn();
  message = core.rv_passed() ? `${NAME[3 - mover]}は打てる所がないのでパス` : "";
  render();
  if (t) next();
}

function undo() {
  cancelThinking();
  // 人間の手番まで戻す (両方 CPU なら 1 手だけ)
  const bothCpu = levelOf(1) >= 0 && levelOf(2) >= 0;
  do {
    if (!core.rv_undo()) break;
  } while (!bothCpu && core.rv_hist_len() > 0 && levelOf(core.rv_turn()) >= 0);
  const n = core.rv_hist_len();
  lastMove = n ? core.rv_hist(n - 1) : -1;
  message = "";
  evalText = "";
  render();
  if (bothCpu) return; // 両方 CPU のときは戻したところで止める (もう一度動かすには対局者を選び直す)
  next();
}

/** CPU の手番なら思考を頼む。 */
function next() {
  const t = core.rv_turn();
  if (!t || thinking) return;
  const lv = levelOf(t);
  if (lv < 0) return;
  thinking = true;
  const hist = [];
  for (let k = 0; k < core.rv_hist_len(); k++) hist.push(core.rv_hist(k));
  worker.postMessage({ id: ++requestId, hist, level: lv, seed: randomSeed(), side: t, start: performance.now() });
  render();
}

function onThought({ data }) {
  if (data.id !== requestId) return; // 取り消された思考
  // 速すぎる手は少し待って、何が起きたか目で追えるようにする
  const wait = Math.max(0, 350 - (performance.now() - data.start));
  setTimeout(() => {
    if (data.id !== requestId) return;
    thinking = false;
    evalText = describeEval(data);
    if (data.move >= 0) play(data.move);
    else render();
  }, wait);
}

function cancelThinking() {
  requestId++;
  thinking = false;
}

/** 評価値を「黒から見た」言葉にする。 */
function describeEval({ side, score, exact, nodes, level, move }) {
  if (level === 0) return `${NAME[side]} (Lv0) はランダムに ${sqName(move)}`;
  const s = side === 1 ? score : -score;
  const head = `${NAME[side]} Lv${level} → ${sqName(move)}`;
  if (exact) {
    const res = s === 0 ? "引き分け" : `${s > 0 ? "黒" : "白"}が ${Math.abs(s)} 石差で勝ち`;
    return `${head} ・ 読み切り: 最善なら${res} (${nodes.toLocaleString()} 局面)`;
  }
  if (Math.abs(s) >= 10000) {
    return `${head} ・ ${s > 0 ? "黒" : "白"}の勝ちを読み切り`;
  }
  const v = (s / 10).toFixed(1);
  return `${head} ・ 評価 黒から見て ${s >= 0 ? "+" : ""}${v} (${nodes.toLocaleString()} 局面)`;
}

// ---------------------------------------------------------------- 描画
function render() {
  const t = core.rv_turn();
  const humanTurn = t && !thinking && levelOf(t) < 0;
  const hints = $("hints").checked;

  for (let i = 0; i < 64; i++) {
    const c = core.rv_cell(i);
    const cell = cells[i];
    const can = humanTurn && core.rv_legal(i) === 1;
    cell.classList.toggle("can", can);
    cell.classList.toggle("last", i === lastMove);
    if (c !== shown[i]) {
      cell.textContent = "";
      if (c) {
        const d = document.createElement("i");
        d.className = `disc ${c === 1 ? "black" : "white"}`;
        if (shown[i] > 0) d.classList.add("flip");
        else if (shown[i] === 0) d.classList.add("place");
        cell.append(d);
      }
      shown[i] = c;
    }
    // ヒントの点 (石のないマスだけ)
    if (!c) {
      const want = can && hints;
      const has = cell.firstChild !== null;
      if (want && !has) {
        const h = document.createElement("i");
        h.className = "hint";
        cell.append(h);
      } else if (!want && has) cell.textContent = "";
    }
    cell.setAttribute("aria-label", `${sqName(i)} ${c ? NAME[c] : can ? "打てる" : "空き"}`);
  }

  const b = core.rv_count(1), w = core.rv_count(2);
  $("count-1").textContent = b;
  $("count-2").textContent = w;
  $("score-1").classList.toggle("turn", t === 1);
  $("score-2").classList.toggle("turn", t === 2);

  let status;
  if (!t) status = b === w ? `終局: 引き分け (${b} - ${w})` : `終局: ${b > w ? "黒" : "白"}の勝ち (${b} - ${w})`;
  else if (thinking) status = `${NAME[t]} (CPU Lv${levelOf(t)}) が考え中…`;
  else if (levelOf(t) < 0) status = `${NAME[t]}の番です`;
  else status = `${NAME[t]}の番`;
  $("status").textContent = message ? `${message}。${status}` : status;
  $("eval").textContent = evalText;
  $("undo").disabled = core.rv_hist_len() === 0;

  const kifu = $("kifu");
  const n = core.rv_hist_len();
  if (kifu.children.length !== n) {
    kifu.textContent = "";
    for (let k = 0; k < n; k++) {
      const li = document.createElement("li");
      li.innerHTML = `<span>${k + 1}.</span>${sqName(core.rv_hist(k))}`;
      kifu.append(li);
    }
    kifu.scrollTop = kifu.scrollHeight;
  }
}

boot().catch((err) => {
  $("status").textContent = "reversi.wasm を読み込めませんでした。HTTP サーバー経由で開いてください。";
  console.error(err);
});
