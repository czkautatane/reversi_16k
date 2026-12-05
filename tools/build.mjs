// コアを wasm にビルドし、docs/reversi.wasm へコピーしてサイズを表示する。
// 使い方: node tools/build.mjs
import { execSync } from "node:child_process";
import { copyFileSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
execSync("cargo build --release --target wasm32-wasip1", { cwd: join(root, "core"), stdio: "inherit" });
const src = join(root, "core/target/wasm32-wasip1/release/reversi16k.wasm");
const dst = join(root, "docs/reversi.wasm");
copyFileSync(src, dst);
console.log(`docs/reversi.wasm: ${statSync(dst).size} bytes (上限 16384)`);
