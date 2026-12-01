import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { registerSW } from 'virtual:pwa-register'
import App from './App'
import { shouldReloadOnControllerChange } from './lib/sw-reload'
// Initialize i18next before the app renders (issue #764). This side-effect
// import wires up react-i18next so `useTranslation()` works synchronously on
// first paint — no flash of untranslated content on a non-default locale.
import './lib/i18n'
import '@botho/ui/styles/theme.css'

// A first visit already has the current app. Reloading when its first worker
// claims it would discard an in-progress wallet import. Only a replacement
// worker may refresh the page, subject to the fragment-link policy.
if ('serviceWorker' in navigator) {
  let hadController = !!navigator.serviceWorker.controller
  let reloading = false
  navigator.serviceWorker.addEventListener('controllerchange', () => {
    const hasController = !!navigator.serviceWorker.controller
    const reload = hasController &&
      shouldReloadOnControllerChange(window.location.pathname, hadController)
    hadController = hasController
    if (reloading || !reload) return
    reloading = true
    window.location.reload()
  })
  registerSW({
    immediate: true,
    // Workbox also requests a reload on activation. Let controllerchange own
    // navigation so both initial claims and fragment links follow the same rule.
    onNeedReload: () => {},
  })
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
