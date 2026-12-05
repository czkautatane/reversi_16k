//! reversi16k — 本体 16KB・RAM 2KB に収めたリバーシのコアモデル。
//!
//! - 盤面はビットボード (u64 × 2)。マス番号は `行 * 8 + 列` (a1 = 0, h8 = 63)。
//! - 状態はすべて静的領域の [`Ram`] 1 個に置く。ヒープは使わない。
//! - 探索 (αβ法) は再帰を使わず、[`Ram::st`] を明示的なスタックとして使う。
//!   そのため探索の深さに比例するメモリもすべて線形メモリの 2KB 内に収まる。
//! - GUI とのやりとりは i32 だけの関数 (`extern "C"`) で行う。
#![cfg_attr(not(test), no_std)]

/// 探索スタックの段数 (= 最大探索ply)。
pub const MAXPLY: usize = 26;
/// 終局判定用の大きな値 (評価値はこれより小さく収まる)。
const WIN: i32 = 10000;
const INF: i32 = 30000;
/// 着手なし (パス) を表す値。
const PASS: u8 = 64;
const NONE: u8 = 255;

const CORNERS: u64 = 0x8100_0000_0000_0081;
const XSQ: u64 = 0x0042_0000_0000_4200;
const CSQ: u64 = 0x4281_0000_0000_8142;
/// 隅・X・C の組 (隅, X, C, C)。
const CORNER_SET: [u8; 16] = [0, 9, 1, 8, 7, 14, 6, 15, 56, 49, 57, 48, 63, 54, 62, 55];

/// 探索スタック 1 段分 (32 バイト)。
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Frame {
    /// 手番側の石
    p: u64,
    /// 相手側の石
    o: u64,
    /// まだ試していない合法手
    mv: u64,
    alpha: i16,
    beta: i16,
    best: i16,
    /// いま子ノードに渡している手
    cur: u8,
    /// このノードを初めて訪れたときの処理が済んだか
    seen: u8,
}

const FRAME0: Frame = Frame { p: 0, o: 0, mv: 0, alpha: 0, beta: 0, best: 0, cur: 0, seen: 0 };

/// RAM 全体。wasm の線形メモリ上ではこの構造体とスタック領域だけが書き換わる。
#[repr(C)]
pub struct Ram {
    black: u64,
    white: u64,
    /// 乱数 (xorshift32) の状態
    rng: u32,
    /// 直前の AI 探索のノード数
    nodes: u32,
    /// 探索ノード数の上限 (超えたら探索を打ち切る)
    limit: u32,
    /// 直前の AI 探索の評価値
    score: i16,
    /// 手番 1 = 黒, 2 = 白, 0 = 終局
    side: u8,
    /// 直前の play で相手がパスしたか
    passed: u8,
    /// 棋譜の長さ
    hlen: u8,
    /// 直前の AI 探索が終盤完全読みだったか
    exact: u8,
    /// 探索中のルートの最善手
    root_move: u8,
    /// ルートで最初に試す手 (反復深化で前の深さの最善手)
    hint: u8,
    /// 探索を打ち切ったか
    abort: u8,
    _pad: [u8; 3],
    /// 棋譜 (着手のみ。パスは再生時に自動で補う)
    hist: [u8; 60],
    /// 探索スタック
    st: [Frame; MAXPLY],
}

impl Ram {
    pub const fn new() -> Ram {
        Ram {
            black: 0,
            white: 0,
            rng: 0x2545_F491,
            nodes: 0,
            limit: u32::MAX,
            score: 0,
            side: 0,
            passed: 0,
            hlen: 0,
            exact: 0,
            root_move: NONE,
            hint: NONE,
            abort: 0,
            _pad: [0; 3],
            hist: [0; 60],
            st: [FRAME0; MAXPLY],
        }
    }
}

// ---------------------------------------------------------------- 盤面の基本演算

