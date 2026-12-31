import { createApp } from 'vue'
import './styles/tokens.css'
import './styles/palettes.css'
import './styles/base.css'

export function isFloatingWindowUrl(search?: string): boolean {
  const raw = search ?? (typeof window !== 'undefined' ? window.location?.search ?? '' : '')
  if (!raw) return false
  return new URLSearchParams(raw).get('window') === 'floating'
}

export async function bootstrapApp() {
  if (isFloatingWindowUrl()) {
    document.documentElement.classList.add('floating-window-root')
    const { default: FloatingWindow } = await import('./components/FloatingWindow.vue')
    createApp(FloatingWindow).mount('#app')
    return
  }

  const [{ installDensity }, { default: App }] = await Promise.all([
    import('./lib/ui/density'),
    import('./App.vue'),
    import('./styles/views.css'),
  ])
  // Before mount, so the first frame already has its final sizes.
  installDensity()
  createApp(App).mount('#app')
}

if (typeof document !== 'undefined' && document.getElementById('app')) {
  void bootstrapApp()
}
