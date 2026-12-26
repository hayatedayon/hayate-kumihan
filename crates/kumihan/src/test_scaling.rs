//! 時間のテスト用の道具。入力の大きさを 4 倍にしたときの時間の比を測り、2 乗に増えていないことを確かめる。
//!
//! 決まった秒数を上限にすると、CI のマシンが遅いだけで落ちる。
//! 確かめたいのは「入力が 4 倍になっても、時間が 16 倍に近づかない」ことなので、同じマシンで続けて測った 2 つの時間の比を使う。
//!
//! 比べる 2 つは、同じくらいの長さにわたって測る。CPU の数より多いスレッドが動いているマシンでは、
//! スレッドは順番待ちをしながら進むので、経った時間は CPU を使った時間より長くなる。
//! 短い測定は順番が回ってきた間に終わることがあるが、長い測定は必ず待ちを含む。
//! そのため短い方と長い方を 1 回ずつ測ると、いちばん短い時間どうしでも、長い方だけが 2 倍ほどに延びて、線形の処理が落ちた。
//! 小さい方は何回か続けて測り、その平均を 1 回の時間にする。
//!
//! 長さをそろえても、混み方が 2 つの測定の間に変われば比はぶれる。
//! そこで Linux と Android では、経った時間の代わりに、測るスレッドが CPU を使った時間を測る（[`Stopwatch`]）。
//! CPU 時間は順番待ちを含まないが、ほかのスレッドに渡した仕事も含まないので、測る処理は呼び出し元のスレッドで動くものにする。
//! ほかの OS では経った時間を測る。
//! `src/lib.rs` の単体テストと `tests/common` の統合テストが同じファイルを読み込む。

// 単体テストと統合テストで、使う関数が違う。
#![allow(dead_code)]

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// 時間を測るテストが同時に走ると、お互いの邪魔になって比がぶれるので、1 つずつ走らせる。
/// ほかのテストは並列で動いているので、邪魔を完全には避けられない。残るぶれは、測り直しで受ける。
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    // 別のテストが落ちて鍵が毒されていても、測るのには関係がない。
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// 測る区間の時計。[`Stopwatch::start`] から [`Stopwatch::elapsed`] までの、呼び出し元のスレッドの CPU 時間を返す。
/// CPU 時間が分からないときは、経った時間を返す。
pub struct Stopwatch {
    cpu: Option<Duration>,
    wall: Instant,
}

impl Stopwatch {
    pub fn start() -> Self {
        Self {
            cpu: thread_cpu_time(),
            wall: Instant::now(),
        }
    }

    pub fn elapsed(&self) -> Duration {
        let now = thread_cpu_time();
        measured(self.cpu.zip(now), self.wall.elapsed())
    }
}

/// 区間の始めと終わりの CPU 時間と、経った時間から、区間の時間を決める。
///
/// 始めと終わりの片方でも CPU 時間が分からなければ（`cpu` が `None`）、経った時間にする。
/// 経った時間が [`SHORTEST`] 以上あるのに CPU 時間が少しも進んでいないときは、
/// 値は返るが進まない環境とみなして、経った時間にする。
pub fn measured(cpu: Option<(Duration, Duration)>, wall: Duration) -> Duration {
    match cpu {
        Some((start, now)) if now > start || wall < SHORTEST => now.saturating_sub(start),
        _ => wall,
    }
}

/// 呼び出し元のスレッドが CPU を使った時間。分からなければ `None`。
fn thread_cpu_time() -> Option<Duration> {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return None;
    }
    // カーネルがこの値を進めるのは、タイマーの割り込みやスレッドの切り替えのときなので、先に切り替えの機会を作る。
    std::thread::yield_now();
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    // 初めの欄が CPU を使った時間（ナノ秒）。記録を取らないカーネルは 0 を返す。
    let nanos: u64 = stat.split_whitespace().next()?.parse().ok()?;
    (nanos > 0).then(|| Duration::from_nanos(nanos))
}

/// 測る大きさの比。大きい方は、小さい方の何倍か。
pub const SIZE_FACTOR: usize = 4;

/// 大きい方の時間が、小さい方の時間の何倍まで許すか。
/// 線形なら 4 倍、2 乗なら 16 倍で、その間の幾何平均（8）に置く。
/// 大きさの比を 2 倍にして上限を 3 倍にしていたときは、線形の処理でも比が 3 を超えて、CI で落ちることがあった。
/// 手元のデバッグビルドで 1 つずつ測ると、1 字あたりの時間は大きさによって段になって変わり、
/// 閉じない `《` の行では、行が 300KB から 600KB になるところで 136ns から 86ns に下がり、
/// 閉じない `［＃` の行では、1.2MB から 2.4MB になるところで 147ns から 174ns に上がった。
/// メモリの確保のしかたが、大きさで変わるためと思われる。段がどの大きさにあるかはマシンで違い、2 倍の比では 1 つの段で 1.3〜1.6 倍ずれる。
/// 4 倍に広げると、1 つの段のずれを足しても上限に届かず、2 乗との間も同じだけ広く取れる。
pub const MAX_RATIO: f64 = 8.0;

