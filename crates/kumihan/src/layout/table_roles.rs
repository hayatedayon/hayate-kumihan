//! 表の中の役割を `display` から決め、足りない表・行・セルを補う（CSS 2.2 17.2.1）。
//! `display` から役を組み立てる所は、組版からはまだ呼ばない。
//!
//! 鎖（根から塊までの要素）だけで決まる所は [`chain_parts`]、前の塊とつながるかで決まる所は
//! [`Fixup`] が受け持つ。

#![cfg_attr(not(test), allow(dead_code))]

use crate::css::Display;

/// `thead`・`tbody`・`tfoot` の区別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GroupKind {
    Header,
    Body,
    Footer,
}

/// 表の中で箱が受け持つ役。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TableRole {
    Table,
    RowGroup(GroupKind),
    Row,
    Cell,
    ColumnGroup,
    Column,
    Caption,
}

/// HTML の表の要素の役。組版が表の要素を見分ける所は、ここを通す。
///
/// 値は既定の CSS の `display` の役と同じ。本が `display` を変えても、今は要素の役で組む。
pub(super) fn tag_role(tag: &str) -> Option<TableRole> {
    Some(match tag {
        "table" => TableRole::Table,
        "thead" => TableRole::RowGroup(GroupKind::Header),
        "tbody" => TableRole::RowGroup(GroupKind::Body),
        "tfoot" => TableRole::RowGroup(GroupKind::Footer),
        "tr" => TableRole::Row,
        "td" | "th" => TableRole::Cell,
        "colgroup" => TableRole::ColumnGroup,
        "col" => TableRole::Column,
        "caption" => TableRole::Caption,
        _ => return None,
    })
}

/// 計算した `display` の役。
pub(super) fn role_of(display: Display) -> Option<TableRole> {
    Some(match display {
        Display::Table | Display::InlineTable => TableRole::Table,
        Display::TableHeaderGroup => TableRole::RowGroup(GroupKind::Header),
        Display::TableRowGroup => TableRole::RowGroup(GroupKind::Body),
        Display::TableFooterGroup => TableRole::RowGroup(GroupKind::Footer),
        Display::TableRow => TableRole::Row,
        Display::TableCell => TableRole::Cell,
        Display::TableColumnGroup => TableRole::ColumnGroup,
        Display::TableColumn => TableRole::Column,
        Display::TableCaption => TableRole::Caption,
        _ => return None,
    })
}

/// 鎖の 1 つの要素の、役を決めるのに要る値。
#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    pub node: u32,
    pub display: Display,
    /// `float` が `none` でない。
    pub floated: bool,
    /// `position` が `absolute` か `fixed`。
    pub out_of_flow: bool,
    /// 行内の要素（塊を作らない要素）。
    pub inline: bool,
    /// HTML の `table` 要素。
    pub html_table: bool,
}

/// 鎖の要素の、組み立てでの扱い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Role(TableRole),
    /// 役の無い中身。
    Content,
    /// `display: contents`。鎖に無いのと同じ。
    Skip,
}

/// 根からの鎖の、要素ごとの扱い。
///
/// - 回り込む要素と流れから外す要素は塊になる（CSS 2.2 9.7）。`table` 要素だけは表のまま。
/// - 回り込む・流れから外す `display: table` の子孫は、内側に役のある表が現れるまで役が無い。
/// - 行内の要素は、セルの役だけを持つ。
pub(super) fn chain_parts(chain: &[Link]) -> impl Iterator<Item = Part> + '_ {
    let mut roleless = false;
    chain.iter().map(move |link| {
        if link.display == Display::Contents {
            return Part::Skip;
        }
        let mut role = role_of(link.display);
        if link.floated || link.out_of_flow {
            let keeps = link.html_table && role == Some(TableRole::Table);
            if role == Some(TableRole::Table) && !keeps {
                roleless = true;
            }
            if !keeps {
                role = None;
            }
        }
        if link.inline && role != Some(TableRole::Cell) {
            role = None;
        }
        if roleless {
            if role == Some(TableRole::Table) {
                roleless = false;
            } else {
                role = None;
            }
        }
        role.map_or(Part::Content, Part::Role)
    })
}

