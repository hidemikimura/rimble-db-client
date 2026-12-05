# リリース・自動更新・サイト

公開リポジトリ https://github.com/hidemikimura/rimble-db-client （master）。push・タグ・リリース・サイトの公開は利用者に頼まれたときだけ。

## リリース

前提: キーチェーンに Developer ID Application 証明書、notarytool のプロファイル `rimble-notary`、`gh` にログイン済み。

```bash
scripts/release.sh build 0.2.0 notes.md     # 数分かかる。バックグラウンドで実行する
scripts/release.sh publish 0.2.0 notes.md
```

- `build`: `crates/rimble-app/Cargo.toml` と `packaging/Info.plist` の版を書き換え → `scripts/bundle.sh` で hardened runtime 署名 →
  公証・ステープル → 更新用 zip → DMG を作って署名・公証・ステープル → `spctl` で確認 → `latest.json`。出力は `dist/release/<版>/`。
- `publish`: 版の変更をコミット、`v<版>` タグ、push、`gh release create`（DMG・zip・latest.json を添付）。
  ほかの未コミットの変更は含めないので、先にコミット・push しておく。
- `notes.md` は利用者向けの日本語。`site/src/content/docs/releases.md` にも同じ内容を足してサイトを公開し直す。
- 版は semver。`latest.json` の `version` が今の版より大きいと、インストール済みのアプリが更新を案内する。

## 自動更新のしくみ

- アプリは `https://rimble-db-client.io/api/update` を起動 3 秒後と 24 時間ごとに確認（`rimble-core/src/update.rs` の `UPDATE_URL`）。
- Worker は GitHub の最新リリースの `latest.json` を 5 分キャッシュして返す。
- 入れ替え前に、サイズ・SHA-256、Developer ID 署名（実行中のアプリの署名と同じチーム。チーム ID はソースに書かず、起動中のアプリの署名から読む）、Info.plist の版が `latest.json` と一致することを確かめる。
  どれかが違えば中止し、今のアプリを残す。
- 署名の要件・検証の順序を変えるときは、改ざんした .app とアドホック署名の .app が拒否されることを必ず試す。

## ドキュメントサイト（`site/`）

Astro Starlight（日本語のみ）を Cloudflare Worker の静的アセットとして配信。`run_worker_first: true` で Worker が先に受ける。

| パス | 動作 |
|---|---|
| `/api/update` | 最新リリースの `latest.json` を返す |
| `/download` | 最新の DMG へ 302 |
| `www.` | 本体のドメインへ 301 |
| それ以外 | 静的ページ |

```bash
cd site
npm install            # 初回のみ
npm run dev            # 手元で確認
npm test               # Worker のテスト（vitest）
npm run deploy         # ビルドして wrangler deploy
```

- ページは `site/src/content/docs/`。機能を足したら対応するガイド（`guides/*.md`）も直す。
- アプリアイコンは `scripts/make-icon.swift`（CoreGraphics で描画）が元。`scripts/make-icon.sh` で `packaging/AppIcon.icns`・`site/src/assets/app-icon.png`・`site/public/apple-touch-icon.png` を作り直す。`site/public/favicon.svg` は同じ絵柄を手で SVG にしたものなので、絵柄を変えたら合わせて直す。
- 画面写真は `site/src/assets/screenshots/*.webp`。dev-tools ドライバで撮って変換する（`demo_store` などデモ用 DB を使い、実データを写さない）。
- ドメイン `rimble-db-client.io` があるのは、決まった 1 つの Cloudflare アカウントだけ。公開の前に `npx wrangler whoami` で確かめる。
  違うアカウントなら（「Can't infer zone from route」が出るのはこのとき）公開せず、利用者に `npx wrangler login` でのログインし直しを頼む。
