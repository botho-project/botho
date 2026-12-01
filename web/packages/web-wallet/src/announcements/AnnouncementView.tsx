import React from 'react'
import Markdown from 'react-markdown'
import { buildLocalePath } from '../lib/locale-path'
import { SUPPORTED_LOCALES, type SupportedLocale } from '../lib/locales'
import { announcements, announcementsLabel, ANNOUNCEMENTS_PATH } from '../lib/announcements'

const languageNames = { en: 'English', es: 'Español', zh: '中文' }
const languageNav = { en: 'Languages', es: 'Idiomas', zh: '语言' }

interface Props {
  locale: SupportedLocale
  path: string
  body?: string
}

function PostedDate({ date, locale }: { date: string; locale: SupportedLocale }) {
  return <time dateTime={date} className="text-sm text-soft">
    {new Intl.DateTimeFormat(locale, { dateStyle: 'long', timeZone: 'UTC' }).format(new Date(date + 'T00:00:00Z'))}
  </time>
}

export function AnnouncementView({ locale, path, body }: Props) {
  const post = announcements.find(entry => entry.path === path)
  return (
    <div className="min-h-screen bg-void text-light">
      <header className="border-b border-steel">
        <div className="max-w-5xl mx-auto px-5 py-4 flex flex-wrap items-center justify-between gap-4">
          <a href={buildLocalePath(locale, '/')} className="flex items-center gap-2 font-display font-semibold text-xl">
            <img src="/icon.svg" width="32" height="32" alt="" /> Botho
          </a>
          <nav aria-label={languageNav[locale]} className="flex items-center gap-4 text-sm">
            {SUPPORTED_LOCALES.map(lang =>
              <a key={lang} lang={lang} hrefLang={lang} aria-current={lang === locale ? 'page' : undefined}
                className={lang === locale ? 'text-light underline underline-offset-4' : 'text-soft hover:text-pulse'}
                href={buildLocalePath(lang, path)}>{languageNames[lang]}</a>)}
          </nav>
        </div>
      </header>
      <main className="max-w-3xl mx-auto px-5 sm:px-8 pt-10 sm:pt-16 pb-20">
        {post ? (
          <article>
            <a className="text-sm text-pulse hover:underline" href={buildLocalePath(locale, ANNOUNCEMENTS_PATH)}>
              <span aria-hidden="true">← </span>{announcementsLabel[locale]}
            </a>
            <div className="mt-8 mb-3"><PostedDate date={post.date} locale={locale} /></div>
            <h1 className="font-display font-bold text-3xl sm:text-5xl leading-tight">{post.copy[locale].title}</h1>
            <p className="mt-5 font-sans text-lg sm:text-xl leading-relaxed">{post.copy[locale].summary}</p>
            <div className="mt-8 font-sans border-t border-steel [&_h2]:text-xl sm:[&_h2]:text-2xl [&_h2]:font-display [&_h2]:font-semibold [&_h2]:mt-9 [&_p]:mt-4 [&_p]:leading-relaxed [&_p]:text-soft [&_a]:text-pulse [&_a]:underline [&_a]:underline-offset-4">
              <Markdown>{body}</Markdown>
            </div>
          </article>
        ) : (
          <React.Fragment>
            <h1 className="font-display font-bold text-4xl sm:text-5xl">{announcementsLabel[locale]}</h1>
            <ul className="mt-8 border-t border-steel">
              {announcements.map(entry => (
                <li key={entry.path} className="py-7 border-b border-steel">
                  <PostedDate date={entry.date} locale={locale} />
                  <h2 className="font-display text-2xl font-semibold mt-2">
                    <a className="text-pulse hover:underline" href={buildLocalePath(locale, entry.path)}>{entry.copy[locale].title}</a>
                  </h2>
                  <p className="mt-3 font-sans leading-relaxed text-soft">{entry.copy[locale].summary}</p>
                </li>
              ))}
            </ul>
          </React.Fragment>
        )}
      </main>
    </div>
  )
}
