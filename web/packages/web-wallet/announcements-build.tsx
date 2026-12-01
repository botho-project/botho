// Emit readable documents at the public URLs. News readers and link previews
// can fetch the announcement without starting the wallet or running JavaScript.
import React from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import type { Plugin } from 'vite'
import { AnnouncementView } from './src/announcements/AnnouncementView'
import { announcements, ANNOUNCEMENTS_PATH, announcementsDescription, announcementsLabel } from './src/lib/announcements'
import { SUPPORTED_LOCALES } from './src/lib/locales'
import { buildLocalePath } from './src/lib/locale-path'
import { SITE_ORIGIN } from './functions/lib/locale-negotiation'

export function announcementDocuments(): Plugin {
  let root: string
  return {
    name: 'botho-announcement-documents',
    apply: 'build',
    enforce: 'post',
    configResolved(config) { root = config.root },
    generateBundle(_, bundle) {
      const shell = bundle['index.html']
      if (shell?.type !== 'asset') this.error('Missing site entry for announcement styles')
      const styles = Array.from(String(shell.source).matchAll(/<link\b[^>]*rel="stylesheet"[^>]*href="([^"]+)"/g), m => m[1])
      if (!styles.length) this.error('Missing site stylesheet for announcements')

      for (const locale of SUPPORTED_LOCALES) {
        for (const entry of [undefined, ...announcements]) {
          const path = entry?.path ?? ANNOUNCEMENTS_PATH
          const url = SITE_ORIGIN + buildLocalePath(locale, path)
          const title = (entry?.copy[locale].title ?? announcementsLabel[locale]) + ' | Botho'
          const description = entry?.copy[locale].summary ?? announcementsDescription[locale]
          const body = entry && readFileSync(resolve(root, 'src/announcements', locale, path.slice(ANNOUNCEMENTS_PATH.length + 1) + '.md'), 'utf8')
          const html = renderToStaticMarkup(
            <html lang={locale}>
              <head>
                <meta charSet="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <title>{title}</title>
                <meta name="description" content={description} />
                <meta name="botho-page" content="announcements" />
                <meta property="og:site_name" content="Botho" />
                <meta property="og:type" content={entry ? 'article' : 'website'} />
                <meta property="og:title" content={title} />
                <meta property="og:description" content={description} />
                <meta property="og:url" content={url} />
                <meta name="twitter:card" content="summary" />
                {entry && <meta property="article:published_time" content={entry.date} />}
                <link rel="canonical" href={url} />
                {SUPPORTED_LOCALES.map(lang => <link key={lang} rel="alternate" hrefLang={lang} href={SITE_ORIGIN + buildLocalePath(lang, path)} />)}
                <link rel="alternate" hrefLang="x-default" href={SITE_ORIGIN + path} />
                <link rel="icon" href="/icon.svg" type="image/svg+xml" />
                {styles.map(href => <link key={href} rel="stylesheet" href={href} />)}
              </head>
              <body><AnnouncementView path={path} locale={locale} body={body} /></body>
            </html>,
          )
          this.emitFile({ type: 'asset', fileName: buildLocalePath(locale, path).slice(1) + '.html', source: '<!doctype html>\n' + html })
        }
      }
    },
  }
}
