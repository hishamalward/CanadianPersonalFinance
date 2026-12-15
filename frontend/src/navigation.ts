import { useSyncExternalStore } from 'react'

function subscribe(fn: () => void) {
  window.addEventListener('popstate', fn)
  return () => window.removeEventListener('popstate', fn)
}
export function useParam(key: string, fallback = ''): [string, (value: string) => void] {
  const search = useSyncExternalStore(subscribe, () => location.search)
  const value = new URLSearchParams(search).get(key) ?? fallback
  return [value, (next) => {
    const url = new URL(location.href)
    if (next) url.searchParams.set(key, next)
    else url.searchParams.delete(key)
    if (url.href === location.href) return
    history.pushState(null, '', url)
    window.dispatchEvent(new Event('popstate'))
  }]
}

export function useView<T extends string>(key: string, options: readonly T[]): [T, (v: T) => void] {
  const [value, change] = useParam(key)
  return [options.find(v => v.toLowerCase() === value.toLowerCase()) ?? options[0], change]
}
