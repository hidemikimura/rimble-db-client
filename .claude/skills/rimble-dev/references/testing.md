# テストと画面の確認

## 単体テスト

- core のロジック（SQL 生成・差分・パース・検証）は、そのファイル末尾の `#[cfg(test)] mod tests` に書く。
- app 側でも、描画に依存しない関数（ページ計算、名前の付け替えなど）はテストを書く。
- 名前は振る舞いを表す（例: `build_select_adds_offset_only_when_positive`）。

## 結合テスト（実 DB）

```bash
scripts/test-dbs.sh up                  # MySQL 8.4 :33306 / MariaDB 11.4 :33307 / PostgreSQL 18 :35432、パスワード rimble
RIMBLE_IT=1 cargo test --workspace
scripts/test-dbs.sh down
```

- `crates/rimble-core/tests/{integration,ddl,dump}.rs`。`RIMBLE_IT=1` が無ければ何もせずに通る。
- 新しい DB 機能は 3 種類の DB それぞれで流す。既存テストは `async fn exercise(kind, port)` に手順を書き、
  `mysql_xxx` / `mariadb_xxx` / `postgres_xxx` の 3 つの `#[tokio::test]` から `if enabled() { exercise(DbKind::..., port).await }` で呼ぶ形。
- テスト用のデータベース・テーブルは名前を固有にし、最後に削除する。共有のサンプル（`shop` など）を書き換えたら元に戻す。

## dev-tools ドライバで画面を確かめる

`--features dev-tools` を付けたビルドだけに入る。`RIMBLE_SCRIPT` に `|` 区切りでステップを書くと、
1 ステップごとに 45 フレーム待ちながら順に実行し、`shot:` でスクリーンショット（PNG）を保存する。

```bash
S=/private/tmp/…/scratchpad          # 作業用フォルダ（プロジェクトの外）
RIMBLE_DATA_FILE=$S/projects.json \
RIMBLE_SCRIPT="conn:mysql:33306|open:shop:shop:orders|where:id > 10|shot:$S/orders.png|quit" \
cargo run -p rimble-db-client --features dev-tools
```

撮った PNG は Read ツールで開いて目で確かめる。

- `RIMBLE_DATA_FILE` は必須（利用者の本物のプロジェクトを書き換えないため）。
- `conn:` は接続を追加し、テスト用パスワード `rimble` を設定して、ツリーをすべて展開する。以降のステップは最後に追加した接続を使う。
- ステップは `splitn(4, ':')` で分けるので、引数は 3 つまで。4 つ目以降に `:` を含めてよいのは最後の引数だけ（`query:` の SQL など）。
  引数を増やしたいときは `table.column` のように別の区切りでまとめる。
- 知らないステップは標準エラーに `unknown step:` と出して読み飛ばす。

### ステップ一覧（`crates/rimble-app/src/devtools.rs` の冒頭コメントが正）

| ステップ | 動作 |
|---|---|
| `conn:<mysql\|mariadb\|pg>:<port>` | 接続を追加 |
| `open:<db>:<schema>:<table>` | テーブルタブを開く |
| `where:<clause>` / `limit:<n>` / `nextpage` / `count` | テーブルタブの WHERE・1 ページの行数・次ページ・件数 |
| `rowclick:<row>:<plain\|shift\|cmd>` | テーブル・クエリ結果の # 列のクリック（0 始まり、読み込み順）。shift は範囲、cmd は追加・解除 |
| `edit:<row>:<col>:<value>` / `newrow` / `editnew:<row>:<col>:<value>` / `commit` / `confirm` | セル編集・行追加・コミット・確認ダイアログの実行 |
| `query:<db>:<sql>` | クエリタブを開いて実行 |
| `history` / `historypick:<index>` | 実行履歴の一覧を開く・n 番目（新しい順、0 始まり）を貼り付け |
| `sql:<text>` / `complete` / `accept` / `format` | クエリタブの SQL を置き換え・末尾で補完・候補を入力・整形 |
| `export` | 出力ダイアログ |
| `dumpdialog:<db>` / `dump:<db>:<path>` | ダンプ |
| `design:<db>:<schema>:<table>` / `newtable:<db>` / `designname:<name>` / `designcol:<name>:<type>` / `designindex:<name>:<column>` / `designfk:<name>:<column>:<table>.<column>` / `designapply` / `droptable:<db>:<schema>:<table>` | テーブル設計 |
| `visibledbs:<a,b_*>` / `editconn` / `fetchdbs` | 表示する DB の指定・接続ダイアログ |
| `checkupdate` / `installupdate` | 自動更新（`RIMBLE_UPDATE_URL` と組み合わせる） |
| `shot:<png>` / `quit` | スクリーンショット・終了 |

新しい画面や操作を作ったら、確かめるためのステップをここに足す（`run_step` の `match` と冒頭コメントの両方）。

## 自動更新を手元で試す

- 確認は .app から起動したとき、または `RIMBLE_UPDATE_URL` があるときだけ動く。`http://127.0.0.1:<port>/…` と `http://localhost:` は http でも許す。
- チーム ID はソースに書かず、実行中の .app の署名（`codesign -d` の `TeamIdentifier`）から読む。
  Developer ID で署名されていない .app（`scripts/bundle.sh` のアドホック署名など）は、ダウンロードの前に「Developer ID で署名されていないため、自動更新できません」で止まるのが正しい動き。
- 試すときは .app を作業用フォルダにコピーし、そこに `latest.json` と zip を置いたローカルサーバーを向ける。`/Applications` のアプリは使わない。