#[inline(always)]
fn pc(x: u64) -> i32 {
    x.count_ones() as i32
}

/// 方向 d (0..8) へ 1 マスずらす。盤外へはみ出したビットは消す。
#[inline(always)]
fn step(x: u64, d: u32) -> u64 {
    const L: u64 = 0xFEFE_FEFE_FEFE_FEFE; // 列 0 を消す
    const R: u64 = 0x7F7F_7F7F_7F7F_7F7F; // 列 7 を消す
    match d {
        0 => (x << 1) & L,
        1 => (x >> 1) & R,
        2 => x << 8,
        3 => x >> 8,
        4 => (x << 9) & L,
        5 => (x >> 9) & R,
        6 => (x << 7) & R,
        _ => (x >> 7) & L,
    }
}

/// p の合法手 (ビット集合)。
pub fn moves(p: u64, o: u64) -> u64 {
    let e = !(p | o);
    let mut m = 0;
    for d in 0..8 {
        let mut t = step(p, d) & o;
        for _ in 0..5 {
            t |= step(t, d) & o;
        }
        m |= step(t, d) & e;
    }
    m
}

/// p が sq に打ったときに返る石。
pub fn flips(p: u64, o: u64, sq: u32) -> u64 {
    let b = 1u64 << sq;
    let mut f = 0;
    for d in 0..8 {
        let mut t = 0;
        let mut x = step(b, d);
        while x & o != 0 {
            t |= x;
            x = step(x, d);
        }
        if x & p != 0 {
            f |= t;
        }
    }
    f
}

/// 終局時の石差 (空きマスは勝った側に加える)。
fn final_diff(p: u64, o: u64) -> i32 {
    let d = pc(p) - pc(o);
    let e = 64 - pc(p | o);
    if d > 0 {
        d + e
    } else if d < 0 {
        d - e
    } else {
        0
    }
}

/// 中盤の静的評価 (手番側から見た値)。mp は手番側の合法手。
fn eval(p: u64, o: u64, mp: u64) -> i32 {
    let mut s = (pc(mp) - pc(moves(o, p))) * 10;
    // 開放度: 空きマスに接している石は少ないほうがよい
    let e = !(p | o);
    let mut nb = 0;
    for d in 0..8 {
        nb |= step(e, d);
    }
    s -= (pc(p & nb) - pc(o & nb)) * 3;
    // 隅と、隅が空いているときの X・C
    let mut k = 0;
    while k < 16 {
        let c = 1u64 << CORNER_SET[k];
        if (p | o) & c != 0 {
            s += if p & c != 0 { 40 } else { -40 };
        } else {
            let x = 1u64 << CORNER_SET[k + 1];
            let cc = (1u64 << CORNER_SET[k + 2]) | (1u64 << CORNER_SET[k + 3]);
            s -= 25 * (pc(p & x) - pc(o & x)) + 8 * (pc(p & cc) - pc(o & cc));
        }
        k += 4;
    }
    s
}

// ---------------------------------------------------------------- 乱数

fn rand(r: &mut Ram) -> u32 {
    let mut x = r.rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    r.rng = x;
    x
}

// ---------------------------------------------------------------- 探索

/// 次に試す手を選ぶ。
/// smart のときは「相手の合法手が少なくなる手」を優先する (速さ優先順)。
/// jitter のときは同点の並びを乱数で崩す (ルートで使い、同じ評価の手から無作為に選ぶ)。
fn pick(r: &mut Ram, p: u64, o: u64, mv: u64, smart: bool, jitter: bool) -> u32 {
    if !smart {
        let t = mv & CORNERS;
        if t != 0 {
            return t.trailing_zeros();
        }
        let t = mv & !(XSQ | CSQ);
        if t != 0 {
            return t.trailing_zeros();
        }
        let t = mv & CSQ;
        if t != 0 {
            return t.trailing_zeros();
        }
        return mv.trailing_zeros();
    }
    let mut best = 0;
    let mut bk = i32::MAX;
    let mut t = mv;
    while t != 0 {
        let sq = t.trailing_zeros();
        t &= t - 1;
        let b = 1u64 << sq;
        let f = flips(p, o, sq);
        let mut k = pc(moves(o & !f, p | f | b)) * 16;
        if b & CORNERS != 0 {
            k -= 64;
        } else if b & XSQ != 0 {
            k += 64;
        }
        if jitter {
            k += (rand(r) & 15) as i32;
        }
        if k < bk {
            bk = k;
            best = sq;
        }
    }
    best
}

