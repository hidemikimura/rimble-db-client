---
title: 開発者向け
description: ソースからのビルドとテスト。
---

ソースコードは [GitHub](https://github.com/hidemikimura/rimble-db-client) で公開しています。Rust と eframe / egui で書かれています。

## ビルド

```sh
cargo build --release -p rimble-db-client
scripts/bundle.sh   # dist/Rimble DB Client.app を作成
```

## テスト

```sh
cargo test --workspace                 # 単体テスト
scripts/test-dbs.sh up                 # Docker で MySQL / MariaDB / PostgreSQL を起動
RIMBLE_IT=1 cargo test --workspace     # 実際のデータベースを使う結合テストも実行
scripts/test-dbs.sh down
```

テスト用データベースのポートは MySQL が 33306、MariaDB が 33307、PostgreSQL が 35432 です。

不具合の報告や要望は [GitHub Issues](https://github.com/hidemikimura/rimble-db-client/issues) へどうぞ。
