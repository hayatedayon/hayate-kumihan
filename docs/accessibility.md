# アクセシビリティの木と支援技術の役割

このライブラリは、章の内容を役割の付いた節の木（アクセシビリティの木）として返します。
節の役割を WAI-ARIA と DPUB-ARIA の役割に当てはめると、AccessKit を使って各 OS の支援技術に渡せます。
木は、本だけから `Chapter::accessibility_tree` で作るか、組版の設定を渡して `BookSession::accessibility_tree` で作ります。

## 役割の対応表

下の表は 2026 年 12 月 29 日に AccessKit 0.25.2、Core-AAM 1.2、HTML-AAM 1.0、DPUB-AAM 1.1 を読んで確かめた内容で、本文を読んで確かめていない欄には「未確認」と書いています。

| `A11yRole` | ARIA の役割 | AccessKit | UIA | AT-SPI (ATK) | macOS |
|---|---|---|---|---|---|
| Document | document | `Document` | Document | ROLE_DOCUMENT_FRAME | AXGroup / AXDocument |
| Section | 要素と名前による | `Section` | 未確認 | 未確認 | 未確認 |
| Section（章） | doc-chapter | `DocChapter` | 未確認 | ROLE_LANDMARK | AXLandmarkChapter |
| Heading | heading | `Heading` | Text (heading) | ROLE_HEADING | AXHeading |
| Paragraph | paragraph | `Paragraph` | 未確認 | 未確認 | 未確認 |
| BlockQuote | blockquote | `Blockquote` | Group (blockquote) | ROLE_BLOCK_QUOTE | AXGroup |
| Preformatted | （対応する役割なし） | `GenericContainer` | 未確認 | 未確認 | 未確認 |
| List | list | `List` | List | ROLE_LIST | AXList / AXContentList |
| ListItem | listitem | `ListItem` | ListItem | ROLE_LIST_ITEM | AXGroup |
| DescriptionList | list（`dl`） | `DescriptionList` | List | ROLE_DESCRIPTION_LIST | AXList / AXDefinitionList |
| Term | term | `Term` | 未確認 | 未確認 | 未確認 |
| Definition | definition | `Definition` | Group (definition) | ROLE_DESCRIPTION_VALUE | AXGroup / AXDefinition |
| Table | table | `Table` | 未確認 | 未確認 | 未確認 |
| Row | row | `Row` | 未確認 | 未確認 | 未確認 |
| Cell | cell | `Cell` | DataItem (item) | ROLE_TABLE_CELL | AXCell |
| ColumnHeader | columnheader | `ColumnHeader` | DataItem (column header) | ROLE_COLUMN_HEADER | AXCell |
| RowHeader | rowheader | `RowHeader` | 未確認 | 未確認 | 未確認 |
| Caption / FigureCaption | caption | `Caption` | Text | ROLE_CAPTION | AXGroup |
| Figure | figure | `Figure` | Group (figure) | ROLE_PANEL | AXGroup |
| Image | img | `Image` | Image | ROLE_IMAGE | AXImage |
| Math | math | `Math` | Group (math) | ROLE_MATH | AXGroup / AXDocumentMath |
| Separator | separator | `Splitter` | 未確認 | 未確認 | 未確認 |
| Note | note | `Note` | 未確認 | 未確認 | 未確認 |
| Note（脚注） | doc-footnote | `DocFootnote` | Text (footnote) | ROLE_FOOTNOTE | AXGroup / AXApplicationGroup |
| PageBreak | doc-pagebreak | `DocPageBreak` | Text (pagebreak) | ROLE_SEPARATOR | AXSplitter |
| Group | group | `Group` | Group | ROLE_PANEL | AXGroup / AXApplicationGroup |
| Audio | （`audio`） | `Audio` | Group (audio) | ROLE_AUDIO | AXGroup / AXAudio |
| Video | （`video`） | `Video` | Group | 未確認 | 未確認 |
| Text / GeneratedText | （文字） | `TextRun` | 未確認 | 未確認 | 未確認 |
| Link | link | `Link` | HyperLink | ROLE_LINK | AXLink |
| NoteRef | doc-noteref | `DocNoteRef` | Text (noteref) | ROLE_LINK | AXLink |
| Ruby | （`ruby`） | `Ruby` | Text (ruby) | ROLE_STATIC | AXRubyInline |
| LineBreak | （`br`） | `LineBreak` | 未確認 | 未確認 | 未確認 |

章と脚注の行に当たるかは、節の `epub_types` と `aria_role` を見て選んでください。
Android と iOS の役割は未確認のため表に入れておらず、Android では見出しに `setHeading`、一覧と表に `CollectionInfo` と `CollectionItemInfo` があることだけを確かめています。

## 名前と説明

節の名前は `label` で読み、`aria-labelledby`、`aria-label`、画像の `alt` などの要素ごとの名前、`title` の順に、最初に字があったものを使います。
空か空白だけの `aria-label` は書いていないのと同じに扱い、参照した先の中の要素が `aria-label` を持つときは、中に何も無い要素でも、その中身の代わりに `aria-label` を読みます。
説明は `description` で読み、`aria-describedby`、`aria-description`、名前に使わなかった `title` の順に決まります。
参照した先の要素の中の隠れた字は、CSS を読まない本だけの木では読み上げに入ることがあり、組版の設定で作った木では CSS で隠した分が除かれます。

## 本の中の場所から節を引く

ページの一覧の項目や読み上げ音声の区間は、その `fragment`（要素の id）を `A11yTree::range_of_element_id` に渡して字の範囲を引き、`node_for_range` でその範囲を持つ節を引きます。
注の参照からは、`notes::footnote_for_href` が返す `range` を同じ `node_for_range` に渡すと、注の本体の節を引けます。
範囲が二つの節にまたがるときは両方を含むいちばん近い節が返り、空の範囲では、その位置に空の節があればその節が返ります。

## 隠れた要素と上限

本だけから作る木は CSS を読まないので、CSS で隠した要素も節になります。
大きな章では節の数や参照した字の量に上限があるため、`A11yTree::limits_reached` を読んで、欠けがないかを確かめてください。
参照した要素が何重にも入れ子になった章では、名前を集める手間も上限で打ち切るため、名前が途中までになることがあります。
