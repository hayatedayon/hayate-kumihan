//! 時間のテスト用の道具。入力の大きさを 4 倍にしたときの時間の比を測り、2 乗に増えていないことを確かめる。
//!
//! 決まった秒数を上限にすると、CI のマシンが遅いだけで落ちる。
//! 確かめたいのは「入力が 4 倍になっても、時間が 16 倍に近づかない」ことなので、同じマシンで続けて測った 2 つの時間の比を使う。
//! `src/lib.rs` の単体テストと `tests/common` の統合テストが同じファイルを読み込む。

// 単体テストと統合テストで、使う関数が違う。
#![allow(dead_code)]

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// 時間を測るテストが同時に走ると、お互いの邪魔になって比がぶれるので、1 つずつ走らせる。
/// ほかのテストは並列で動いているので、邪魔を完全には避けられない。残るぶれは、測り直しで受ける。
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    // 別のテストが落ちて鍵が毒されていても、測るのには関係がない。
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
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

/// これだけ長い測定は、ほかの処理に邪魔される割合が小さいので、超えていても測り直さずに落とす。
/// 2 乗の処理が遅い環境で何度も測り直して、何分もかかるのを避ける。
const LONG_ENOUGH: Duration = Duration::from_secs(10);

/// 比が上限を超えたとき、最低でもこの回数は測り直す（1 回ごとに、小さい方と大きい方を 1 回ずつ測り足す）。
const MIN_ROUNDS: usize = 3;

/// 測り直しに使う時間の目安。短い測定は何度でも測り直せるので、これを使い切るまで続ける。
const BUDGET: Duration = Duration::from_secs(15);

/// 測り直す回数の上限。
const MAX_ROUNDS: usize = 30;

/// 測り直しを続けるか。
fn keep_measuring(round: usize, spent: Duration, longest: Duration) -> bool {
    round < MAX_ROUNDS && longest < LONG_ENOUGH && (round < MIN_ROUNDS || spent < BUDGET)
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
/// 小さい方（`n`）と大きい方（`SIZE_FACTOR * n`）を 1 回ずつ測っては、それまでのいちばん短い時間どうしの比を取り、
/// [`MAX_RATIO`] 未満になればそこで終える。超えたままなら、測り直しの上限（回数と時間の目安）まで測り足し、それでも超えていれば落とす。
/// ほかの処理に邪魔されると時間は延びるだけなので、最小値が真の時間にいちばん近い。
/// 2 乗の処理なら、測り直しても比は下がらず、毎回 16 倍に近づく。
///
/// `n` は、確かめる処理の 2 乗の部分が、線形の部分と同じ程度に効く大きさにする。
/// 小さいと、2 乗の処理でも比が 4 倍に近く、見分けられない。
/// また、小さい方の時間が数十ミリ秒以上になる大きさにする。短すぎると、比がタイマーや起動の手間でぶれる。
pub fn assert_not_quadratic(label: &str, n: usize, mut run: impl FnMut(usize) -> Duration) {
    let _serial = one_at_a_time();
    let mut small = Duration::MAX;
    let mut large = Duration::MAX;
    let mut spent = Duration::ZERO;
    let mut round = 0;
    loop {
        let (a, b) = (run(n), run(SIZE_FACTOR * n));
        (small, large, spent, round) = (small.min(a), large.min(b), spent + a + b, round + 1);
        let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
        if ratio < MAX_RATIO {
            eprintln!(
                "{label}: n={n} {small:?}, n={} {large:?}, 比 {ratio:.2}（{round} 回目）",
                SIZE_FACTOR * n
            );
            return;
        }
        if !keep_measuring(round, spent, large) {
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
/// その場合は、同じマシンで測った平らな入力を物差しにする。測り方は [`assert_not_quadratic`] と同じで、
/// 最小の時間どうしの比を取り、超えていたら同じ上限まで測り足す。
pub fn assert_within_factor(
    label: &str,
    max_factor: f64,
    mut target: impl FnMut() -> Duration,
    mut baseline: impl FnMut() -> Duration,
) {
    let _serial = one_at_a_time();
    let mut slow = Duration::MAX;
    let mut base = Duration::MAX;
    let mut spent = Duration::ZERO;
    let mut round = 0;
    loop {
        let (a, b) = (target(), baseline());
        (slow, base, spent, round) = (slow.min(a), base.min(b), spent + a + b, round + 1);
        let ratio = slow.as_secs_f64() / base.as_secs_f64().max(1e-9);
        if ratio < max_factor {
            eprintln!("{label}: {slow:?} と {base:?}, 比 {ratio:.1}（{round} 回目）");
            return;
        }
        if !keep_measuring(round, spent, slow) {
            panic!(
                "{label}: {slow:?} と {base:?} で、比 {ratio:.1} になった（{round} 回測った）。平らな入力の {max_factor} 倍以上かかっている"
            );
        }
    }
}