fn push(r: &mut Ram, ply: usize, p: u64, o: u64, alpha: i32, beta: i32) {
    r.nodes = r.nodes.wrapping_add(1);
    if r.nodes > r.limit {
        r.abort = 1;
    }
    r.st[ply] = Frame {
        p,
        o,
        mv: moves(p, o),
        alpha: alpha as i16,
        beta: beta as i16,
        best: -INF as i16,
        cur: NONE,
        seen: 0,
    };
}

/// 非再帰の αβ探索 (fail-soft negamax)。
/// exact のときは終局まで読み、石差を返す。そうでなければ depth 手先を評価関数で評価する。
/// 返り値は手番側から見た値。ルートの最善手は `r.root_move` に入る。
/// ノード数が `r.limit` を超えたら `r.abort` を立ててすぐ戻る (再帰しないので巻き戻し不要)。
pub fn search(r: &mut Ram, p: u64, o: u64, depth: usize, exact: bool) -> i32 {
    r.root_move = NONE;
    r.abort = 0;
    push(r, 0, p, o, -INF, INF);
    let mut ply = 0usize;
    loop {
        let f = r.st[ply];
        let mut v = 0;
        let mut done = false;
        if f.seen == 0 {
            r.st[ply].seen = 1;
            if f.mv == 0 && moves(f.o, f.p) == 0 {
                // 終局
                let d = final_diff(f.p, f.o);
                v = if exact {
                    d
                } else if d > 0 {
                    WIN + d
                } else if d < 0 {
                    d - WIN
                } else {
                    0
                };
                done = true;
            } else if ply >= depth || ply + 1 >= MAXPLY {
                v = if exact { pc(f.p) - pc(f.o) } else { eval(f.p, f.o, f.mv) };
                done = true;
            } else if f.mv == 0 {
                // パス: 手番だけ入れ替えた子ノードを 1 つ読む
                r.st[ply].cur = PASS;
                ply += 1;
                push(r, ply, f.o, f.p, -(f.beta as i32), -(f.alpha as i32));
                continue;
            }
        }
        if !done {
            if f.mv == 0 || f.alpha >= f.beta {
                v = f.best as i32;
            } else {
                let empties = 64 - pc(f.p | f.o);
                let smart = if exact { empties > 6 } else { depth - ply >= 2 };
                let h = r.hint as u32;
                let m = if ply == 0 && f.best == -INF as i16 && h < 64 && f.mv >> h & 1 != 0 {
                    h
                } else {
                    pick(r, f.p, f.o, f.mv, smart, ply == 0)
                };
                let b = 1u64 << m;
                let fl = flips(f.p, f.o, m);
                let g = &mut r.st[ply];
                g.mv &= !b;
                g.cur = m as u8;
                ply += 1;
                push(r, ply, f.o & !fl, f.p | fl | b, -(f.beta as i32), -(f.alpha as i32));
                if r.abort != 0 {
                    return 0;
                }
                continue;
            }
        }
        // 親ノードへ値を返す
        if ply == 0 {
            return v;
        }
        ply -= 1;
        let s = -v;
        let g = &mut r.st[ply];
        if s > g.best as i32 {
            g.best = s as i16;
            if ply == 0 {
                r.root_move = g.cur;
            }
        }
        if s > g.alpha as i32 {
            g.alpha = s as i16;
        }
    }
}

