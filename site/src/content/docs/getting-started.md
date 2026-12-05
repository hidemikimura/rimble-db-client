---
title: はじめに
description: Rimble DB Client のインストールと、最初の接続まで。
---

## 動作環境

- macOS 26 以降
- Apple シリコン（M シリーズ）の Mac
- 対応データベース: MySQL 8 系、MariaDB、PostgreSQL

## インストール

1. [ダウンロード](/download)から `Rimble-DB-Client-<バージョン>.dmg` を入手します。
2. DMG を開き、**Rimble DB Client** を「アプリケーション」フォルダへドラッグします。
3. 「アプリケーション」から起動します。

アプリは Developer ID で署名し、Apple の公証を受けています。ダウンロードしたものをそのまま開けます。

:::tip
DMG の中から直接起動すると、[自動更新](/auto-update/)でアプリを入れ替えられません。必ず「アプリケーション」に移してから使ってください。
:::

## 最初の接続

1. 左のツリー右上の **＋** を押し、「接続を追加」を選びます。
2. 種類（MySQL / MariaDB / PostgreSQL）、ホスト、ポート、ユーザー、パスワードを入力します。
   - PostgreSQL は最初に接続するデータベース（既定は `postgres`）が必要です。MySQL / MariaDB では任意です。
   - 同じサーバーに多くのデータベースがある場合は、[表示する DB](/guides/projects-and-tree/#表示する-db-の指定) で絞り込めます。
3. 「接続テスト」でつながるか確かめてから「保存」します。

![接続の編集画面。表示する DB の一覧からチェックで選べる](../../assets/screenshots/connection.webp)

保存すると、ツリーに **接続 → データベース → テーブル** が並びます。テーブルをダブルクリックすると、右側にテーブルタブが開きます。

パスワードは macOS のキーチェーンにだけ保存されます。設定ファイルには書き込みません。

## 次に読む

- [テーブルの閲覧と編集](/guides/tables/)
- [クエリ](/guides/queries/)
- [テーブル設計](/guides/table-design/)
