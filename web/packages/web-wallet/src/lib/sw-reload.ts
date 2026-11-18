/** These routes remove one-time payment or claim data from the URL on mount. */
export const FRAGMENT_CONSUMING_PATHS = ['/pay', '/claim'] as const

/** Preserve in-progress forms on first installation and one-time links on updates. */
export function shouldReloadOnControllerChange(pathname: string, hadController: boolean): boolean {
  return hadController && !FRAGMENT_CONSUMING_PATHS.includes(pathname as (typeof FRAGMENT_CONSUMING_PATHS)[number])
}
