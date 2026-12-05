---
name: rimble-dev
description: Rimble DB Client（Rust + egui の MySQL / MariaDB / PostgreSQL GUI クライアント）のコードを読む・直す・機能を足す・テストする・画面を確かめる・リリースするときに最初に使う。ビルド手順、crate 構成、Action → controller の流れ、3 種類の DB の違い、結合テスト、画面を自動操作してスクリーンショットを撮る dev-tools ドライバ、ドキュメントサイトとリリースの手順を含む。
---

# Rimble DB Client 開発ガイド

macOS 26 以降・Apple シリコン専用のネイティブ DB クライアント。Rust（edition 2024）+ eframe/egui 0.38。
利用者向けの仕様と決まりごとは `README.md`、利用者向けドキュメントは `site/src/content/docs/`（日本語）にある。

## まず守ること

- **シェルの準備**: cargo は rustup 経由。コマンドの前に `export PATH="/opt/homebrew/opt/rustup/bin:$PATH"` を付ける。
- **ターゲット**: `.cargo/config.toml` で `aarch64-apple-darwin` 固定。成果物は `target/aarch64-apple-darwin/{debug,release}/`（`target/debug` ではない）。
- **利用者のデータに触らない**: アプリを起動して試すときは必ず `RIMBLE_DATA_FILE=<scratch>/projects.json` を付ける。
  付けないと本物の `~/Library/Application Support/Rimble DB Client/projects.json` と実行履歴 `history.json`（同じフォルダ）を読み書きする。
- **パスワードはキーチェーンだけ**。設定ファイル・ログ・`Debug` 出力に出さない（`Action` が `Debug` を実装していないのはこのため）。
- **3 つの DB すべてで動かす**: MySQL・MariaDB・PostgreSQL で SQL やカタログの読み方が違う。片方だけ直して終わりにしない。
- **データは作り直す**: 状態の更新は `with_xxx()` のように新しい値を返す形が基本（例: `edits.with_cell(...)`、`project.with_connection(...)`）。
- **完了の条件**: `cargo clippy --workspace --all-targets` が警告なし、`cargo test --workspace` が通る。DB に関わる変更は `RIMBLE_IT=1` の結合テストも通す。
- **UI の文言は日本語**。用語は既存の画面（「コミット」「接続」「テーブル」「表示する DB」など）に合わせる。
- コミットは頼まれたときだけ。Conventional Commits（`feat:` `fix:` …）で、Co-Authored-By は付けない。

## よく使うコマンド

```bash
cargo build -p rimble-db-client                       # 開発ビルド
cargo test --workspace                                # 単体テスト
scripts/test-dbs.sh up                                # Docker で MySQL 33306 / MariaDB 33307 / PostgreSQL 35432（パスワード rimble）
RIMBLE_IT=1 cargo test --workspace                    # 実 DB の結合テストも
cargo clippy --workspace --all-targets
scripts/bundle.sh                                     # dist/Rimble DB Client.app（アドホック署名）
```

## 構成の要点

- `crates/rimble-core`: GUI に依存しない部分。SQL 生成、DB 接続、DDL、ダンプ、出力、更新情報の検証。ロジックはできるだけここに置き、単体テストを書く。
- `crates/rimble-app`: egui の GUI。**ビューは `Action` を返すだけ**で、状態の変更と非同期処理は `controller/` が行う。

1 フレームの流れ（`main.rs`）: `backend.drain()` で終わった非同期処理の結果を反映 → ビューを描いて `Vec<Action>` を集める → `controller::apply()` で 1 つずつ実行。

新しい操作を足す手順と、各ファイルの役割は [references/architecture.md](references/architecture.md)。

## 変更を確かめる

- ロジック: core に単体テスト。DB を使うものは `crates/rimble-core/tests/` に `RIMBLE_IT=1` で動く結合テストを、3 種類の DB それぞれで。
- 画面: `--features dev-tools` の自動操作ドライバで手順を流し、スクリーンショットを撮って目で確かめる。
  手順の書き方とステップ一覧は [references/testing.md](references/testing.md)。

## リリースとサイト

署名・公証・GitHub Releases・自動更新・Cloudflare のサイトは [references/release.md](references/release.md)。
公開リポジトリなので、push・タグ・リリース・サイトの公開は利用者に頼まれたときだけ行う。