/// 箱を見分ける鍵。名無しの箱は、親の要素と通し番号で分ける。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum BoxKey {
    Element(u32),
    Anonymous { parent: Option<u32>, serial: u32 },
}

/// 塊を囲む表の箱の 1 つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TableBox {
    pub key: BoxKey,
    pub role: TableRole,
}

/// 塊を文書の順に受け、足りない箱を補う。
#[derive(Clone, Debug, Default)]
pub(super) struct Fixup {
    /// 前の塊を囲んでいた箱。外側から。
    path: Vec<TableBox>,
    next: Vec<TableBox>,
    serial: u32,
}

impl Fixup {
    /// 塊を囲む表の箱を、外側から返す。表の外なら空。描かない塊（表と行の間の空白、列の中身）は
    /// `None` で、前の塊とのつながりは変えない。`blank` は、塊が空白だけであること。
    pub(super) fn place(&mut self, chain: &[Link], blank: bool) -> Option<&[TableBox]> {
        self.next.clear();
        let mut parent = None;
        for (link, part) in chain.iter().zip(chain_parts(chain)) {
            match part {
                Part::Skip => continue,
                Part::Content => match self.open_role() {
                    Some(TableRole::Table | TableRole::RowGroup(_) | TableRole::Row) => {
                        self.wrap_in_cell(parent);
                    }
                    Some(TableRole::ColumnGroup | TableRole::Column) => return None,
                    Some(TableRole::Cell | TableRole::Caption) | None => {}
                },
                Part::Role(role) => {
                    self.make_parents(role, parent)?;
                    self.next.push(TableBox {
                        key: BoxKey::Element(link.node),
                        role,
                    });
                }
            }
            parent = Some(link.node);
        }
        match self.open_role() {
            Some(TableRole::Table | TableRole::RowGroup(_) | TableRole::Row) => {
                if blank {
                    return None;
                }
                self.wrap_in_cell(parent);
            }
            Some(TableRole::ColumnGroup | TableRole::Column) => return None,
            Some(TableRole::Cell | TableRole::Caption) | None => {}
        }
        std::mem::swap(&mut self.path, &mut self.next);
        Some(&self.path)
    }

    /// 表の外に出たので、前の塊とのつながりを忘れる。通し番号は章の間ずっと進め、名無しの箱を
    /// 前の表の箱と同じ鍵にしない。
    pub(super) fn reset(&mut self) {
        self.path.clear();
        self.next.clear();
    }

    /// 前の塊を囲んでいた箱。
    pub(super) fn current(&self) -> &[TableBox] {
        &self.path
    }

    fn open_role(&self) -> Option<TableRole> {
        self.next.last().map(|b| b.role)
    }

    /// `role` の箱を置けるように、足りない親を足す。
    fn make_parents(&mut self, role: TableRole, parent: Option<u32>) -> Option<()> {
        use TableRole::{Caption, Cell, Column, ColumnGroup, Row, RowGroup, Table};
        let open = self.open_role();
        if matches!(open, Some(Column)) || (open == Some(ColumnGroup) && role != Column) {
            return None;
        }
        match (role, open) {
            (Table, Some(Table | RowGroup(_) | Row)) => self.wrap_in_cell(parent),
            (Table, _) => {}
            (Cell, Some(Row)) => {}
            (Cell, Some(Table | RowGroup(_))) => self.push_anonymous(Row, parent),
            (Cell, _) => {
                self.push_anonymous(Table, parent);
                self.push_anonymous(Row, parent);
            }
            (Row, Some(Table | RowGroup(_))) => {}
            (RowGroup(_) | Caption | ColumnGroup | Column, Some(Table)) => {}
            (Column, Some(ColumnGroup)) => {}
            (_, Some(RowGroup(_) | Row)) => {
                self.wrap_in_cell(parent);
                self.push_anonymous(Table, parent);
            }
            (_, _) => self.push_anonymous(Table, parent),
        }
        Some(())
    }

    /// 表の中の、セルでない中身を入れる行とセルを足す。
    fn wrap_in_cell(&mut self, parent: Option<u32>) {
        if self.open_role() != Some(TableRole::Row) {
            self.push_anonymous(TableRole::Row, parent);
        }
        self.push_anonymous(TableRole::Cell, parent);
    }

