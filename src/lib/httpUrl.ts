/** Validate the supplied authority before URL can repair e.g. a missing host.
 * Use the original text for storage so signed paths and queries stay intact.
 */
export function parseHttpUrl(value: string): URL | null {
  const authority = /^https?:\/\/([^/?#]+)/i.exec(value)?.[1]
  if (!authority || authority.endsWith(':') || /[\s\p{Cc}\\]/u.test(value)) return null
  try {
    const url = new URL(value)
    return url.hostname && url.port !== '0' ? url : null
  } catch {
    return null
  }
}
