import type { SupportedLocale } from './locales'

export const ANNOUNCEMENTS_PATH = '/announcements'
export const ML_KEM_PATH = ANNOUNCEMENTS_PATH + '/ml-kem-768'

export const announcementsLabel: Record<SupportedLocale, string> = {
  en: 'Announcements', es: 'Anuncios', zh: '公告',
}

export const announcementsDescription: Record<SupportedLocale, string> = {
  en: 'News and decisions from the Botho project.',
  es: 'Noticias y decisiones del proyecto Botho.',
  zh: 'Botho 项目的最新消息与决定。',
}

interface Announcement {
  path: string
  date: string
  copy: Record<SupportedLocale, { title: string; summary: string }>
}

export const announcements: Announcement[] = [{
  path: ML_KEM_PATH,
  date: '2026-12-01',
  copy: {
    en: {
      title: 'Why Botho is keeping ML-KEM-768',
      summary: 'We reviewed Anthropic’s quantum computing result. Botho will keep using ML-KEM-768 for recipient privacy. Wallet users can keep using their existing addresses.',
    },
    es: {
      title: 'Por qué Botho seguirá usando ML-KEM-768',
      summary: 'Revisamos el resultado de Anthropic sobre computación cuántica. Botho seguirá usando ML-KEM-768 para proteger la privacidad de quien recibe un pago. Puedes seguir usando tus direcciones actuales.',
    },
    zh: {
      title: 'Botho 为什么继续使用 ML-KEM-768',
      summary: '我们评估了 Anthropic 的量子计算研究成果。Botho 将继续使用 ML-KEM-768 保护收款人的隐私。钱包用户可以继续使用现有地址。',
    },
  },
}]
