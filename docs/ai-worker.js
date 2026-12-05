// CPU の思考役。reversi.wasm をもう 1 つ読み込み、受け取った棋譜を再生してから AI に手を聞く。
// コアは決定的なので、棋譜さえあれば GUI 側と同じ局面を再現できる。
"use strict";

const ready = fetch("reversi.wasm")
  .then((r) => r.arrayBuffer())
  .then((b) => WebAssembly.instantiate(b, {}))
  .then(({ instance }) => instance.exports);

onmessage = async ({ data }) => {
  const core = await ready;
  core.rv_reset();
  for (const m of data.hist) core.rv_play(m);
  core.rv_seed(data.seed);
  const move = core.rv_ai(data.level);
  postMessage({
    id: data.id,
    side: data.side,
    level: data.level,
    start: data.start,
    move,
    score: core.rv_ai_score(),
    exact: core.rv_ai_exact(),
    nodes: core.rv_ai_nodes() >>> 0,
  });
};