// ---------------------------------------------------------------- 対局の状態

/// (手番側, 相手側) の石。
fn po(r: &Ram) -> (u64, u64) {
    if r.side == 2 {
        (r.white, r.black)
    } else {
        (r.black, r.white)
    }
}

fn set_po(r: &mut Ram, p: u64, o: u64) {
    if r.side == 2 {
        r.white = p;
        r.black = o;
    } else {
        r.black = p;
        r.white = o;
    }
}

fn reset_board(r: &mut Ram) {
    r.black = 0x0000_0008_1000_0000; // e4, d5
    r.white = 0x0000_0010_0800_0000; // d4, e5
    r.side = 1;
    r.passed = 0;
}

pub fn reset(r: &mut Ram) {
    reset_board(r);
    r.hlen = 0;
}

/// 盤面だけ進める (棋譜には書かない)。返り値は返した石の数、不正なら 0。
fn apply(r: &mut Ram, sq: u32) -> i32 {
    if r.side == 0 || sq >= 64 {
        return 0;
    }
    let (p, o) = po(r);
    let b = 1u64 << sq;
    if moves(p, o) & b == 0 {
        return 0;
    }
    let f = flips(p, o, sq);
    set_po(r, p | f | b, o & !f);
    r.side ^= 3;
    r.passed = 0;
    let (p, o) = po(r);
    if moves(p, o) == 0 {
        if moves(o, p) == 0 {
            r.side = 0;
        } else {
            r.side ^= 3;
            r.passed = 1;
        }
    }
    pc(f)
}

pub fn play(r: &mut Ram, sq: u32) -> i32 {
    let n = apply(r, sq);
    if n > 0 && (r.hlen as usize) < r.hist.len() {
        r.hist[r.hlen as usize] = sq as u8;
        r.hlen += 1;
    }
    n
}

/// 最後の 1 手を取り消す (初期局面から棋譜を再生し直す)。
pub fn undo(r: &mut Ram) -> i32 {
    if r.hlen == 0 {
        return 0;
    }
    r.hlen -= 1;
    reset_board(r);
    for i in 0..r.hlen as usize {
        apply(r, r.hist[i] as u32);
    }
    1
}

/// AI の着手を決める (盤面は変えない)。打てる手がなければ -1。
/// level 0 = ランダム、1〜6 = 強さ (先読みの深さと終盤完全読みの空きマス数が増える)。
pub fn ai(r: &mut Ram, level: i32) -> i32 {
    r.nodes = 0;
    r.score = 0;
    r.exact = 0;
    if r.side == 0 {
        return -1;
    }
    let (p, o) = po(r);
    let mv = moves(p, o);
    let n = pc(mv);
    if n == 0 {
        return -1;
    }
    if level <= 0 {
        let mut k = rand(r) % n as u32;
        let mut t = mv;
        while k > 0 {
            t &= t - 1;
            k -= 1;
        }
        return t.trailing_zeros() as i32;
    }
    let level = if level > 6 { 6 } else { level } as u32;
    // 探索ノード数の上限: level 1 で 6.5 万、1 上がるごとに 2 倍 (level 6 で約 210 万)
    r.limit = 1 << (level + 15);
    r.hint = NONE;
    let empties = 64 - pc(p | o);
    if empties <= 6 + level as i32 * 2 {
        // 終盤完全読み。上限内に読み切れなければ中盤探索に切り替える
        r.score = search(r, p, o, MAXPLY, true) as i16;
        if r.abort == 0 {
            r.exact = 1;
            return r.root_move as i32;
        }
    }
    // 中盤: 反復深化。上限を超えたら、最後に読み切った深さの手を使う
    let mut best = mv.trailing_zeros() as i32;
    r.nodes = 0;
    for depth in 1..=(level + (level >> 1)) as usize {
        let v = search(r, p, o, depth, false);
        if r.abort != 0 {
            break;
        }
        best = r.root_move as i32;
        r.hint = r.root_move;
        r.score = v as i16;
    }
    best
}

