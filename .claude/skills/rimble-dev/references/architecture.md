# 構成と実装の決まり

## rimble-core（`crates/rimble-core/src/`）

| ファイル | 役割 |
|---|---|
| `model.rs` | `Project`・`ConnectionConfig`（`visible_databases` と `glob_match` を含む）・`DbKind` |
| `sql.rs` | `Dialect`・`TableRef`・識別子とリテラルのクォート、`build_select` / `build_count`・行の変更 SQL |
| `edit.rs` | 未コミットの編集（`RowId::Existing/New`）→ 変更 SQL |
| `export.rs` | CSV / TSV / JSON / INSERT / UPDATE |
| `db/` | `DbConn`（`mysql_async` と `tokio-postgres`）。値はテキストプロトコルの文字列のまま扱う |
| `ddl/` | テーブル設計: `load.rs`（カタログから読む）、`mod.rs`（`TableDesign` と差分）、`mysql.rs` / `postgres.rs`（SQL 生成）、`foreign_key.rs` |
| `dump/` | ダンプ（MySQL は SHOW CREATE、PostgreSQL はシステムカタログから DDL を組み立てる） |
| `storage.rs` | `projects.json` の読み書き。読めないときは退避してから空で起動 |
| `update.rs` | 更新情報 `latest.json`（`Manifest`）の検証、`Version` 比較、SHA-256 |
| `secrets.rs` | キーチェーン |

## rimble-app（`crates/rimble-app/src/`）

| ファイル | 役割 |
|---|---|
| `main.rs` | フレームごとの流れ（drain → 描画で Action を集める → apply） |
| `actions.rs` | `Action`: UI が頼めることの全部。パスワードを運ぶので `Debug` を付けない |
| `controller/` | `mod.rs` が Action を `project` / `connection` / `tab` / `design` / `dump` / `update` に振り分ける |
| `backend.rs` | tokio ランタイムと接続セッション（`SessionKey` ごとのスロット） |
| `state.rs` | `State`（ワークスペース、プロジェクトごとの `ProjectView`、ダイアログ、通知、`updater`） |
| `views/` | 上のプロジェクトタブ、左のツリー（`tree.rs`）、ステータスバー、更新バー |
| `tabs/` | テーブル（`table_tab.rs`）・クエリ（`query_tab.rs`）・設計（`design_tab.rs` / `design_fk.rs`） |
| `dialogs/` | 接続・出力・ダンプ・確認など。`dialogs::show` が `Vec<Action>` を返す |
| `grid.rs` | 仮想スクロールの結果グリッド（編集・コピー・並べ替え・行番号） |
| `theme.rs` / `icons.rs` | 色（`palette(ui)`）・島の枠（`theme::island`）・自前描画のアイコン |
| `update.rs` | 自動更新（確認・ダウンロード・署名と版の検証・入れ替え・再起動） |
| `devtools.rs` | `dev-tools` feature の自動操作ドライバ |

## 新しい操作を足す手順

1. `actions.rs` に `Action` の variant を足す（項目には `project: Uuid` などの ID を持たせ、参照は持たない）。
2. ビュー・タブ・ダイアログは、ボタンが押されたら `actions.push(...)` するだけ。状態を直接いじらない。
3. `controller/mod.rs` の `match` に variant を足し、担当の `controller/*.rs` に処理を書く。
4. DB を使うなら `backend.run(config, key, op(...), done)`。
   - `op(|conn| Box::pin(async move { ... }))` で `DbConn` を使う非同期処理を書く（ライフタイム推論のため `op()` で包む）。
   - `done(state, backend, Result<T, String>)` は UI スレッドで呼ばれる。ここで state を更新する。
   - DB を使わない重い処理（ダウンロードなど）は `backend.run_blocking(work, done)`。
5. セッションの選び方: ツリーとテーブルタブは `state::shared_session(config, database)` を共有する
   （PostgreSQL は DB ごと、MySQL は 1 本）。クエリタブとダンプは専用のセッションを持つ。
6. 画面で確かめるために、必要なら `devtools.rs` にステップを足す（`testing.md` 参照）。

## DB ごとの違いで気をつけること

- **トランザクションと DDL**: PostgreSQL は DDL もまとめて 1 トランザクションにできる。MySQL / MariaDB は DDL が暗黙コミットされるので、
  失敗したらどの文で止まったかを示す（取り消せない）。
- **外部キー**: 先に削除、他の変更の後に追加。MySQL ではそれぞれ別の `ALTER TABLE`。MySQL は FK 列にインデックスを自動で作る。
- **カタログの読み方**: MySQL は `information_schema`（列は大文字の `TABLE_SCHEMA` などを明示し、JOIN では別名を付ける）、
  PostgreSQL は `pg_catalog`。
- **データベースとスキーマ**: PostgreSQL は DB ごとに接続し直し、テーブルは `schema.table`。MySQL は DB = スキーマ。
- **MariaDB** は MySQL と同じコードを通るが、型名・デフォルト値の表記・`information_schema` の中身が少し違う。結合テストで必ず両方を通す。

## egui 0.38 で迷いやすい点

- テキストの位置揃えは `TextEdit::align(egui::Align2::LEFT_CENTER)`（`vertical_align` は非推奨）。
- スクロールの跳ね返りは `style.spacing.scroll.kinetic.rubber_band`（`style.scroll` は無い）。
- ウィジェット状態の一時保存は `ui.data_mut(|d| d.get_temp/insert_temp)`（例: `design_fk.rs` の `parsed_field`）。
- パネルは `egui::Panel::top/left/bottom(...)`、中央は `egui::CentralPanel`。
- 色はハードコードせず `theme::palette(ui)` から取る。
