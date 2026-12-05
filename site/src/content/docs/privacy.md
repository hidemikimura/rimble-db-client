---
title: プライバシー
description: Rimble DB Client が保存するもの・送るもの。
---

## 保存するもの

- **接続設定**（名前、ホスト、ポート、ユーザー名、表示する DB など）: `~/Library/Application Support/Rimble DB Client/projects.json`
- **パスワード**: macOS のキーチェーンだけに保存します。設定ファイルには書き込みません。
- ウィンドウの大きさなどの表示状態

## 送るもの

- 接続したデータベースサーバーとの通信（あなたが設定したサーバーにだけ接続します）
- [自動更新](/auto-update/) の確認: `https://rimble-db-client.io/api/update` への問い合わせのみ（User-Agent ヘッダーにアプリのバージョンが入ります）。利用者や端末を識別する情報は付けません。

利用状況の収集（テレメトリ）や、クラッシュ情報の送信はしていません。

## このサイト

このサイトは Cloudflare で配信しています。Cookie や解析用のスクリプトは使っていません。