// ---------------------------------------------------------------- wasm への公開関数

#[cfg(not(test))]
mod ffi {
    use super::*;

    static mut RAM: Ram = Ram::new();

    #[inline(always)]
    fn ram() -> &'static mut Ram {
        // シングルスレッド (wasm) でしか使わない
        unsafe { &mut *core::ptr::addr_of_mut!(RAM) }
    }

    /// 対局を初期局面に戻す。
    #[no_mangle]
    pub extern "C" fn rv_reset() {
        reset(ram());
    }
    /// 乱数の種を設定する (0 は無視)。
    #[no_mangle]
    pub extern "C" fn rv_seed(s: i32) {
        if s != 0 {
            ram().rng = s as u32;
        }
    }
    /// マス i の状態: 0 = 空, 1 = 黒, 2 = 白。
    #[no_mangle]
    pub extern "C" fn rv_cell(i: i32) -> i32 {
        let r = ram();
        let b = 1u64 << (i & 63);
        if r.black & b != 0 {
            1
        } else if r.white & b != 0 {
            2
        } else {
            0
        }
    }
    /// 手番: 1 = 黒, 2 = 白, 0 = 終局。
    #[no_mangle]
    pub extern "C" fn rv_turn() -> i32 {
        ram().side as i32
    }
    /// 手番側がマス i に打てるなら 1。
    #[no_mangle]
    pub extern "C" fn rv_legal(i: i32) -> i32 {
        let r = ram();
        if r.side == 0 {
            return 0;
        }
        let (p, o) = po(r);
        ((moves(p, o) >> (i & 63)) & 1) as i32
    }
    /// マス i に打つ。返り値は返した石の数 (不正な手なら 0)。
    #[no_mangle]
    pub extern "C" fn rv_play(i: i32) -> i32 {
        play(ram(), i as u32)
    }
    /// 直前の rv_play のあと、相手がパスになったなら 1。
    #[no_mangle]
    pub extern "C" fn rv_passed() -> i32 {
        ram().passed as i32
    }
    /// 1 手戻す。戻せたら 1。
    #[no_mangle]
    pub extern "C" fn rv_undo() -> i32 {
        undo(ram())
    }
    /// 色 c (1 = 黒, 2 = 白) の石の数。
    #[no_mangle]
    pub extern "C" fn rv_count(c: i32) -> i32 {
        let r = ram();
        pc(if c == 2 { r.white } else { r.black })
    }
    /// 棋譜の長さ。
    #[no_mangle]
    pub extern "C" fn rv_hist_len() -> i32 {
        ram().hlen as i32
    }
    /// 棋譜の i 手目 (0 始まり) のマス。
    #[no_mangle]
    pub extern "C" fn rv_hist(i: i32) -> i32 {
        let r = ram();
        if (i as u32) < r.hlen as u32 {
            r.hist[i as usize] as i32
        } else {
            -1
        }
    }
    /// AI が選ぶ手 (盤面は変えない)。打てる手がなければ -1。
    #[no_mangle]
    pub extern "C" fn rv_ai(level: i32) -> i32 {
        ai(ram(), level)
    }
    /// 直前の rv_ai の評価値 (手番側から見た値。完全読みなら最終石差)。
    #[no_mangle]
    pub extern "C" fn rv_ai_score() -> i32 {
        ram().score as i32
    }
    /// 直前の rv_ai が終盤完全読みだったなら 1。
    #[no_mangle]
    pub extern "C" fn rv_ai_exact() -> i32 {
        ram().exact as i32
    }
    /// 直前の rv_ai の探索ノード数。
    #[no_mangle]
    pub extern "C" fn rv_ai_nodes() -> i32 {
        ram().nodes as i32
    }
    /// RAM 構造体の先頭アドレス (検証用)。
    #[no_mangle]
    pub extern "C" fn rv_ram_addr() -> i32 {
        core::ptr::addr_of!(RAM) as i32
    }
    /// RAM 構造体のバイト数 (検証用)。
    #[no_mangle]
    pub extern "C" fn rv_ram_size() -> i32 {
        core::mem::size_of::<Ram>() as i32
    }

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo) -> ! {
        #[cfg(target_arch = "wasm32")]
        core::arch::wasm32::unreachable();
        #[cfg(not(target_arch = "wasm32"))]
        loop {}
    }
}

