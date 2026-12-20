import { describe, expect, it } from 'vitest'
import { emptyRequest, parseVariables, withDefaultRequestHeaders } from '../api'

describe('HTTP Testing execution inputs', () => {
  it('keeps fresh request drafts independent', () => {
    const draft = emptyRequest()
    draft.headers.push({ name: 'accept', value: 'application/json' })
    expect(emptyRequest().headers).toEqual([
      { name: 'Accept', value: '*/*' },
      { name: 'User-Agent', value: 'Veydeck-HTTP-Test' },
    ])
  })

  it('keeps existing header values regardless of their name casing', () => {
    expect(withDefaultRequestHeaders([{ name: 'accept', value: 'application/json' }])).toEqual([
      { name: 'accept', value: 'application/json' },
      { name: 'User-Agent', value: 'Veydeck-HTTP-Test' },
    ])
  })

  it('accepts nested run variables as an object', () => {
    expect(parseVariables('{"id": 10}')).toEqual({ id: 10 })
    expect(() => parseVariables('[]')).toThrow('invalidVariables')
  })
})