/// 時間を比べる側（大きい方）の最小がこれより短いと、比がタイマーのぶれで決まるので、確かめられない。
const SHORTEST: Duration = Duration::from_millis(1);

/// 測定が短すぎて比を確かめられなければ落とす。通すと、何も確かめないまま通ってしまう。
fn require_measurable(label: &str, time: Duration) {
    assert!(
        time >= SHORTEST,
        "{label}: 測定が短すぎて確かめられない（{time:?}）"
    );
}

/// 測定が短すぎるときに、大きさ（[`assert_not_quadratic`]）やまとめて呼ぶ回数（[`assert_within_factor`]）を 1 度に何倍にするか。
const GROWTH: usize = 4;

/// [`GROWTH`] 倍にする回数の上限。上限の 64 倍でも [`SHORTEST`] に届かなければ、
/// 通すと何も確かめないことになるので、[`require_measurable`] で落とす。
/// そうなったテストは、呼ぶ側の大きさを上げる。
const MAX_GROWTHS: u32 = 3;

/// これだけ長い測定は、超えたときの測り直しを [`LONG_ROUNDS`] 回でやめる。
/// 2 乗の処理が遅い環境で何度も測り直して、何分もかかるのを避ける。
const LONG_ENOUGH: Duration = Duration::from_secs(10);

/// [`LONG_ENOUGH`] を超える測定でも、ここまでは測る。混んだマシンでは 1 回だけ 3 倍に延びることがあるので、
/// 1 回の測定では落とさない。
const LONG_ROUNDS: usize = 3;

/// 比が上限を超えたとき、最低でもこの回数は測り直す（1 回ごとに、比べる 2 つを両方とも測り足す）。
/// 混んだマシンでは、CPU 時間でも同じ仕事が 3 倍近くに延びる回があり、延びは数秒続くことがある。
const MIN_ROUNDS: usize = 10;

/// 測り直しに使う量の目安（測った時間の合計）。短い測定は何度でも測り直せるので、これを使い切るまで続ける。
/// 経った時間で決めないのは、混んだマシンほど 1 回が長く経ち、測り直したいときに測り直せなくなるため。
const BUDGET: Duration = Duration::from_secs(20);

/// これだけ経ったら、回数が足りなくても測り直しをやめる。測った時間が進まないほど混んだときのための打ち切り。
const GIVE_UP: Duration = Duration::from_secs(180);

/// 比がこれ以上のときは、上限未満でも [`CLOSE_ROUNDS`] 回は測ってから通す。
/// 1 回の比は 2 倍を超えてぶれるので、小さい方がたまたま遅い回は、2 乗の処理の比も上限を下回る。
const CLOSE_RATIO: f64 = 5.5;

/// [`CLOSE_RATIO`] 以上の比を通すまでに測る回数。
const CLOSE_ROUNDS: usize = 3;

/// 測り直す回数の上限。
const MAX_ROUNDS: usize = 30;

/// 物差しを続けて測る回数の上限。
const MAX_REPEATS: u32 = 64;

/// 測り直しを続けるか。`measured` は測った時間の合計、`elapsed` は測り始めてから経った時間、
/// `longest` は大きい方の最小の時間。
pub fn keep_measuring(
    round: usize,
    measured: Duration,
    elapsed: Duration,
    longest: Duration,
) -> bool {
    round < MAX_ROUNDS
        && (longest < LONG_ENOUGH || round < LONG_ROUNDS)
        && elapsed < GIVE_UP
        && (round < MIN_ROUNDS || measured < BUDGET)
}

/// 1 回が短すぎると、タイマーや割り込みのぶれが比に大きく出る。
/// `once` を `times` 回続けて動かし、かかった時間の合計を返す。
/// 入力の大きさを変えず、小さい方の 1 回の測定が手元のデバッグビルドで 100 ミリ秒ほどになる回数を選ぶ。
/// 大きさを上げると、2 乗の処理では直す前のコードの時間が回数でなく大きさの 2 乗で増え、確かめるのに何時間もかかる。
pub fn repeat_timed(times: usize, mut once: impl FnMut() -> Duration) -> Duration {
    (0..times).map(|_| once()).sum()
}