    /// 前の塊が同じ親の下の同じ役の名無しの箱にいれば、それを続ける。
    fn push_anonymous(&mut self, role: TableRole, parent: Option<u32>) {
        let at = self.next.len();
        let open = self.path.get(at).copied().filter(|b| {
            b.role == role
                && matches!(b.key, BoxKey::Anonymous { parent: p, .. } if p == parent)
                && self.path[..at] == self.next[..]
        });
        let next = open.unwrap_or_else(|| {
            self.serial = self.serial.wrapping_add(1);
            TableBox {
                key: BoxKey::Anonymous {
                    parent,
                    serial: self.serial,
                },
                role,
            }
        });
        self.next.push(next);
    }
}

/// `table` の直下のセル。中の表のセルは数えない。
fn own_cell(table: BoxKey, path: &[TableBox]) -> Option<(BoxKey, BoxKey)> {
    let at = path.iter().position(|b| b.key == table)?;
    own_cell_at(at, path)
}

/// `path[at]` の表の直下のセル。
pub(super) fn own_cell_at(at: usize, path: &[TableBox]) -> Option<(BoxKey, BoxKey)> {
    let mut row = None;
    for b in &path[at + 1..] {
        match b.role {
            TableRole::Table => return None,
            TableRole::Row => row = Some(b.key),
            TableRole::Cell => return row.map(|row| (row, b.key)),
            _ => {}
        }
    }
    None
}

/// `table` の直下のセルが 1 つだけか。`paths` は表の始まりからの塊の箱で、表を出た所と
/// 2 つ目のセルで読むのをやめる。
pub(super) fn has_one_cell(
    table: BoxKey,
    paths: impl IntoIterator<Item = impl AsRef<[TableBox]>>,
) -> bool {
    let mut found = None;
    for path in paths {
        let path = path.as_ref();
        if !path.iter().any(|b| b.key == table) {
            break;
        }
        match (found, own_cell(table, path)) {
            (_, None) => {}
            (None, cell) => found = cell,
            (Some(first), Some(cell)) if first == cell => {}
            _ => return false,
        }
    }
    found.is_some()
}

/// セルが 1 つの表を、塊として流してよいかを決める値。
#[derive(Clone, Copy, Debug)]
pub(super) struct OneCellTable {
    /// 表がふつうの流れにある（セル・flex・grid・流れから外す箱・向きを変えた箱・紙の箱の中でない）。
    pub in_plain_flow: bool,
    /// 空のページに収まる。
    pub fits_empty_page: bool,
    /// 表かセルに、枠か背景がある。
    pub decorated: bool,
}

