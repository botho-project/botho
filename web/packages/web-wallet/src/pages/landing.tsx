import { useRef, useState } from 'react'
import { Link } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { Logo } from '@botho/ui'
import { Activity, Shield, Scale, Atom, Zap, ArrowRight, ArrowLeftRight, Menu, X, FileText, Blocks, Server } from 'lucide-react'
import { GithubIcon } from '../components/GithubIcon'
import { LocaleSwitcher } from '../components/LocaleSwitcher'
import { ANNOUNCEMENTS_PATH, ML_KEM_PATH, announcementsLabel } from '../lib/announcements'
import { buildLocalePath } from '../lib/locale-path'
import { DEFAULT_LOCALE, isSupportedLocale } from '../lib/locales'

// Feature/stat metadata is locale-agnostic (icons + translation keys). The
// human-readable title/description/label/note text lives in the `landing`
// namespace resource bundles (issue #764) and is resolved at render time.
const FEATURES = [
  { key: 'private', icon: Shield },
  { key: 'economics', icon: Scale },
  { key: 'quantum', icon: Atom },
  { key: 'finality', icon: Zap },
] as const

const STATS = ['finality', 'ringSize', 'feeRange', 'addresses'] as const

const NAV_LINK = 'flex min-h-11 items-center gap-2 rounded-lg px-4 text-soft hover:bg-steel/50 hover:text-light xl:min-h-10 xl:px-2'
const ACTION_LINK = 'inline-flex min-h-12 items-center justify-center gap-2 rounded-xl px-6 font-display font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-pulse'
const PRIMARY_LINK = 'bg-pulse text-void hover:bg-pulse-dim'
const SECONDARY_LINK = 'border border-steel bg-slate text-light hover:border-pulse-dim'