/// `run(n)` は大きさ `n` の入力を作り、確かめたい処理だけにかかった時間を返す。
///
/// 小さい方（`n`）を [`SIZE_FACTOR`] 回続けて測った平均と、大きい方（`SIZE_FACTOR * n`）の 1 回を測る。
/// 線形なら、2 つの測定は同じ長さになり、ほかの処理の邪魔を同じだけ受ける。
/// これを繰り返して、それまでのいちばん短い時間どうしの比を取り、
/// [`MAX_RATIO`] 未満になればそこで終える（[`CLOSE_RATIO`] 以上なら、[`CLOSE_ROUNDS`] 回測ってから）。
/// 超えたままなら、[`keep_measuring`] が止めるまで測り足し、それでも超えていれば落とす。
/// ほかの処理に邪魔されると時間は延びるだけなので、最小値が真の時間にいちばん近い。
/// 2 乗の処理なら、測り直しても比は下がらず、毎回 16 倍に近づく。
///
/// `n` は、確かめる処理の 2 乗の部分が、線形の部分と同じ程度に効く大きさにする。
/// 小さいと、2 乗の処理でも比が 4 倍に近く、見分けられない。
/// また、小さい方の時間が数十ミリ秒以上になる大きさにする。短すぎると、比がタイマーや起動の手間でぶれる。
///
/// 大きい方が [`SHORTEST`] に届かないとき（最適化したビルドや速いマシン）は、`n` を [`GROWTH`] 倍にして、初めから測り直す。
/// 増やすのは [`MAX_GROWTHS`] 回まで。
pub fn assert_not_quadratic(label: &str, n: usize, mut run: impl FnMut(usize) -> Duration) {
    let _serial = one_at_a_time();
    let mut small = Duration::MAX;
    let mut large = Duration::MAX;
    let started = Instant::now();
    let mut measured = Duration::ZERO;
    let mut round = 0;
    let (mut n, mut growths) = (n, 0);
    loop {
        let a: Duration = (0..SIZE_FACTOR).map(|_| run(n)).sum();
        let b = run(SIZE_FACTOR * n);
        // 短い測定の比はタイマーのぶれで決まるので、通すにも落とすにも使わない。
        if b < SHORTEST && growths < MAX_GROWTHS {
            (n, growths) = (n * GROWTH, growths + 1);
            (small, large, round) = (Duration::MAX, Duration::MAX, 0);
            continue;
        }
        measured += a + b;
        (small, large, round) = (small.min(a / SIZE_FACTOR as u32), large.min(b), round + 1);
        let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
        let again = keep_measuring(round, measured, started.elapsed(), large);
        if ratio < MAX_RATIO && (ratio < CLOSE_RATIO || round >= CLOSE_ROUNDS || !again) {
            require_measurable(label, large);
            eprintln!(
                "{label}: n={n} {small:?}, n={} {large:?}, 比 {ratio:.2}（{round} 回目）",
                SIZE_FACTOR * n
            );
            return;
        }
        if !again {
            panic!(
                "{label}: n={n} が {small:?}、n={} が {large:?} で、比 {ratio:.2} になった（{round} 回測った）。\
                 大きさを {SIZE_FACTOR} 倍にすると時間が {MAX_RATIO} 倍以上になり、2 乗に近い増え方をしている",
                SIZE_FACTOR * n
            );
        }
    }
}

/// 確かめたい処理 `target` の時間が、同じ大きさの入力を平らにした処理 `baseline` の時間の `max_factor` 倍未満であることを確かめる。
///
/// 入力の大きさを変えても比が変わらない遅さ（入れ子の深さで経路を写す、などの大きな係数）は、大きさの比では見えない。
/// その場合は、同じマシンで測った平らな入力を物差しにする。
/// 物差しの方は、測った時間の合計が `target` の 1 回に届くまで続けて測り（[`MAX_REPEATS`] 回まで）、その平均を 1 回の時間にする。
/// 2 つを同じくらいの長さにわたって測るためで、理由はこのファイルの先頭に書いた。
/// [`assert_not_quadratic`] と同じく、最小の時間どうしの比を取り、超えていたら同じ上限まで測り足す。
///
/// `target` が [`SHORTEST`] に届かないときは、2 つとも [`GROWTH`] 倍の回数をまとめて呼んで、初めから測り直す
/// （入力の大きさは受け取らないので、回数を増やす）。増やすのは [`MAX_GROWTHS`] 回まで。
/// まとめて呼ぶと、表示する時間はその回数分の合計になる。
pub fn assert_within_factor(
    label: &str,
    max_factor: f64,
    mut target: impl FnMut() -> Duration,
    mut baseline: impl FnMut() -> Duration,
) {
    let _serial = one_at_a_time();
    let mut slow = Duration::MAX;
    let mut base = Duration::MAX;
    let started = Instant::now();
    let mut measured = Duration::ZERO;
    let mut round = 0;
    let (mut calls, mut growths) = (1, 0);
    loop {
        let a = repeat_timed(calls, &mut target);
        if a < SHORTEST && growths < MAX_GROWTHS {
            (calls, growths) = (calls * GROWTH, growths + 1);
            (slow, base, round) = (Duration::MAX, Duration::MAX, 0);
            continue;
        }
        let (mut total, mut repeats) = (repeat_timed(calls, &mut baseline), 1);
        while total < a && repeats < MAX_REPEATS {
            total += repeat_timed(calls, &mut baseline);
            repeats += 1;
        }
        measured += a + total;
        (slow, base, round) = (slow.min(a), base.min(total / repeats), round + 1);
        let ratio = slow.as_secs_f64() / base.as_secs_f64().max(1e-9);
        if ratio < max_factor {
            require_measurable(label, slow);
            eprintln!("{label}: {slow:?} と {base:?}, 比 {ratio:.1}（{round} 回目）");
            return;
        }
        if !keep_measuring(round, measured, started.elapsed(), slow) {
            panic!(
                "{label}: {slow:?} と {base:?} で、比 {ratio:.1} になった（{round} 回測った）。平らな入力の {max_factor} 倍以上かかっている"
            );
        }
    }
}
