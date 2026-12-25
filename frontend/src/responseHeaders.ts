const responseHeaderSpellings = new Map([
  ['content-md5', 'Content-MD5'],
  ['dnt', 'DNT'],
  ['etag', 'ETag'],
  ['te', 'TE'],
  ['www-authenticate', 'WWW-Authenticate'],
  ['x-dns-prefetch-control', 'X-DNS-Prefetch-Control'],
  ['x-xss-protection', 'X-XSS-Protection'],
])

/** 按惯用拼写显示响应头，包括常见缩写。 */
export function displayResponseHeader(name: string) {
  const lower = name.toLowerCase()
  return (
    responseHeaderSpellings.get(lower) ??
    lower.replace(/(^|-)[a-z]/g, (prefix) => prefix.toUpperCase())
  )
}

/** 同名响应头按出现顺序组成数组，不合并 Set-Cookie 等独立字段。 */
export function responseHeadersJson(headers: { name: string; value: string }[]) {
  const values = new Map<string, string[]>()
  for (const { name, value } of headers) {
    const key = displayResponseHeader(name)
    const group = values.get(key)
    if (group) group.push(value)
    else values.set(key, [value])
  }
  return JSON.stringify(
    Object.fromEntries(
      [...values].map(([key, group]) => [key, group.length === 1 ? group[0] : group]),
    ),
    null,
    2,
  )
}