export function LandingPage() {
  const { t, i18n } = useTranslation('landing')
  const language = i18n.resolvedLanguage ?? i18n.language
  const locale = isSupportedLocale(language) ? language : DEFAULT_LOCALE
  const localPath = (path: string) => buildLocalePath(locale, path)
  const menuButton = useRef<HTMLButtonElement>(null)
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false)
  const closeMenu = () => setMobileMenuOpen(false)

  return (
    <div className="min-h-screen">
      <a href="#landing-content" className="sr-only focus:not-sr-only focus:fixed focus:left-4 focus:top-2 focus:z-[60] focus:rounded-lg focus:bg-void focus:p-3 focus:text-pulse">
        {t('nav.skipToContent')}
      </a>
      <header
        className="fixed inset-x-0 top-0 z-50 border-b border-steel bg-void/95 backdrop-blur-md"
        onKeyDown={(event) => {
          if (event.key === 'Escape' && mobileMenuOpen) {
            setMobileMenuOpen(false)
            menuButton.current?.focus()
          }
        }}
      >
        <div className="relative mx-auto flex max-w-7xl items-center justify-between gap-2 px-4 py-2 sm:px-6 xl:py-3">
          <Link to={localPath('/')} className="flex shrink-0 items-center gap-2 sm:gap-3">
            <Logo size="md" showText={false} />
            <span className="font-display text-lg font-semibold sm:text-xl">{t('brand')}</span>
          </Link>

          <button
            ref={menuButton}
            type="button"
            aria-expanded={mobileMenuOpen}
            aria-controls="landing-navigation"
            aria-label={mobileMenuOpen ? t('nav.closeMenu') : t('nav.openMenu')}
            className="inline-flex size-11 items-center justify-center rounded-lg text-soft hover:text-light xl:hidden"
            onClick={() => setMobileMenuOpen(!mobileMenuOpen)}
          >
            {mobileMenuOpen ? <X size={24} /> : <Menu size={24} />}
          </button>

          <nav
            id="landing-navigation"
            className={`${mobileMenuOpen ? 'flex' : 'hidden'} absolute inset-x-0 top-full max-h-[calc(100dvh-4rem)] flex-col gap-1 overflow-y-auto overscroll-contain border-b border-steel bg-abyss p-3 xl:static xl:flex xl:max-h-none xl:flex-row xl:items-center xl:gap-1 xl:overflow-visible xl:whitespace-nowrap xl:font-display xl:text-sm xl:[&>a>svg]:hidden xl:border-0 xl:bg-transparent xl:p-0`}
          >
            <Link to={localPath('/explorer')} className={NAV_LINK} onClick={closeMenu}>
              <Blocks size={18} />
              {t('nav.explorer')}
            </Link>
            <Link to={localPath('/network')} className={NAV_LINK} onClick={closeMenu}>
              <Activity size={18} />
              {t('nav.network')}
            </Link>
            <Link to={localPath('/trade')} className={NAV_LINK} onClick={closeMenu}>
              <ArrowLeftRight size={18} />
              {t('nav.trade')}
            </Link>
            <Link to={localPath('/docs')} className={NAV_LINK} onClick={closeMenu}>
              {t('nav.docs')}
            </Link>
            <Link reloadDocument to={localPath(ANNOUNCEMENTS_PATH)} className={NAV_LINK} onClick={closeMenu}>
              {announcementsLabel[locale]}
            </Link>
            <Link to={localPath('/node')} className={NAV_LINK} onClick={closeMenu}>
              <Server size={18} />
              {t('nav.hostNode')}
            </Link>
            <a href="/botho-whitepaper.pdf" target="_blank" rel="noopener noreferrer" className={NAV_LINK} onClick={closeMenu}>
              <FileText size={18} />
              {t('nav.whitepaper')}
            </a>
            <a href="https://github.com/botho-project/botho" target="_blank" rel="noopener noreferrer" className={NAV_LINK} onClick={closeMenu}>
              <GithubIcon size={18} />
              {t('nav.github')}
            </a>
            <LocaleSwitcher className="min-h-11 px-4 xl:min-h-10 xl:px-2" />
            <Link to={localPath('/wallet')} className={`${ACTION_LINK} ${PRIMARY_LINK} px-4 text-sm`} onClick={closeMenu}>
              {t('nav.launchWallet')}
            </Link>
          </nav>
        </div>
      </header>

      <main id="landing-content" tabIndex={-1}>
        {/* Hero */}
        <section className="pt-28 sm:pt-32 pb-16 sm:pb-20 px-4 sm:px-6">
          <div className="max-w-4xl mx-auto text-center">
            <div className="flex flex-col sm:flex-row items-center justify-center gap-2 sm:gap-3 mb-6 sm:mb-8">
              <div className="inline-flex items-center gap-2 px-3 sm:px-4 py-1.5 sm:py-2 rounded-full bg-steel/50 border border-muted text-xs sm:text-sm text-ghost">
                <span className="w-2 h-2 rounded-full bg-success animate-pulse" />
                {t('status.testnetLive')}
              </div>
              <div className="inline-flex items-center gap-2 px-3 sm:px-4 py-1.5 sm:py-2 rounded-full bg-steel/50 border border-muted text-xs sm:text-sm text-ghost">
                <span className="w-2 h-2 rounded-full bg-warning" />
                {t('status.productionPending')}
              </div>
            </div>
            <h1 className="font-display text-4xl sm:text-5xl md:text-7xl font-bold mb-4 sm:mb-6 leading-tight">
              {t('hero.titleLead')}{' '}
              <span className="text-gradient">{t('hero.titleHighlight')}</span>
            </h1>
            <p className="text-base sm:text-lg md:text-xl text-ghost mb-8 sm:mb-10 max-w-2xl mx-auto px-2">
              {t('hero.subtitle')}
            </p>
            <div className="flex flex-col sm:flex-row gap-3 sm:gap-4 justify-center px-4 sm:px-0">
              <Link to={localPath('/wallet')} className={`${ACTION_LINK} ${PRIMARY_LINK}`}>
                {t('hero.openWallet')}
                <ArrowRight size={18} />
              </Link>
              <Link to={localPath('/docs')} className={`${ACTION_LINK} ${SECONDARY_LINK}`}>
                {t('hero.readDocs')}
              </Link>
            </div>
          </div>
        </section>

        {/* Stats */}
        <section className="py-8 sm:py-12 px-4 sm:px-6 border-y border-steel bg-abyss/50">
          <div className="max-w-4xl mx-auto grid grid-cols-2 md:grid-cols-4 gap-4 sm:gap-8">
            {STATS.map((stat) => (
              <div key={stat} className="text-center">
                <div className="font-display text-2xl sm:text-3xl font-bold text-pulse mb-0.5 sm:mb-1">
                  {t(`stats.${stat}.value`)}
                </div>
                <div className="text-xs sm:text-sm text-ghost">{t(`stats.${stat}.label`)}</div>
                <div className="text-xs text-soft mt-0.5">{t(`stats.${stat}.note`)}</div>
              </div>
            ))}
          </div>
        </section>

        {/* Features */}
        <section className="py-16 sm:py-24 px-4 sm:px-6">
          <div className="max-w-6xl mx-auto">
            <div className="grid sm:grid-cols-2 gap-4 sm:gap-6 md:gap-8">
              {FEATURES.map((feature) => (
                <div
                  key={feature.key}
                  className="p-5 sm:p-6 rounded-xl bg-slate/50 border border-steel card-hover"
                >
                  <div className="w-10 h-10 sm:w-12 sm:h-12 rounded-lg bg-pulse/10 flex items-center justify-center mb-3 sm:mb-4">
                    <feature.icon className="text-pulse" size={22} />
                  </div>
                  <h2 className="font-display text-lg sm:text-xl font-semibold mb-1.5 sm:mb-2">
                    {t(`features.${feature.key}.title`)}
                  </h2>
                  <p className="text-sm sm:text-base text-soft">{t(`features.${feature.key}.description`)}</p>
                  {feature.key === 'quantum' && (
                    <Link reloadDocument to={localPath(ML_KEM_PATH)} className="mt-3 inline-flex items-center gap-2 text-sm font-medium text-pulse underline underline-offset-4">
                      {t('features.quantum.announcement')}
                      <ArrowRight size={16} />
                    </Link>
                  )}
                </div>
              ))}
            </div>
          </div>
        </section>

        {/* CTA */}
        <section className="py-16 sm:py-24 px-4 sm:px-6 border-t border-steel">
          <div className="max-w-2xl mx-auto text-center">
            <h2 className="font-display text-2xl sm:text-3xl md:text-4xl font-bold mb-4 sm:mb-6">
              {t('cta.title')}
            </h2>
            <p className="text-sm sm:text-base text-ghost mb-6 sm:mb-8 px-2">
              {t('cta.subtitle')}
            </p>
            <div className="flex flex-col sm:flex-row gap-3 sm:gap-4 justify-center px-4 sm:px-0">
              <Link to={localPath('/wallet')} className={`${ACTION_LINK} ${PRIMARY_LINK}`}>
                {t('cta.createWallet')}
                <ArrowRight size={18} />
              </Link>
              <Link to={localPath('/node')} className={`${ACTION_LINK} ${SECONDARY_LINK}`}>
                <Server size={18} />
                {t('cta.hostNode')}
              </Link>
            </div>
          </div>
        </section>
      </main>

      {/* Footer */}
      <footer className="py-8 sm:py-12 px-4 sm:px-6 border-t border-steel">
        <div className="max-w-6xl mx-auto">
          <div className="flex flex-col sm:flex-row items-center justify-between gap-4 sm:gap-6 mb-6">
            <div className="flex items-center gap-2 sm:gap-3">
              <Logo size="sm" showText={false} />
              <span className="text-ghost text-sm">{t('footer.projectName')}</span>
            </div>
            <div className="flex flex-wrap items-center justify-center gap-x-6 gap-y-3 text-sm text-soft">
              <Link reloadDocument to={localPath(ANNOUNCEMENTS_PATH)} className="hover:text-light transition-colors">
                {announcementsLabel[locale]}
              </Link>
              <Link to={localPath('/explorer')} className="hover:text-light transition-colors">
                {t('footer.explorer')}
              </Link>
              <Link to={localPath('/docs')} className="hover:text-light transition-colors">
                {t('footer.documentation')}
              </Link>
              <a
                href="/botho-whitepaper.pdf"
                target="_blank"
                rel="noopener noreferrer"
                className="hover:text-light transition-colors"
              >
                {t('footer.whitepaper')}
              </a>
              <a
                href="https://github.com/botho-project/botho"
                target="_blank"
                rel="noopener noreferrer"
                className="hover:text-light transition-colors"
              >
                {t('footer.github')}
              </a>
            </div>
          </div>
          <div className="text-center pt-6 border-t border-steel/50">
            <p className="text-sm text-soft italic">
              {t('footer.motto')}
            </p>
          </div>
        </div>
      </footer>
    </div>
  )
}
