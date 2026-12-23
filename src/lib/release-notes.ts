// Release notes put English first and the other languages inside `<details>` blocks, either one
// `## <language>` section per language or one language per block named by `<summary>`.

const languageHeadings: Record<string, string> = {
  简体中文: 'zh-CN',
  日本語: 'ja',
  한국어: 'ko',
  繁體中文: 'zh-TW',
  Deutsch: 'de',
  Español: 'es',
  Русский: 'ru',
}

function releaseNotesLanguage(language: string): string | null {
  const [base, ...rest] = language.toLowerCase().split(/[-_]/)
  if (base === 'zh') {
    return rest.some((part) => ['hant', 'tw', 'hk', 'mo'].includes(part)) ? 'zh-TW' : 'zh-CN'
  }
  return ['ja', 'ko', 'de', 'es', 'ru'].includes(base) ? base : null
}

function releaseNotesSections(detailsPart: string): Map<string, string> {
  const sections = new Map<string, string>()
  const blockPattern = /<details>([\s\S]*?)(?:<\/details>|$)/gi
  for (const blockMatch of detailsPart.matchAll(blockPattern)) {
    let block = blockMatch[1]
    const summary = /<summary>([\s\S]*?)<\/summary>/i.exec(block)
    const summaryText = summary?.[1].trim() ?? ''
    if (summary) {
      block = block.slice(0, summary.index) + block.slice(summary.index + summary[0].length)
    }
    const headings = [...block.matchAll(/^##\s+(.+?)\s*$/gm)].filter((match) => match[1] in languageHeadings)
    if (headings.length === 0) {
      const language = languageHeadings[summaryText]
      if (language && !sections.has(language)) {
        sections.set(language, block.trim())
      }
      continue
    }
    headings.forEach((heading, index) => {
      const language = languageHeadings[heading[1]]
      const start = heading.index + heading[0].length
      const end = headings[index + 1]?.index ?? block.length
      if (!sections.has(language)) {
        sections.set(language, block.slice(start, end).trim())
      }
    })
  }
  return sections
}

/** Returns the release notes for `language`, falling back to English and then to the full text. */
export function localizeReleaseNotes(markdown: string, language: string): string {
  const detailsStart = markdown.search(/<details>/i)
  if (detailsStart < 0) {
    return markdown.trim()
  }
  const english = markdown.slice(0, detailsStart).trim()
  const fallback = english || markdown.trim()
  const target = releaseNotesLanguage(language)
  if (!target) {
    return fallback
  }
  return releaseNotesSections(markdown.slice(detailsStart)).get(target) || fallback
}
