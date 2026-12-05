# REVERSI 16K

本体 16KB 以内・RAM 2KB 以内に収めたリバーシのコアモデルです。GUI は別ファイルで、GitHub Pages の静的サイトとしてそのまま動きます。

| 項目 | 上限 | 実測 |
|---|---:|---:|
| 本体 (`docs/reversi.wasm`) | 16,384 B | 5,451 B |
| RAM (線形メモリの使用範囲) | 2,048 B | 1,216 B |

- **コアモデル** (`core/`): ルール (合法手・反転・パス・終局・棋譜・1手戻す) と CPU 思考 (αβ探索・終盤完全読み)。Rust の `no_std` で書き、WebAssembly 1 ファイルにビルドします。import はなく、ブラウザでも Node でもそのまま読み込めます。
- **GUI** (`docs/`): HTML・CSS・JS だけで書いた表示と入力です。ルールは持たず、すべて wasm に問い合わせます。

## 「16KB」「2KB」の数え方

- **本体**: 出荷する `docs/reversi.wasm` のファイルサイズです。
- **RAM**: wasm の線形メモリのうち、コアが使う範囲の末尾 `__heap_base` です。次のものをすべて含みます。
  - スタック領域 256 B (`--stack-first` で先頭に置く)
  - 定数 16 B (隅・X・C の表)
  - 静的変数 `Ram` 構造体 936 B (盤面・棋譜・探索スタック)

  ヒープ (アロケーター) は使いません。

wasm のメモリは仕様上 64KB 単位で確保されますが、コアが触るのは先頭 2KB だけです。このことは次の方法で確かめています。

1. **探索は再帰しない**: αβ探索は `Ram::st` (32 B × 26 段) を明示的なスタックとして使うループで書いています。wasm のローカル変数や呼び出しフレームといった「線形メモリの外」に、探索の深さに比例するデータを置きません。
2. **番兵で確認する**: `tools/test.mjs` は 2048 バイト目以降に番兵 (0xA5) を書きます。数百局を打たせたあとも、番兵が 1 バイトも変わっていないことを確かめます。
3. **スタック使用量を測る**: スタック領域にも番兵を書いて最大使用量を測ります (現状 0 B)。スタックは先頭にあるので、仮にあふれてもアドレス 0 を下回ってトラップし、ほかのデータを黙って壊すことはありません。

### メモリマップ

```
0x0000 ┬ スタック (256 B, 下向きに伸びる)
0x0100 ┼ 定数 CORNER_SET (16 B)
0x0110 ┼ Ram 構造体 (936 B)
       │   black, white : u64      盤面 (ビットボード)
       │   rng          : u32      乱数 (xorshift32)
       │   nodes, limit : u32      探索ノード数と上限
       │   score, side, passed, hlen, exact, root_move, hint, abort
       │   hist[60]     : u8       棋譜 (着手のみ。パスは再生時に補う)
       │   st[26]       : Frame    探索スタック (32 B/段)
0x04B8 ┼ (整列のための余り 8 B)
0x04C0 ┴ __heap_base = 1216 (ここから先は使わない)
```

## 遊ぶ

GitHub Pages で公開したページを開いてください。ローカルで試すときは、次のコマンドで HTTP サーバーを起動します。wasm は `file://` からは読み込めません。

```powershell
node tools/serve.mjs
```

起動したら http://localhost:8016/ を開きます。

- 黒・白それぞれ「人間」か「CPU Lv0〜6」を選べます (Lv0 はランダム)。
- CPU の思考は Web Worker (`ai-worker.js`) で動くので、考え中も画面は固まりません。

## CPU の強さ

| Lv | 中盤の先読み (最大) | 完全読みを始める空きマス数 | 探索ノード数の上限 |
|---:|---:|---:|---:|
| 0 | ランダム | — | — |
| 1 | 1 手 | 8 | 65,536 |
| 2 | 3 手 | 10 | 131,072 |
| 3 | 4 手 | 12 | 262,144 |
| 4 | 6 手 | 14 | 524,288 |
| 5 | 7 手 | 16 | 1,048,576 |
| 6 | 9 手 | 18 | 2,097,152 |

- 中盤は反復深化で探索します。ノード数が上限を超えたら、最後に読み切った深さの手を使います。思考時間は Lv6 でも 1 手あたり最大 2 秒弱です (Node での実測)。
- 完全読みが上限内に終わらないときは、中盤の探索に切り替えます。
- 評価関数は 3 つの要素で計算します。
  - 着手可能数の差
  - 開放度 (空きマスに接する石の数)
  - 隅の確保と、隅が空いている場合の X・C 打ちの減点
