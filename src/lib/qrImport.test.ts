import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  classifyQrContent,
} from './qrImport'

function encodeBase64(text: string): string {
  const bytes = new TextEncoder().encode(text)
  let binary = ''
  for (const byte of bytes) binary += String.fromCharCode(byte)
  return btoa(binary)
}

const originalCreateImageBitmap = globalThis.createImageBitmap
const originalBarcodeDetector = (globalThis as Record<string, unknown>).BarcodeDetector
const originalClipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, 'clipboard')

afterEach(() => {
  vi.restoreAllMocks()
  delete window.BillowQr
  delete window.__billowQrCallback
  delete window.webkit
  if (originalCreateImageBitmap === undefined) {
    delete (globalThis as Record<string, unknown>).createImageBitmap
  } else {
    globalThis.createImageBitmap = originalCreateImageBitmap
  }
  if (originalBarcodeDetector === undefined) {
    delete (globalThis as Record<string, unknown>).BarcodeDetector
  } else {
    ;(globalThis as Record<string, unknown>).BarcodeDetector = originalBarcodeDetector
  }
  if (originalClipboardDescriptor) {
    Object.defineProperty(navigator, 'clipboard', originalClipboardDescriptor)
  }
})

describe('classifyQrContent', () => {
  it('routes billow:// and clash:// install links including optional name', () => {
    const billow = classifyQrContent(
      'billow://install-config?url=https%3A%2F%2Fsub.example.com%2Fclash&name=%E6%88%91%E7%9A%84%E8%AE%A2%E9%98%85',
    )
    expect(billow).toEqual({
      kind: 'install-link',
      scheme: 'billow',
      raw: 'billow://install-config?url=https%3A%2F%2Fsub.example.com%2Fclash&name=%E6%88%91%E7%9A%84%E8%AE%A2%E9%98%85',
      url: 'https://sub.example.com/clash',
      name: '我的订阅',
    })

    const clash = classifyQrContent(
      'CLASH://install-config/?url=https%3A%2F%2Fsub.example.com%2Fapi%3Fa%3D1%2B2&name=Team+Sub',
    )
    expect(clash).toEqual({
      kind: 'install-link',
      scheme: 'clash',
      raw: 'CLASH://install-config/?url=https%3A%2F%2Fsub.example.com%2Fapi%3Fa%3D1%2B2&name=Team+Sub',
      url: 'https://sub.example.com/api?a=1+2',
      name: 'Team Sub',
    })
  })

  it('routes plain HTTP(S) URLs as subscriptions and credentialed HTTP proxies as nodes', () => {
    expect(classifyQrContent('https://sub.example.com/clash?token=xyz')).toEqual({
      kind: 'subscription',
      raw: 'https://sub.example.com/clash?token=xyz',
      url: 'https://sub.example.com/clash?token=xyz',
    })
    expect(classifyQrContent('http://alice:secret@proxy.example.com:8080')).toEqual({
      kind: 'nodes',
      raw: 'http://alice:secret@proxy.example.com:8080',
    })
  })

  it('routes single/multi-line node URIs, YAML snippets, and Base64 node lists as nodes', () => {
    const single = 'hysteria://hy.example.com:443?auth=pw#HY1'
    expect(classifyQrContent(single)).toEqual({ kind: 'nodes', raw: single })

    const multi = 'socks5h://u:p@1.2.3.4:1080#S1\nvless://id@2.3.4.5:443#V1'
    expect(classifyQrContent(multi)).toEqual({ kind: 'nodes', raw: multi })

    const base64List = encodeBase64(multi)
    expect(classifyQrContent(base64List)).toEqual({ kind: 'nodes', raw: base64List })

    const base64UrlUnpadded = base64List.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
    expect(classifyQrContent(base64UrlUnpadded)).toEqual({ kind: 'nodes', raw: base64UrlUnpadded })

    const yaml = 'proxies:\n  - name: HK\n    type: ss\n    server: 1.2.3.4\n    port: 8388'
    expect(classifyQrContent(yaml)).toEqual({ kind: 'nodes', raw: yaml })
  })

  it('rejects empty, unrelated, and non-node base64 QR contents', () => {
    expect(classifyQrContent('   ')).toEqual({ kind: 'unsupported', raw: '', reason: 'empty' })
    expect(classifyQrContent('WIFI:T:WPA;S:HomeWifi;P:password;;')).toEqual({
      kind: 'unsupported',
      raw: 'WIFI:T:WPA;S:HomeWifi;P:password;;',
      reason: 'unsupported_content',
    })
    const plainBase64 = encodeBase64('hello world this is definitely not a proxy list')
    expect(classifyQrContent(plainBase64)).toEqual({
      kind: 'unsupported',
      raw: plainBase64,
      reason: 'unsupported_content',
    })
    expect(classifyQrContent('ABCDEFGHIJKLMNOPQRSTUVWX')).toEqual({
      kind: 'unsupported',
      raw: 'ABCDEFGHIJKLMNOPQRSTUVWX',
      reason: 'unsupported_content',
    })
  })
})
