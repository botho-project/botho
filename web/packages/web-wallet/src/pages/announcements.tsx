import { useEffect } from 'react'
import { Navigate, useParams } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { AnnouncementView } from '../announcements/AnnouncementView'
import { ANNOUNCEMENTS_PATH, announcements, announcementsLabel } from '../lib/announcements'
import { buildLocalePath } from '../lib/locale-path'
import { DEFAULT_LOCALE, isSupportedLocale } from '../lib/locales'

const articles = import.meta.glob<string>('../announcements/*/*.md', {
  eager: true, query: '?raw', import: 'default',
})

export function AnnouncementsPage() {
  const { slug } = useParams()
  const { i18n } = useTranslation()
  const language = i18n.resolvedLanguage ?? i18n.language
  const locale = isSupportedLocale(language) ? language : DEFAULT_LOCALE
  const path = slug ? ANNOUNCEMENTS_PATH + '/' + slug : ANNOUNCEMENTS_PATH
  const entry = announcements.find(post => post.path === path)
  const title = entry?.copy[locale].title ?? announcementsLabel[locale]

  useEffect(() => {
    const previous = document.title
    document.title = title + ' | Botho'
    return () => { document.title = previous }
  }, [title])

  if (slug && !entry) return <Navigate replace to={buildLocalePath(locale, ANNOUNCEMENTS_PATH)} />
  return <AnnouncementView locale={locale} path={path} body={articles[`../announcements/${locale}/${slug}.md`]} />
}
