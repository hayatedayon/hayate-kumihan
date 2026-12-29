//! `mstack` と `mlongdiv`。

use super::*;

/// 式 1 つを組んだときの、字と、その字の枠の右端と中ほどの高さ。
fn placed(inner: &str) -> Vec<(char, f32, f32)> {
    let pages = lay_as_published(book(&format!("<p>{}</p>", math(inner))), None);
    glyphs(&pages)
        .iter()
        .map(|g| {
            let cell = g.cell();
            (
                g.source_char(),
                cell.x + cell.width,
                cell.y + cell.height / 2.0,
            )
        })
        .collect()
}

/// 上の行から順に、行の中は左から並べた字。桁の中の字は右端がそろう。
fn lines(placed: &[(char, f32, f32)]) -> Vec<String> {
    let mut rows: Vec<(f32, Vec<(f32, char)>)> = Vec::new();
    for &(c, x, y) in placed {
        match rows.iter_mut().find(|(at, _)| (at - y).abs() < 8.0) {
            Some((_, row)) => row.push((x, c)),
            None => rows.push((y, vec![(x, c)])),
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter()
        .map(|(_, mut row)| {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
            row.into_iter().map(|(_, c)| c).collect()
        })
        .collect()
}

/// 最初に置いた `c` の右端。
fn right_of(placed: &[(char, f32, f32)], c: char) -> f32 {
    placed.iter().find(|p| p.0 == c).map(|p| p.1).unwrap()
}

#[test]
fn a_stack_aligns_digits_in_columns() {
    let at = placed("<mstack><mn>123</mn><msrow><mo>+</mo><mn>45</mn></msrow></mstack>");
    assert_eq!(lines(&at), ["123", "+45"]);
    assert!((right_of(&at, '2') - right_of(&at, '4')).abs() < 0.01);
    assert!((right_of(&at, '3') - right_of(&at, '5')).abs() < 0.01);
    assert!((right_of(&at, '1') - right_of(&at, '+')).abs() < 0.01);
}

#[test]
fn a_stack_aligns_decimal_points() {
    let at = placed("<mstack><mn>12.5</mn><mn>3.75</mn></mstack>");
    assert_eq!(lines(&at), ["12.5", "3.75"]);
    let points: Vec<f32> = at.iter().filter(|p| p.0 == '.').map(|p| p.1).collect();
    assert_eq!(points.len(), 2);
    assert!((points[0] - points[1]).abs() < 0.01, "{points:?}");
}

#[test]
fn stackalign_left_and_right_align_the_ends() {
    let at = placed("<mstack stackalign=\"left\"><mn>123</mn><mn>45</mn></mstack>");
    assert!((right_of(&at, '1') - right_of(&at, '4')).abs() < 0.01);
    let at = placed("<mstack stackalign=\"right\"><mn>12.5</mn><mn>34</mn></mstack>");
    assert!((right_of(&at, '5') - right_of(&at, '4')).abs() < 0.01);
}

#[test]
fn a_group_shifts_each_row_and_carries_sit_above_their_columns() {
    let at = placed("<mstack><msgroup shift=\"1\"><mn>12</mn><mn>34</mn></msgroup></mstack>");
    assert!((right_of(&at, '1') - right_of(&at, '4')).abs() < 0.01);
    let at = placed("<mstack><mscarries position=\"1\"><mn>7</mn></mscarries><mn>48</mn></mstack>");
    assert_eq!(lines(&at), ["7", "48"]);
    // 繰り上がりの字は小さく、十の位の上。
    let carry = right_of(&at, '7');
    assert!(
        carry >= right_of(&at, '4') && carry < right_of(&at, '8'),
        "{at:?}"
    );
}

#[test]
fn a_line_spans_the_stack() {
    let pages = lay_as_published(
        book(&format!(
            "<p>{}</p>",
            math("<mstack><mn>12.3</mn><msline/><mn>4</mn></mstack>")
        )),
        None,
    );
    let lines: Vec<_> = pages
        .iter()
        .flat_map(|p| p.items())
        .filter_map(|i| match i {
            DisplayItem::Rect(r) => Some(r.rect()),
            _ => None,
        })
        .collect();
    let at = glyphs(&pages);
    let width: f32 = at.iter().take(4).map(|g| g.cell().width).sum();
    assert_eq!(lines.len(), 1);
    assert!((lines[0].width - width).abs() < 0.5, "{lines:?} {width}");
    assert!(lines[0].y > at[0].cell().y && lines[0].y < at[4].cell().y + at[4].cell().height);
}

#[test]
fn a_long_division_places_the_divisor_and_quotient() {
    let parts = "<mn>3</mn><mn>43</mn><mn>129</mn><mn>12</mn><msline/><mn>9</mn>";
    let at = placed(&format!("<mlongdiv>{parts}</mlongdiv>"));
    assert_eq!(lines(&at), ["43", "3)129", "12", "9"]);
    // 商は被除数の桁にそろう。
    assert!((right_of(&at, '4') - right_of(&at, '2')).abs() < 0.01);
    let at = placed(&format!(
        "<mlongdiv longdivstyle=\"stackedrightright\">{parts}</mlongdiv>"
    ));
    let dividend = at.iter().find(|p| p.0 == '9').unwrap();
    let divisor = at.iter().find(|p| p.0 == '3').unwrap();
    let quotient = at.iter().find(|p| p.0 == '4').unwrap();
    assert!(
        divisor.1 > dividend.1 && (divisor.2 - dividend.2).abs() < 8.0,
        "{at:?}"
    );
    assert!(quotient.1 > dividend.1 && quotient.2 > divisor.2, "{at:?}");
}

/// 字の位置は文書の順に進み、本文の形の字と同じ数になる。
#[test]
fn positions_of_a_stack_follow_the_document() {
    let pages = lay_as_published(
        book(&format!(
            "<p>{}</p>",
            math("<mlongdiv><mn>3</mn><mn>43</mn><mn>129</mn><mn>12</mn></mlongdiv>")
        )),
        None,
    );
    let mut at: Vec<_> = glyphs(&pages)
        .iter()
        .filter(|g| g.source_char() != ')')
        .map(|g| (g.text_range().start(), g.source_char()))
        .collect();
    at.sort_by_key(|p| p.0);
    let text: String = at.iter().map(|p| p.1).collect();
    assert_eq!(text, "34312912");
}

/// 行か桁が上限を超える式は、全体を本文の字にして、章に 1 回知らせる。
#[test]
fn a_stack_over_the_limits_is_set_as_text() {
    let rows = |n: usize| math(&format!("<mstack>{}</mstack>", "<mn>1</mn>".repeat(n)));
    let digits = |n: usize| math(&format!("<mstack><mn>{}</mn></mstack>", "7".repeat(n)));
    for (source, notices) in [
        (rows(64), 0),
        (rows(65), 1),
        (digits(64), 0),
        (digits(65), 1),
        (
            math("<mstack><msrow position=\"65\"><mn>1</mn></msrow></mstack>"),
            1,
        ),
        (
            math("<mstack><msgroup shift=\"40\"><mn>1</mn><mn>1</mn><mn>1</mn></msgroup></mstack>"),
            1,
        ),
    ] {
        let body = format!("<p>{source}{source}</p>");
        assert_eq!(math_limit_notices(&body), notices, "{source}");
    }
}

/// 行の左端の記号は、その桁を広げずに左へはみ出す。はみ出しは式の幅に入る。
#[test]
fn a_leading_operator_does_not_widen_its_column() {
    let digits = |row: &str| {
        let at = placed(&format!("<mstack><mn>2868</mn>{row}</mstack>"));
        (
            right_of(&at, '6') - right_of(&at, '2'),
            right_of(&at, '8') - right_of(&at, '2'),
        )
    };
    assert_eq!(
        digits("<msrow><mo>\u{2192}</mo><mn>11</mn></msrow>"),
        digits("<msrow><mn>11</mn></msrow>")
    );
    let pages = lay_as_published(
        book(&format!(
            "<p>x{}</p>",
            math("<mstack><mn>1</mn><msrow><mo>\u{2192}</mo><mn>2</mn></msrow><msline/></mstack>")
        )),
        None,
    );
    let at = glyphs(&pages);
    let cell = |c: char| at.iter().find(|g| g.source_char() == c).unwrap().cell();
    let symbol = cell('\u{2192}');
    assert!(
        symbol.x >= cell('x').x + cell('x').width - 0.01,
        "{symbol:?}"
    );
    let line = pages
        .iter()
        .flat_map(|p| p.items())
        .find_map(|i| match i {
            DisplayItem::Rect(r) => Some(r.rect()),
            _ => None,
        })
        .unwrap();
    assert!((line.x - symbol.x).abs() < 0.01, "{line:?} {symbol:?}");
}

#[test]
fn a_long_quotient_of_several_rows_keeps_the_divisor_beside_the_dividend() {
    let at = placed(
        "<mlongdiv><mn>3</mn><msgroup><mn>11</mn><mn>22</mn></msgroup><mn>99</mn></mlongdiv>",
    );
    assert_eq!(lines(&at), ["11", "22", "3)99"]);
}

/// 合字になって幾つもの桁にまたがる左端の記号は、その桁に収まれば式を右へ寄せない。
#[test]
fn a_wide_leading_operator_is_measured_against_all_its_columns() {
    let pages = lay_as_published(
        book(&format!(
            "<p>x{}</p>",
            math("<mstack><mn>1</mn><msrow><mo>ffi</mo><mn>2</mn></msrow></mstack>")
        )),
        None,
    );
    let at = glyphs(&pages);
    let cell = |c: char| at.iter().find(|g| g.source_char() == c).unwrap().cell();
    // 記号の 3 字ぶんの桁（半角ずつ）の右に、右端の桁が来る。
    let columns = cell('2').x - (cell('x').x + cell('x').width);
    assert!((columns - 3.0 * 10.5).abs() < 0.01, "{columns}");
}