impl OneCellTable {
    /// 収まらない表と、包むだけの表は塊にする。ほかは表のまま組む。
    pub(super) fn may_flow(self) -> bool {
        self.in_plain_flow && (!self.fits_empty_page || !self.decorated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Display::{
        Block, Contents, InlineTable, Table, TableCaption, TableCell, TableColumn,
        TableColumnGroup, TableHeaderGroup, TableRow, TableRowGroup,
    };

    #[test]
    fn a_table_tag_has_the_role_of_its_default_display() {
        for (tag, display) in [
            ("table", Table),
            ("thead", TableHeaderGroup),
            ("tbody", TableRowGroup),
            ("tfoot", Display::TableFooterGroup),
            ("tr", TableRow),
            ("td", TableCell),
            ("th", TableCell),
            ("caption", TableCaption),
            ("col", TableColumn),
            ("colgroup", TableColumnGroup),
            ("div", Block),
        ] {
            assert_eq!(tag_role(tag), role_of(display), "{tag}");
        }
    }

    fn link(node: u32, display: Display) -> Link {
        Link {
            node,
            display,
            floated: false,
            out_of_flow: false,
            inline: false,
            html_table: false,
        }
    }

    fn chain(links: &[(u32, Display)]) -> Vec<Link> {
        links.iter().map(|&(n, d)| link(n, d)).collect()
    }

    /// 箱を `T R C` の 1 字と鍵で書く。名無しは `*` と通し番号。
    fn show(path: Option<&[TableBox]>) -> String {
        let Some(path) = path else {
            return "-".into();
        };
        path.iter()
            .map(|b| {
                let role = match b.role {
                    TableRole::Table => "T",
                    TableRole::RowGroup(GroupKind::Header) => "H",
                    TableRole::RowGroup(GroupKind::Body) => "B",
                    TableRole::RowGroup(GroupKind::Footer) => "F",
                    TableRole::Row => "R",
                    TableRole::Cell => "C",
                    TableRole::ColumnGroup => "G",
                    TableRole::Column => "L",
                    TableRole::Caption => "P",
                };
                match b.key {
                    BoxKey::Element(n) => format!("{role}{n}"),
                    BoxKey::Anonymous { serial, .. } => format!("{role}*{serial}"),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn placed(blocks: &[&[(u32, Display)]]) -> Vec<String> {
        let mut fixup = Fixup::default();
        blocks
            .iter()
            .map(|b| show(fixup.place(&chain(b), false)))
            .collect()
    }

    #[test]
    fn cells_outside_a_row_share_one_row_and_one_table() {
        let got = placed(&[
            &[(1, Block), (2, TableCell)],
            &[(1, Block), (3, TableCell)],
            &[(1, Block), (4, Block)],
            &[(1, Block), (5, TableCell)],
        ]);
        assert_eq!(got, ["T*1 R*2 C2", "T*1 R*2 C3", "", "T*3 R*4 C5"]);
    }

    #[test]
    fn text_between_cells_gets_its_own_cell_in_the_same_row() {
        let got = placed(&[
            &[(1, Table), (2, TableCell)],
            &[(1, Table)],
            &[(1, Table), (3, TableCell)],
        ]);
        assert_eq!(got, ["T1 R*1 C2", "T1 R*1 C*2", "T1 R*1 C3"]);
    }

    #[test]
    fn blocks_in_a_table_or_a_row_go_into_one_anonymous_cell() {
        let got = placed(&[
            &[(1, Table), (2, Block)],
            &[(1, Table), (3, Block)],
            &[(1, Table), (4, TableRow), (5, Block)],
            &[(1, Table), (4, TableRow), (6, TableCell)],
        ]);
        assert_eq!(got, ["T1 R*1 C*2", "T1 R*1 C*2", "T1 R4 C*3", "T1 R4 C6"]);
    }

    #[test]
    fn rows_groups_and_captions_outside_a_table_share_an_anonymous_table() {
        let got = placed(&[
            &[(1, Block), (2, TableCaption)],
            &[
                (1, Block),
                (3, TableHeaderGroup),
                (4, TableRow),
                (5, TableCell),
            ],
            &[(1, Block), (6, TableRow), (7, TableCell)],
            &[(1, Block), (8, TableRowGroup), (9, TableCell)],
        ]);
        assert_eq!(
            got,
            ["T*1 P2", "T*1 H3 R4 C5", "T*1 R6 C7", "T*1 B8 R*2 C9",]
        );
    }

    #[test]
    fn a_whole_block_table_is_one_cell() {
        let got = placed(&[&[(1, Table), (2, Block)], &[(1, Table), (3, Block)]]);
        assert_eq!(got, ["T1 R*1 C*2", "T1 R*1 C*2"]);
    }

    #[test]
    fn a_table_inside_a_table_is_wrapped_and_stays_apart() {
        let got = placed(&[&[(1, Table), (2, TableRow), (3, Table), (4, TableCell)]]);
        assert_eq!(got, ["T1 R2 C*1 T3 R*2 C4"]);
    }

    #[test]
    fn blank_text_between_cells_is_not_drawn_and_keeps_the_row() {
        let mut fixup = Fixup::default();
        let cell = |n| chain(&[(1, Table), (n, TableCell)]);
        let first = show(fixup.place(&cell(2), false));
        assert_eq!(show(fixup.place(&chain(&[(1, Table)]), true)), "-");
        assert_eq!(first, "T1 R*1 C2");
        assert_eq!(show(fixup.place(&cell(3), false)), "T1 R*1 C3");
    }

    #[test]
    fn a_column_has_no_content() {
        let got = placed(&[
            &[(1, Table), (2, TableColumnGroup), (3, TableColumn)],
            &[(1, Table), (2, TableColumnGroup), (4, Block)],
        ]);
        assert_eq!(got, ["-", "-"]);
    }

    #[test]
    fn contents_elements_do_not_count() {
        let got = placed(&[
            &[(1, Table), (2, TableRow), (3, Contents), (4, TableCell)],
            &[(1, Table), (2, TableRow), (5, TableCell)],
        ]);
        assert_eq!(got, ["T1 R2 C4", "T1 R2 C5"]);
    }

    #[test]
    fn a_floated_or_positioned_element_becomes_a_block() {
        let mut floated_cell = chain(&[(1, Block), (2, TableCell)]);
        floated_cell[1].floated = true;
        assert_eq!(
            chain_parts(&floated_cell).collect::<Vec<_>>(),
            [Part::Content, Part::Content]
        );
        for positioned in [false, true] {
            let mut links = chain(&[(1, Table), (2, TableCell), (3, Table), (4, TableCell)]);
            links[0].floated = !positioned;
            links[0].out_of_flow = positioned;
            assert_eq!(
                chain_parts(&links).collect::<Vec<_>>(),
                [
                    Part::Content,
                    Part::Content,
                    Part::Role(TableRole::Table),
                    Part::Role(TableRole::Cell),
                ]
            );
            links[0].html_table = true;
            assert_eq!(
                chain_parts(&links).next(),
                Some(Part::Role(TableRole::Table))
            );
        }
    }

    #[test]
    fn an_inline_element_is_only_ever_a_cell() {
        for display in [TableRow, Table, InlineTable, TableRowGroup, TableCaption] {
            let mut links = chain(&[(1, display)]);
            links[0].inline = true;
            assert_eq!(chain_parts(&links).next(), Some(Part::Content));
        }
        let mut links = chain(&[(1, TableCell)]);
        links[0].inline = true;
        assert_eq!(
            chain_parts(&links).next(),
            Some(Part::Role(TableRole::Cell))
        );
    }

    fn paths(blocks: &[&[(u32, Display)]]) -> Vec<Vec<TableBox>> {
        let mut fixup = Fixup::default();
        blocks
            .iter()
            .map(|b| fixup.place(&chain(b), false).unwrap_or_default().to_vec())
            .collect()
    }

    fn one_cell(blocks: &[&[(u32, Display)]]) -> bool {
        let paths = paths(blocks);
        has_one_cell(BoxKey::Element(1), paths.iter().map(Vec::as_slice))
    }

    #[test]
    fn only_the_tables_own_cells_are_counted() {
        assert!(one_cell(&[
            &[(1, Table), (2, TableCell), (3, Block)],
            &[(1, Table), (2, TableCell), (4, Block)],
        ]));
        assert!(!one_cell(&[
            &[(1, Table), (2, TableCell)],
            &[(1, Table), (3, TableCell)],
        ]));
        assert!(!one_cell(&[
            &[(1, Table), (2, TableRow), (3, TableCell)],
            &[(1, Table), (4, TableRow), (5, TableCell)],
        ]));
        // 中の表の 2 つのセルは、外の表の 1 つのセルの中。
        assert!(one_cell(&[
            &[(1, Table), (2, TableCell), (3, Table), (4, TableCell)],
            &[(1, Table), (2, TableCell), (3, Table), (5, TableCell)],
        ]));
        // 表を出た後の塊は数えない。
        assert!(one_cell(&[
            &[(1, Table), (2, TableCell)],
            &[(6, Block)],
            &[(7, Table), (8, TableCell)],
        ]));
        assert!(!one_cell(&[&[(6, Block)]]));
    }

    #[test]
    fn a_one_cell_table_flows_only_when_it_has_to_or_only_wraps() {
        let may = |in_plain_flow, fits_empty_page, decorated| {
            OneCellTable {
                in_plain_flow,
                fits_empty_page,
                decorated,
            }
            .may_flow()
        };
        assert!(may(true, false, true));
        assert!(may(true, true, false));
        assert!(!may(true, true, true));
        assert!(!may(false, false, false));
    }

    #[test]
    fn a_box_key_stays_small() {
        assert_eq!(std::mem::size_of::<BoxKey>(), 12);
        assert_eq!(std::mem::size_of::<TableBox>(), 16);
    }
}
