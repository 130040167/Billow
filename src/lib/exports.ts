import { tr } from './i18n'

/** Where an export went. Phones name the file only: the system keeps the folder to itself. */
export function exportedText(path: string): string {
  return /[\\/]/.test(path) ? tr('已导出到 {0}', { 0: path }) : tr('已导出 {0}', { 0: path })
}
