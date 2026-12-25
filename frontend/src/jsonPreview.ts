/** 语法着色限制的是 DOM 数量，超限时仍显示缩进后的纯文本。 */
export interface JsonPreview {
  text: string
  tokens?: { text: string; kind?: 'key' | 'string' | 'literal' }[]
}

/** 只用解析器校验，按原词法片段排版，保留大整数、重复键、指数与转义形式。 */
export function formatJson(body: string): JsonPreview | undefined {
  try {
    JSON.parse(body)
  } catch {
    return undefined
  }

  const preview: JsonPreview = { text: '', tokens: [] }
  const parts = body.matchAll(/"(?:\\.|[^"\\])*"|[{}[\],:]|[^\s{}[\],:"]+/g)
  let depth = 0
  let previous = ''
  // 限制深层数组的缩进开销，避免小报文膨胀成数十 MiB。
  let indentBudget = 4 * 1024 * 1024
  for (const match of parts) {
    const part = match[0]
    const closing = part === '}' || part === ']'
    const afterOpen = previous === '{' || previous === '['
    if (closing) depth--
    let prefix = ''
    // 空对象和空数组保持在同一行。
    if (previous === ',' || (afterOpen && !closing) || (closing && !afterOpen)) {
      const spaces = Math.min(depth * 2, 64, indentBudget)
      prefix = '\n' + ' '.repeat(spaces)
      indentBudget -= spaces
    } else if (previous === ':') prefix = ' '
    if (part === '{' || part === '[') depth++
    const text = prefix + part
    preview.text += text
    if (preview.tokens && preview.tokens.length >= 4096) preview.tokens = undefined
    if (preview.tokens) {
      const kind = part.startsWith('"')
        ? /^\s*:/.test(body.slice(match.index + part.length))
          ? 'key'
          : 'string'
        : /^[\d\-tfn]/.test(part)
          ? 'literal'
          : undefined
      preview.tokens.push({ text, kind })
    }
    previous = part
  }
  return preview
}