- ルートで評価が同じ手が複数あるときは、乱数で選びます。

## コアの API

wasm がエクスポートする関数です。引数と返り値はすべて i32 です。マス番号は `行 * 8 + 列` (a1 = 0, h1 = 7, a8 = 56, h8 = 63) で数えます。

| 関数 | 説明 |
|---|---|
| `rv_reset()` | 初期局面に戻す (黒番) |
| `rv_seed(s)` | 乱数の種を設定する |
| `rv_cell(i)` | マス i の状態: 0 = 空, 1 = 黒, 2 = 白 |
| `rv_turn()` | 手番: 1 = 黒, 2 = 白, 0 = 終局 |
| `rv_legal(i)` | 手番側がマス i に打てるなら 1 |
| `rv_play(i)` | マス i に打つ。返り値は返した石の数 (不正な手なら 0)。打つ手がない側は自動でパスする |
| `rv_passed()` | 直前の `rv_play` のあと相手がパスになったなら 1 |
| `rv_undo()` | 1 手戻す (初期局面から棋譜を再生し直す) |
| `rv_count(c)` | 色 c の石の数 |
| `rv_hist_len()` / `rv_hist(i)` | 棋譜の長さ / i 手目のマス |
| `rv_ai(level)` | CPU が選ぶ手 (盤面は変えない)。打てる手がなければ -1 |
| `rv_ai_score()` | 直前の `rv_ai` の評価値。手番側から見た値で、完全読みなら最終石差 |
| `rv_ai_exact()` | 直前の `rv_ai` が完全読みだったなら 1 |
| `rv_ai_nodes()` | 直前の `rv_ai` の探索ノード数 |
| `rv_ram_addr()` / `rv_ram_size()` | `Ram` 構造体の位置と大きさ (検証用) |

最小の使い方は次のとおりです (Node)。

```js
const { instance } = await WebAssembly.instantiate(fs.readFileSync("docs/reversi.wasm"), {});
const r = instance.exports;
r.rv_reset();
r.rv_play(37);                 // 黒 f5
r.rv_play(r.rv_ai(3));         // 白は Lv3 の CPU
```

## ビルドとテスト

Rust (stable) と、`wasm32-wasip1` ターゲット、Node.js 18 以降が必要です。`wasm32-wasip1` を使うのは、手元にすでにあるターゲットだからです。`no_std` でビルドするので WASI の import は生成されません。

```powershell
cd core; cargo test --release; cd ..
```

ネイティブでのテストです。次の 4 つを確かめます。

- perft (深さ 1〜9)
- 完全読みと素朴な minimax の一致
- 1手戻す
- 構造体サイズ

```powershell
node tools/build.mjs
```

wasm をビルドして `docs/reversi.wasm` へコピーします。

```powershell
node tools/test.mjs
```

出荷する wasm そのものを検証します (約 2 分)。

- 本体サイズと import なし
- `__heap_base` ≤ 2048
- 2048 バイト以降に書き込みがないこと (番兵)
- JS の参照実装とのルール照合 (ランダム 300 局)
- 各レベルの強さと思考時間
- 完全読みの予測と実際の結果の一致

## GitHub Pages で公開する

1. このフォルダを GitHub のリポジトリとして push します。
2. リポジトリの Settings → Pages で、Source に「Deploy from a branch」を選びます。Branch は `main`、フォルダは `/docs` にします。

`docs/` には、ビルド済みの `reversi.wasm` もコミットしてあります。そのため Pages 側でのビルドは要りません。パスはすべて相対パスなので、`https://<user>.github.io/<repo>/` の配下でも動きます。`.nojekyll` も置いてあります。

## フォルダ構成

```
core/                 コアモデル (Rust no_std)
  src/lib.rs          ルール・探索・wasm への公開関数・ネイティブテスト
  .cargo/config.toml  リンカー設定 (スタックを先頭に 256 B)
docs/                 GitHub Pages で公開するフォルダ
  reversi.wasm        コア本体 (ビルド成果物)
  index.html          GUI
  style.css
  gui.js              表示と入力
  ai-worker.js        CPU 思考用の Worker
  .nojekyll
tools/
  build.mjs           ビルドしてコピー
  test.mjs            wasm 本体の検証
  serve.mjs           ローカル確認用の静的サーバー
```
