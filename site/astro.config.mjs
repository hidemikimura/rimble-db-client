// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

// https://astro.build/config
export default defineConfig({
	site: 'https://rimble-db-client.io',
	integrations: [
		starlight({
			title: 'Rimble DB Client',
			description: 'MySQL / MariaDB / PostgreSQL のための、高速・軽量な macOS ネイティブ DB クライアント',
			logo: { src: './src/assets/app-icon.png' },
			favicon: '/favicon.svg',
			head: [{ tag: 'link', attrs: { rel: 'apple-touch-icon', href: '/apple-touch-icon.png' } }],
			defaultLocale: 'root',
			locales: { root: { label: '日本語', lang: 'ja' } },
			social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/hidemikimura/rimble-db-client' }],
			customCss: ['./src/styles/custom.css'],
			lastUpdated: false,
			sidebar: [
				{ label: 'はじめに', slug: 'getting-started' },
				{
					label: '機能ガイド',
					items: [
						{ label: 'プロジェクトとツリー', slug: 'guides/projects-and-tree' },
						{ label: 'テーブルの閲覧と編集', slug: 'guides/tables' },
						{ label: 'クエリ', slug: 'guides/queries' },
						{ label: 'データの出力', slug: 'guides/export' },
						{ label: 'テーブル設計', slug: 'guides/table-design' },
						{ label: 'ダンプ', slug: 'guides/dump' },
					],
				},
				{ label: '自動更新', slug: 'auto-update' },
				{ label: 'キー操作', slug: 'shortcuts' },
				{ label: 'よくある質問', slug: 'faq' },
				{ label: 'リリースノート', slug: 'releases' },
				{ label: 'プライバシー', slug: 'privacy' },
				{ label: '開発者向け', slug: 'developers' },
			],
		}),
	],
});