// ---------------------------------------------------------------- テスト (ネイティブで実行)

#[cfg(test)]
mod tests {
    use super::*;

    fn perft(p: u64, o: u64, depth: u32, passed: bool) -> u64 {
        if depth == 0 {
            return 1;
        }
        let mv = moves(p, o);
        if mv == 0 {
            if passed {
                return 1; // 終局
            }
            return perft(o, p, depth - 1, true);
        }
        let mut n = 0;
        let mut t = mv;
        while t != 0 {
            let sq = t.trailing_zeros();
            t &= t - 1;
            let f = flips(p, o, sq);
            n += perft(o & !f, p | f | (1u64 << sq), depth - 1, false);
        }
        n
    }

    #[test]
    fn perft_from_start() {
        let mut r = Ram::new();
        reset(&mut r);
        let expect = [4u64, 12, 56, 244, 1396, 8200, 55092, 390216, 3005288];
        for (i, &e) in expect.iter().enumerate() {
            assert_eq!(perft(r.black, r.white, i as u32 + 1, false), e, "depth {}", i + 1);
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(core::mem::size_of::<Frame>(), 32);
        assert!(core::mem::size_of::<Ram>() <= 1024);
    }

    #[test]
    fn exact_matches_minimax() {
        // 終盤完全読みの値を素朴な再帰 minimax と比べる
        fn minimax(p: u64, o: u64, passed: bool) -> i32 {
            let mv = moves(p, o);
            if mv == 0 {
                if passed {
                    return final_diff(o, p) * -1;
                }
                return -minimax(o, p, true);
            }
            let mut best = -INF;
            let mut t = mv;
            while t != 0 {
                let sq = t.trailing_zeros();
                t &= t - 1;
                let f = flips(p, o, sq);
                let v = -minimax(o & !f, p | f | (1u64 << sq), false);
                if v > best {
                    best = v;
                }
            }
            best
        }
        let mut r = Ram::new();
        for g in 0..20 {
            reset(&mut r);
            r.rng = 12345 + g;
            // 空きマス 9 になるまでランダムに打つ
            while r.side != 0 && pc(r.black | r.white) < 55 {
                let m = ai(&mut r, 0);
                play(&mut r, m as u32);
            }
            if r.side == 0 {
                continue;
            }
            let (p, o) = po(&r);
            let v = search(&mut r, p, o, MAXPLY, true);
            assert_eq!(v, minimax(p, o, false), "game {}", g);
            // 返された最善手が本当に最善か
            let m = r.root_move as u32;
            let f = flips(p, o, m);
            assert_eq!(-minimax(o & !f, p | f | (1u64 << m), false), v);
        }
    }

    #[test]
    fn undo_replays() {
        let mut r = Ram::new();
        reset(&mut r);
        let mut boards = vec![(r.black, r.white, r.side)];
        while r.side != 0 {
            let m = ai(&mut r, 0);
            assert!(play(&mut r, m as u32) > 0);
            boards.push((r.black, r.white, r.side));
        }
        assert_eq!(pc(r.black | r.white) as usize, 4 + r.hlen as usize);
        while r.hlen > 0 {
            boards.pop();
            undo(&mut r);
            assert_eq!(*boards.last().unwrap(), (r.black, r.white, r.side));
        }
    }
}
