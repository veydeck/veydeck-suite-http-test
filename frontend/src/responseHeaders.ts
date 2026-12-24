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
