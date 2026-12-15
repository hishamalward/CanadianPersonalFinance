import { readFileSync } from 'node:fs'
import { Resvg } from '@resvg/resvg-js'
import { defineConfig, type Plugin } from 'vite'
import react from '@vitejs/plugin-react'

// In dev the browser talks to Vite on :5173, which forwards API and sign-in calls
// to the Rust server. One origin, so cookies behave exactly as in production.
const server = 'http://localhost:5060'

// Render home-screen sizes from the same source as the scalable app icon.
function appIcons(): Plugin {
  const svg = readFileSync(new URL('./public/icon.svg', import.meta.url), 'utf8')
  const icons = new Map<string, Buffer>()
  for (const width of [180, 192, 512]) {
    // iOS applies its own corner mask to the touch icon.
    const source = width === 180 ? svg.replace('rx="13"', 'rx="0"') : svg
    const name = width === 180 ? 'apple-touch-icon.png' : `maple-keys-${width}.png`
    icons.set(name, new Resvg(source, { fitTo: { mode: 'width', value: width } }).render().asPng())
  }
  return {
    name: 'maple-app-icons',
    generateBundle() {
      for (const [fileName, source] of icons) this.emitFile({ type: 'asset', fileName, source })
    },
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const icon = icons.get(req.url?.slice(1).split('?')[0] ?? '')
        if (!icon) return next()
        res.setHeader('Content-Type', 'image/png')
        res.end(icon)
      })
    },
  }
}

export default defineConfig({
  plugins: [react(), appIcons()],
  server: { port: 5173, proxy: { '/api': server, '/auth': server } },
})
